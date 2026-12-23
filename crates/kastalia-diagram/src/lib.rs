/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Draws the D2 diagrams written in ```` ```d2 ```` blocks.
//
// D2 runs through d2-rs, a pure-Rust port of D2. Some of its failures end the process instead of
// returning an error, so the app never calls it in its own process: `Diagrams` hands each source
// to a worker, the app's own executable started with `WORKER_FLAG`, which answers with SVG or with
// the reason the source does not compile, and is stopped if it runs past `TIME_LIMIT`. Answers are
// kept in memory and in a cache folder, keyed by the renderer, the source and the theme, so a
// diagram is drawn once and every later view reads the cache.
//
// The SVG takes its colours from the theme the app passes in, through D2's theme overrides, so a
// diagram matches the light, dark or custom theme around it. `rasterize` turns it into an image at
// the display's scale with resvg, using the fonts D2 measured its labels with.

/* === Modules === */

pub mod config;
pub mod error;
pub mod starter;

/* === Re-Exports === */

pub use error::{Error, Result};

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

// Third Party Imports
use resvg::{tiny_skia, usvg};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

// Local Imports

/* === Constants === */

/// The argument that starts the app's executable as a diagram worker.
pub const WORKER_FLAG: &str = "--render-d2";

/// What draws the diagrams; part of every cache key, so a new renderer draws them again.
pub const RENDERER: &str = "d2-rs 0.1.14, kastalia 2";

/// How long a worker may take on one diagram before it is stopped.
pub const TIME_LIMIT: Duration = Duration::from_secs(10);

/// Space around a diagram, in its own pixels; D2's default of 100 is meant for a page of its own.
const PAD: u32 = 8;

/// Answers kept in memory before the cache starts over.
const MEMORY_LIMIT: usize = 512;

/// The largest image side drawn, in device pixels, so a huge diagram cannot exhaust memory.
const MAX_SIDE: f32 = 8192.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The colours a diagram is drawn in, by D2 theme slot: `N1`–`N7` neutrals from text to
/// background, `B1`–`B6` the base colours from strong to faint, and the `AA` and `AB` accents.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Theme {
    pub slots: BTreeMap<String, String>,
}

/// Draws diagrams through worker processes, with a cache in front, shared across threads.
pub struct Diagrams {
    worker: Vec<PathBuf>,
    cache: Option<PathBuf>,
    memory: Mutex<HashMap<String, Result<Arc<str>>>>,
}

/// A diagram drawn into pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Raster {
    /// The size in logical pixels.
    pub width: f32,
    pub height: f32,

    pub pixel_width: u32,
    pub pixel_height: u32,

    /// Straight (not premultiplied) RGBA, row by row.
    pub pixels: Vec<u8>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Request {
    source: String,
    theme: Theme,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Response {
    Svg(String),
    Invalid(String),
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Theme {
    pub fn new<K: Into<String>, V: Into<String>>(slots: impl IntoIterator<Item = (K, V)>) -> Self {
        Self {
            slots: slots.into_iter().map(|(slot, color)| (slot.into(), color.into())).collect(),
        }
    }

    /// The colours for paper: the app's light theme on white in place of its tinted background.
    pub fn print() -> Self {
        Self::new([
            ("N1", "#161616"),
            ("N2", "#5B5A56"),
            ("N3", "#94928B"),
            ("N4", "#B9B8B3"),
            ("N5", "#D4D3D0"),
            ("N6", "#D9D4BE"),
            ("N7", "#FFFFFF"),
            ("B1", "#8F4128"),
            ("B2", "#A56753"),
            ("B3", "#C19789"),
            ("B4", "#DDC6BF"),
            ("B5", "#EBDDD8"),
            ("B6", "#F4ECEA"),
            ("AA2", "#8C6F3F"),
            ("AA4", "#DDD4C5"),
            ("AA5", "#EEE9E2"),
            ("AB4", "#CECECC"),
            ("AB5", "#E6E6E6"),
        ])
    }
}

impl Diagrams {
    /// Starts workers as `program` followed by `WORKER_FLAG`, and keeps drawn diagrams in `cache`
    /// when given.
    pub fn new(program: impl Into<PathBuf>, cache: Option<PathBuf>) -> Self {
        Self::with_worker(vec![program.into(), PathBuf::from(WORKER_FLAG)], cache)
    }

    /// Starts workers with the command line `worker`, program first.
    pub fn with_worker(worker: Vec<PathBuf>, cache: Option<PathBuf>) -> Self {
        Self { worker, cache, memory: Mutex::default() }
    }

    /// The SVG for the D2 `source` in `theme`, from memory, the cache folder or a worker. Blocks
    /// while a worker draws, so call it off the UI thread.
    pub fn svg(&self, source: &str, theme: &Theme) -> Result<Arc<str>> {
        let key = key(source, theme);
        if let Some(found) = self.memory.lock().unwrap().get(&key) {
            return found.clone();
        }
        let file = self.cache.as_ref().map(|cache| cache.join(format!("{key}.svg")));
        if let Some(svg) = file.as_ref().and_then(|file| std::fs::read_to_string(file).ok()) {
            return self.remember(key, Ok(svg.into()));
        }
        let started = Instant::now();
        let drawn = self.ask(&Request {
            source: source.to_owned(),
            theme: theme.clone(),
        });
        tracing::debug!(ms = started.elapsed().as_secs_f64() * 1000., ok = drawn.is_ok(), "drew a diagram");
        if let (Ok(svg), Some(file)) = (&drawn, &file)
            && let Err(error) = store(file, svg)
        {
            tracing::warn!(%error, "cannot cache a diagram");
        }
        // A Failed or Slow Worker May Have Been the Machine, So Only Answers About the Source Stay.
        match drawn {
            Ok(svg) => self.remember(key, Ok(svg.into())),
            Err(Error::Invalid(message)) => self.remember(key, Err(Error::Invalid(message))),
            Err(error) => Err(error),
        }
    }

    /// Stores `svg` as the diagram of `source` in `theme`, as a worker's answer would be.
    pub fn prime(&self, source: &str, theme: &Theme, svg: &str) -> Result<()> {
        let key = key(source, theme);
        if let Some(cache) = &self.cache {
            store(&cache.join(format!("{key}.svg")), svg).map_err(|error| Error::Worker(error.to_string()))?;
        }
        self.remember(key, Ok(svg.into())).map(|_| ())
    }

    fn remember(&self, key: String, answer: Result<Arc<str>>) -> Result<Arc<str>> {
        let mut memory = self.memory.lock().unwrap();
        if memory.len() >= MEMORY_LIMIT {
            memory.clear();
        }
        memory.insert(key, answer.clone());
        answer
    }

    fn ask(&self, request: &Request) -> Result<String> {
        let (program, args) = self.worker.split_first().ok_or_else(|| Error::Worker("no worker program".into()))?;
        let mut command = Command::new(program);
        command.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        hide_window(&mut command);
        let mut child = command.spawn().map_err(|error| Error::Worker(error.to_string()))?;
        let input = serde_json::to_vec(request).map_err(|error| Error::Worker(error.to_string()))?;
        let mut stdin = child.stdin.take().ok_or_else(|| Error::Worker("no worker input".into()))?;
        let mut stdout = child.stdout.take().ok_or_else(|| Error::Worker("no worker output".into()))?;
        let writer = std::thread::spawn(move || stdin.write_all(&input));
        let reader = std::thread::spawn(move || {
            let mut output = Vec::new();
            stdout.read_to_end(&mut output).map(|_| output)
        });
        let deadline = Instant::now() + TIME_LIMIT;
        let status = loop {
            if let Some(status) = child.try_wait().map_err(|error| Error::Worker(error.to_string()))? {
                break status;
            }
            if Instant::now() > deadline {
                child.kill().ok();
                child.wait().ok();
                return Err(Error::Timeout);
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        writer.join().ok();
        let output =
            reader.join().map_err(|_| Error::Worker("worker output thread".into()))?.map_err(|error| Error::Worker(error.to_string()))?;
        if !status.success() {
            return Err(Error::Failed);
        }
        match serde_json::from_slice::<Response>(&output).map_err(|_| Error::Failed)? {
            Response::Svg(svg) => Ok(svg),
            Response::Invalid(message) => Err(Error::Invalid(message)),
        }
    }
}

/* === Public Functions === */

/// Runs the worker: reads one request from standard input and answers on standard output. Call it
/// from `main` when the arguments hold `WORKER_FLAG`, before anything else starts.
pub fn serve() -> std::process::ExitCode {
    let mut input = Vec::new();
    if std::io::stdin().read_to_end(&mut input).is_err() {
        return std::process::ExitCode::FAILURE;
    }
    let Ok(request) = serde_json::from_slice::<Request>(&input) else { return std::process::ExitCode::FAILURE };
    let response = match draw(&request.source, &request.theme) {
        Ok(svg) => Response::Svg(svg),
        Err(error) => Response::Invalid(error.to_string()),
    };
    let mut stdout = std::io::stdout().lock();
    match serde_json::to_writer(&mut stdout, &response).and_then(|_| stdout.flush().map_err(serde_json::Error::io)) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(_) => std::process::ExitCode::FAILURE,
    }
}

/// Draws the D2 `source` in `theme` as SVG, in this process. D2 ends the process on some failures,
/// so only the worker calls this; the app goes through `Diagrams`.
///
/// The settings the source names in `vars.d2-config` win over the app's: a named theme replaces the
/// app's colours, its overrides are laid over them, and a named padding replaces the app's.
pub fn draw(source: &str, theme: &Theme) -> Result<String> {
    let config = check(source)?.unwrap_or_default();
    let mut options = serde_json::json!({ "no_xml_tag": true });
    if config.pad.is_none() {
        options["pad"] = PAD.into();
    }
    if config.theme_id.is_none() {
        let mut slots = theme.slots.clone();
        slots.extend(config.theme_overrides);
        options["theme_id"] = 0.into();
        options["theme_overrides"] = serde_json::json!(slots);
    }
    let svg = d2_rs_wasm::render_d2_source(source, &options.to_string()).map_err(|_| Error::Failed)?;
    Ok(local_fonts(&svg, config.sketch.unwrap_or(false)))
}

/// Draws `svg` into pixels at `scale` device pixels per logical pixel.
pub fn rasterize(svg: &str, scale: f32) -> Result<Raster> {
    let tree = usvg::Tree::from_str(svg, options()).map_err(|error| Error::Image(error.to_string()))?;
    let size = tree.size();
    let scale = scale.min(MAX_SIDE / size.width().max(size.height()).max(1.));
    let (pixel_width, pixel_height) = ((size.width() * scale).ceil() as u32, (size.height() * scale).ceil() as u32);
    let mut pixmap = tiny_skia::Pixmap::new(pixel_width.max(1), pixel_height.max(1)).ok_or_else(|| Error::Image("empty diagram".into()))?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    let pixels = pixmap.pixels().iter().flat_map(|pixel| {
        let color = pixel.demultiply();
        [color.red(), color.green(), color.blue(), color.alpha()]
    });
    Ok(Raster {
        width: size.width(),
        height: size.height(),
        pixel_width: pixmap.width(),
        pixel_height: pixmap.height(),
        pixels: pixels.collect(),
    })
}

/// `svg` with its text turned into outlines, and its width in logical pixels, for documents such as
/// PDF exports that draw it as vector art without D2's fonts.
pub fn outlined(svg: &str) -> Result<(String, f32)> {
    let tree = usvg::Tree::from_str(svg, options()).map_err(|error| Error::Image(error.to_string()))?;
    Ok((tree.to_string(&usvg::WriteOptions::default()), tree.size().width()))
}

/// `svg` as a PNG at `scale`, for the clipboard and for saving.
pub fn png(svg: &str, scale: f32) -> Result<Vec<u8>> {
    let raster = rasterize(svg, scale)?;
    let mut pixmap = tiny_skia::Pixmap::new(raster.pixel_width, raster.pixel_height).ok_or_else(|| Error::Image("empty diagram".into()))?;
    for (pixel, rgba) in pixmap.pixels_mut().iter_mut().zip(raster.pixels.as_chunks::<4>().0) {
        *pixel = tiny_skia::ColorU8::from_rgba(rgba[0], rgba[1], rgba[2], rgba[3]).premultiply();
    }
    pixmap.encode_png().map_err(|error| Error::Image(error.to_string()))
}

/* === Private Functions === */

/// Parses and compiles `source` without laying it out, so a mistake comes back as a message
/// instead of reaching the parts of D2 that end the process; answers the settings it names.
fn check(source: &str) -> Result<Option<d2_rs_language::compiler::DiagramConfig>> {
    let parsed = d2_rs_language::parse("index.d2", source.as_bytes(), None);
    if let Some(error) = parsed.error {
        return Err(Error::Invalid(error.to_string()));
    }
    let (compiler, root) = d2_rs_language::compiler::compile_ir(d2_rs_core::ast::Shared::new(parsed.map))
        .map_err(|error| Error::Invalid(error.to_string()))?;
    if let Some(error) = compiler.errors.first() {
        return Err(Error::Invalid(error.to_string()));
    }
    d2_rs_language::compiler::extract_config_checked(&compiler, root)
        .map_err(|errors| Error::Invalid(errors.first().map(ToString::to_string).unwrap_or_default()))
}

/// Points the fonts D2 embeds as web fonts, which resvg does not read, at the same faces loaded
/// from D2's own font files, and drops the embedded copies. A `sketch` diagram's labels are in D2's
/// hand-drawn face.
fn local_fonts(svg: &str, sketch: bool) -> String {
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(start) = rest.find("@font-face{") {
        out.push_str(&rest[..start]);
        rest = rest[start..].find('}').map_or("", |end| &rest[start + end + 1..]);
    }
    out.push_str(rest);
    let mut fixed = String::with_capacity(out.len());
    let mut rest = out.as_str();
    while let Some(start) = rest.find("font-family:d2-") {
        fixed.push_str(&rest[..start]);
        let tail = &rest[start + "font-family:".len()..];
        let end = tail.find([';', '}', '"']).unwrap_or(tail.len());
        let name = &tail[..end];
        let variant = name.split_once("-font-").map_or("regular", |(_, variant)| variant);
        fixed.push_str(face(variant, sketch));
        rest = &tail[end..];
    }
    fixed.push_str(rest);
    fixed
}

/// The CSS for one of D2's font variants, such as `bold` or `mono-italic`.
fn face(variant: &str, sketch: bool) -> &'static str {
    match variant {
        "bold" | "semibold" if sketch => "font-family:'Fuzzy Bubbles';font-weight:700",
        "regular" | "italic" if sketch => "font-family:'Fuzzy Bubbles'",
        "bold" => "font-family:'Source Sans Pro';font-weight:700",
        "semibold" => "font-family:'Source Sans Pro';font-weight:600",
        "italic" => "font-family:'Source Sans Pro';font-style:italic",
        "mono" => "font-family:'Source Code Pro'",
        "mono-bold" => "font-family:'Source Code Pro';font-weight:700",
        "mono-semibold" => "font-family:'Source Code Pro';font-weight:600",
        "mono-italic" => "font-family:'Source Code Pro';font-style:italic",
        _ => "font-family:'Source Sans Pro'",
    }
}

/// The resvg options with D2's fonts loaded, made once.
fn options() -> &'static usvg::Options<'static> {
    static OPTIONS: OnceLock<usvg::Options<'static>> = OnceLock::new();
    OPTIONS.get_or_init(|| {
        use d2_rs_text::assets::*;
        let mut options = usvg::Options {
            font_family: "Source Sans Pro".into(),
            ..usvg::Options::default()
        };
        let fonts = options.fontdb_mut();
        for face in [
            FUZZY_BUBBLES_REGULAR_TTF,
            FUZZY_BUBBLES_BOLD_TTF,
            SOURCE_SANS_PRO_REGULAR_TTF,
            SOURCE_SANS_PRO_BOLD_TTF,
            SOURCE_SANS_PRO_SEMIBOLD_TTF,
            SOURCE_SANS_PRO_ITALIC_TTF,
            SOURCE_CODE_PRO_REGULAR_TTF,
            SOURCE_CODE_PRO_BOLD_TTF,
            SOURCE_CODE_PRO_SEMIBOLD_TTF,
            SOURCE_CODE_PRO_ITALIC_TTF,
        ] {
            fonts.load_font_data(face.to_vec());
        }
        options
    })
}

/// The cache key of a diagram: a SHA-256 over the renderer, the source and the theme.
fn key(source: &str, theme: &Theme) -> String {
    let mut hash = Sha256::new();
    for part in [RENDERER, source] {
        hash.update(part.as_bytes());
        hash.update([0]);
    }
    for (slot, color) in &theme.slots {
        hash.update(slot.as_bytes());
        hash.update(b"=");
        hash.update(color.as_bytes());
        hash.update([0]);
    }
    hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Writes `svg` to `file` atomically, so a reader never sees half a diagram.
fn store(file: &Path, svg: &str) -> std::io::Result<()> {
    let folder = file.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder)?;
    let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
    temporary.write_all(svg.as_bytes())?;
    temporary.persist(file).map_err(|error| error.error)?;
    Ok(())
}

/// Keeps a console window from flashing up on Windows while a worker runs.
#[cfg(windows)]
fn hide_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_window(_: &mut Command) {}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn theme() -> Theme {
        Theme::new([("N1", "#112233"), ("N7", "#FAFAFA"), ("B1", "#0055AA"), ("B6", "#EEF4FF")])
    }

    #[test]
    fn draws_themed_svg_with_local_fonts() {
        let svg = draw("client -> api: request\napi -> db", &theme()).unwrap();
        assert!(svg.contains("<svg"));
        assert!(svg.contains("#0055AA"), "the theme's colours reach the diagram");
        assert!(!svg.contains("@font-face"));
        assert!(!svg.contains("font-family:d2-"));
        assert!(svg.contains("Source Sans Pro"));
    }

    #[test]
    fn the_settings_in_the_source_win() {
        for engine in ["dagre", "elk", "tala"] {
            let source = config::set_config("a -> b -> c", config::LAYOUT_ENGINE, Some(engine));
            assert!(draw(&source, &theme()).unwrap().contains("<svg"), "{engine} draws");
        }
        let named = config::set_config("a -> b", config::THEME_ID, Some("200"));
        assert!(!draw(&named, &theme()).unwrap().contains("#0055AA"), "a named theme replaces the app's colours");
        let sketched = config::set_config("a -> b", config::SKETCH, Some("true"));
        let svg = draw(&sketched, &theme()).unwrap();
        assert!(svg.contains("#0055AA"), "the app's colours stay without a named theme");
        assert!(svg.contains("Fuzzy Bubbles"), "sketches are labelled in the hand-drawn face");
        assert!(rasterize(&svg, 1.).is_ok());
    }

    #[test]
    fn mistakes_come_back_as_messages() {
        let Err(Error::Invalid(message)) = draw("a -> {", &theme()) else { panic!("an unclosed map is refused") };
        assert!(!message.is_empty());
    }

    #[test]
    fn rasterizes_labels_at_the_display_scale() {
        let svg = draw("a -> b", &theme()).unwrap();
        let one = rasterize(&svg, 1.).unwrap();
        let two = rasterize(&svg, 2.).unwrap();
        assert_eq!(two.width, one.width);
        assert!(two.pixel_width >= one.pixel_width * 2 - 1);
        assert_eq!(two.pixels.len(), (two.pixel_width * two.pixel_height * 4) as usize);
        // Labels Are Drawn: Some Pixels Carry the Theme's Text Colour (#112233).
        assert!(two.pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[..3] == [0x11, 0x22, 0x33] && pixel[3] == 255));
        assert!(png(&svg, 1.).unwrap().starts_with(b"\x89PNG"));
    }

    #[test]
    fn outlines_labels_into_paths_for_documents() {
        let svg = draw("client -> api", &theme()).unwrap();
        let (outlined, width) = outlined(&svg).unwrap();
        assert!(width > 0.);
        assert!(!outlined.contains("<text"), "labels become paths, so documents need no fonts");
        assert!(outlined.contains("<path"));
        assert!(outlined.contains("#112233"));
    }

    #[test]
    fn keys_follow_the_renderer_source_and_theme() {
        let (light, dark) = (theme(), Theme::new([("N7", "#101010")]));
        assert_eq!(key("a -> b", &light), key("a -> b", &light));
        assert_ne!(key("a -> b", &light), key("a -> b", &dark));
        assert_ne!(key("a -> b", &light), key("a -> c", &light));
    }

    #[test]
    fn a_missing_worker_is_an_error_and_the_cache_answers_without_one() {
        let folder = tempfile::tempdir().unwrap();
        let diagrams = Diagrams::with_worker(vec![PathBuf::from("/no/such/worker")], Some(folder.path().to_owned()));
        assert!(matches!(diagrams.svg("a -> b", &theme()), Err(Error::Worker(_))));
        Diagrams::with_worker(Vec::new(), Some(folder.path().to_owned())).prime("a -> b", &theme(), "<svg/>").unwrap();
        assert_eq!(&*diagrams.svg("a -> b", &theme()).unwrap(), "<svg/>", "a second instance reads the cache folder");
    }
}
