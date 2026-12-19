/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Typesets the Typst function calls written in block text, such as `#box(stroke: red)[x]`, and
// formulas that use Typst code, in a sandbox.
//
// Typst code can loop and allocate, so a snippet is never typeset in the app's own process:
// `Snippets` hands each to a worker, the app's own executable started with `WORKER_FLAG`, which
// answers with an image or with Typst's message, and is stopped if it runs past `TIME_LIMIT`. The
// worker arms [`Limited`], the app's global allocator, so an allocation past `MEMORY_LIMIT` fails
// and ends it. Its world has no files, no packages and no clock, so a snippet cannot read the
// disk, reach the network or import anything. Answers are kept in memory, keyed by the source,
// size, scale and ink, so a snippet is typeset once per session.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

// Third Party Imports
use serde::{Deserialize, Serialize};
use typst::diag::{FileError, FileResult};
use typst::foundations::{Bytes, Datetime, Duration as TypstDuration};
use typst::layout::Point;
use typst::syntax::{FileId, Source};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};
use typst_layout::PagedDocument;
use typst_render::RenderOptions;

// Local Imports
use crate::{Error, Result, baseline};

/* === Constants === */

/// The argument that starts the app's executable as a Typst worker.
pub const WORKER_FLAG: &str = "--render-typst";

/// How long a worker may take on one snippet before it is stopped.
pub const TIME_LIMIT: Duration = Duration::from_secs(3);

/// How much memory a worker may hold at once; an allocation past it ends the worker.
pub const MEMORY_LIMIT: usize = 512 * 1024 * 1024;

/// The largest image side drawn, in device pixels, so a huge snippet cannot exhaust memory.
const MAX_SIDE: u32 = 4096;

/// Answers kept in memory before the cache starts over.
const CACHE_LIMIT: usize = 1024;

/// The fonts a snippet is set in: the app's text, monospace and math faces.
const FONTS: &[&[u8]] = &[
    include_bytes!("../../../assets/fonts/roboto.ttf"),
    include_bytes!("../../../assets/fonts/roboto-italic.ttf"),
    include_bytes!("../../../assets/fonts/roboto-mono.ttf"),
    include_bytes!("../../../assets/fonts/newcm-math.otf"),
];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// One snippet to typeset.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// Typst markup, such as `#box(stroke: red)[x]` or `$#calc.pow(2, 8)$`.
    pub source: String,

    /// The text size in logical pixels.
    pub size: f32,

    /// Device pixels per logical pixel.
    pub scale: f32,

    /// The colour text is set in, straight sRGB with alpha.
    pub ink: [u8; 4],
}

/// A typeset snippet: its size in logical pixels and its pixels, straight RGBA, in device pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Snippet {
    pub width: f32,
    pub height: f32,

    /// Distance from the top to the baseline of the first line, in logical pixels.
    pub baseline: f32,

    pub pixel_width: u32,
    pub pixel_height: u32,
    pub rgba: Vec<u8>,
}

/// Typesets snippets through worker processes, with a cache in front, shared across threads.
pub struct Snippets {
    worker: Vec<PathBuf>,
    memory: Mutex<HashMap<Key, Arc<Result<Snippet>>>>,
}

/// The app's global allocator: the system's, counting what is held once a worker arms it with a
/// limit, so a snippet that allocates past it fails instead of exhausting the computer's memory.
/// Until it is armed it only reads one atomic per allocation.
pub struct Limited;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    source: String,
    size: u32,
    scale: u32,
    ink: [u8; 4],
}

/// The worker's answer, before the pixels.
#[derive(Debug, Serialize, Deserialize)]
enum Header {
    Snippet { width: f32, height: f32, baseline: f32, pixel_width: u32, pixel_height: u32 },
    Invalid(String),
}

/// The fonts and standard library every snippet is laid out with.
struct Fonts {
    library: LazyHash<Library>,
    book: LazyHash<FontBook>,
    fonts: Vec<Font>,
}

/// The one-file world a snippet compiles in.
struct Sheet<'a> {
    fonts: &'a Fonts,
    source: Source,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

static LIMIT: AtomicUsize = AtomicUsize::new(0);
static HELD: AtomicIsize = AtomicIsize::new(0);

impl Limited {
    /// Starts counting, failing allocations once `limit` bytes are held.
    pub fn arm(limit: usize) {
        HELD.store(0, Ordering::SeqCst);
        LIMIT.store(limit, Ordering::SeqCst);
    }

    /// Whether `size` more bytes fit, counting them if they do.
    fn take(size: usize) -> bool {
        let limit = LIMIT.load(Ordering::Relaxed);
        if limit == 0 {
            return true;
        }
        let held = HELD.fetch_add(size as isize, Ordering::Relaxed) + size as isize;
        if held > limit as isize {
            HELD.fetch_sub(size as isize, Ordering::Relaxed);
            return false;
        }
        true
    }

    fn give(size: usize) {
        if LIMIT.load(Ordering::Relaxed) != 0 {
            HELD.fetch_sub(size as isize, Ordering::Relaxed);
        }
    }
}

// SAFETY: Every call is passed to the system allocator unchanged, or refused with a null pointer
// before it reaches it, which `GlobalAlloc` allows. A global allocator can only be written unsafe.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for Limited {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if !Self::take(layout.size()) {
            return std::ptr::null_mut();
        }
        // SAFETY: The caller's layout is passed on as given.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if !Self::take(layout.size()) {
            return std::ptr::null_mut();
        }
        // SAFETY: The caller's layout is passed on as given.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        Self::give(layout.size());
        // SAFETY: The pointer came from `System` with this layout.
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if size > layout.size() && !Self::take(size - layout.size()) {
            return std::ptr::null_mut();
        }
        // SAFETY: The pointer came from `System` with this layout.
        let moved = unsafe { System.realloc(pointer, layout, size) };
        if moved.is_null() {
            Self::give(size.saturating_sub(layout.size()));
        } else if size < layout.size() {
            Self::give(layout.size() - size);
        }
        moved
    }
}

impl Snippets {
    /// Starts workers as `program` followed by `WORKER_FLAG`.
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self::with_worker(vec![program.into(), PathBuf::from(WORKER_FLAG)])
    }

    /// Starts workers with the command line `worker`, program first.
    pub fn with_worker(worker: Vec<PathBuf>) -> Self {
        Self { worker, memory: Mutex::default() }
    }

    /// The answer for `request` if one is kept, without asking a worker.
    pub fn cached(&self, request: &Request) -> Option<Arc<Result<Snippet>>> {
        self.memory.lock().unwrap_or_else(|poison| poison.into_inner()).get(&Key::of(request)).cloned()
    }

    /// The snippet for `request`, from memory or a worker. Blocks while a worker typesets, so call
    /// it off the UI thread.
    pub fn get(&self, request: &Request) -> Arc<Result<Snippet>> {
        if let Some(answer) = self.cached(request) {
            return answer;
        }
        let answer = Arc::new(self.ask(request));
        let mut memory = self.memory.lock().unwrap_or_else(|poison| poison.into_inner());
        if memory.len() >= CACHE_LIMIT {
            memory.clear();
        }
        memory.insert(Key::of(request), answer.clone());
        answer
    }

    fn ask(&self, request: &Request) -> Result<Snippet> {
        let failed = |error: std::io::Error| Error::Worker(error.to_string());
        let (program, args) = self.worker.split_first().ok_or_else(|| Error::Worker("no worker program".into()))?;
        let mut command = Command::new(program);
        command.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        hide_window(&mut command);
        let mut child = command.spawn().map_err(failed)?;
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
            if let Some(status) = child.try_wait().map_err(failed)? {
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
        let output = reader.join().map_err(|_| Error::Worker("worker output thread".into()))?.map_err(failed)?;
        if !status.success() {
            return Err(Error::Stopped);
        }
        read_answer(&output)
    }
}

impl Key {
    fn of(request: &Request) -> Self {
        Self {
            source: request.source.clone(),
            size: request.size.to_bits(),
            scale: request.scale.to_bits(),
            ink: request.ink,
        }
    }
}

impl Fonts {
    fn new() -> Self {
        let fonts: Vec<Font> = FONTS.iter().flat_map(|data| Font::iter(Bytes::new(*data))).collect();
        Self {
            library: LazyHash::new(Library::builder().build()),
            book: LazyHash::new(FontBook::from_fonts(&fonts)),
            fonts,
        }
    }
}

impl World for Sheet<'_> {
    fn library(&self) -> &LazyHash<Library> {
        &self.fonts.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        &self.fonts.book
    }

    fn main(&self) -> FileId {
        self.source.id()
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.source.id() {
            return Ok(self.source.clone());
        }
        Err(FileError::AccessDenied)
    }

    fn file(&self, _id: FileId) -> FileResult<Bytes> {
        Err(FileError::AccessDenied)
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.fonts.get(index).cloned()
    }

    fn today(&self, _offset: Option<TypstDuration>) -> Option<Datetime> {
        None
    }
}

/* === Public Functions === */

/// Runs the worker: arms the memory limit, reads one request from standard input and answers on
/// standard output. Call it from `main` when the arguments hold `WORKER_FLAG`, before anything else.
pub fn serve() -> std::process::ExitCode {
    Limited::arm(MEMORY_LIMIT);
    let mut input = Vec::new();
    if std::io::stdin().read_to_end(&mut input).is_err() {
        return std::process::ExitCode::FAILURE;
    }
    let Ok(request) = serde_json::from_slice::<Request>(&input) else { return std::process::ExitCode::FAILURE };
    let answer = write_answer(&typeset(&request));
    let mut stdout = std::io::stdout().lock();
    match stdout.write_all(&answer).and_then(|_| stdout.flush()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(_) => std::process::ExitCode::FAILURE,
    }
}

/// Typesets `request` in this process. Snippets may run Typst code, so only the worker calls this;
/// the app goes through `Snippets`.
pub fn typeset(request: &Request) -> Result<Snippet> {
    if request.source.trim().is_empty() {
        return Err(Error::Empty);
    }
    static FONTS: OnceLock<Fonts> = OnceLock::new();
    let sheet = Sheet {
        fonts: FONTS.get_or_init(Fonts::new),
        source: Source::detached(document(request)),
    };
    let document: PagedDocument = typst::compile(&sheet)
        .output
        .map_err(|errors| Error::Typst(errors.iter().map(|error| error.message.to_string()).collect::<Vec<_>>().join("; ")))?;
    let page = document.pages().first().ok_or(Error::Empty)?;
    let size = page.frame.size();
    let (width, height) = (size.x.to_pt() as f32, size.y.to_pt() as f32);
    if width <= 0. || height <= 0. {
        return Err(Error::Empty);
    }
    if width * request.scale > MAX_SIDE as f32 || height * request.scale > MAX_SIDE as f32 {
        return Err(Error::TooLarge);
    }
    let pixmap = typst_render::render(
        page,
        &RenderOptions {
            pixel_per_pt: f64::from(request.scale).into(),
            render_bleed: false,
        },
    );
    let mut rgba = Vec::with_capacity(pixmap.pixels().len() * 4);
    for pixel in pixmap.pixels() {
        let color = pixel.demultiply();
        rgba.extend_from_slice(&[color.red(), color.green(), color.blue(), color.alpha()]);
    }
    Ok(Snippet {
        width,
        height,
        baseline: baseline(&page.frame, Point::zero()).unwrap_or(size.y).to_pt() as f32,
        pixel_width: pixmap.width(),
        pixel_height: pixmap.height(),
        rgba,
    })
}

/* === Private Functions === */

/// The Typst document for one snippet: a page that fits it, with no margin or fill, its text in
/// the app's font, size and ink, so it sits in a line of block text.
fn document(request: &Request) -> String {
    let [red, green, blue, alpha] = request.ink;
    format!(
        "#set page(width: auto, height: auto, margin: 0pt, fill: none)\n\
         #set text(font: (\"Roboto\", \"New Computer Modern Math\"), size: {size}pt, fill: rgb({red}, {green}, {blue}, {alpha}), top-edge: \"ascender\", bottom-edge: \"descender\")\n\
         #set par(spacing: 0pt)\n\
         #show raw: set text(font: \"Roboto Mono\")\n\
         #show math.equation: set text(font: \"New Computer Modern Math\", size: 1.2em)\n\
         {source}",
        size = request.size,
        source = request.source,
    )
}

fn write_answer(answer: &Result<Snippet>) -> Vec<u8> {
    let (header, pixels) = match answer {
        Ok(snippet) => (
            Header::Snippet {
                width: snippet.width,
                height: snippet.height,
                baseline: snippet.baseline,
                pixel_width: snippet.pixel_width,
                pixel_height: snippet.pixel_height,
            },
            snippet.rgba.as_slice(),
        ),
        Err(error) => (Header::Invalid(error.to_string()), &[][..]),
    };
    let mut out = serde_json::to_vec(&header).unwrap_or_default();
    out.push(b'\n');
    out.extend_from_slice(pixels);
    out
}

fn read_answer(output: &[u8]) -> Result<Snippet> {
    let newline = output.iter().position(|&byte| byte == b'\n').ok_or(Error::Stopped)?;
    let header: Header = serde_json::from_slice(&output[..newline]).map_err(|_| Error::Stopped)?;
    let pixels = &output[newline + 1..];
    match header {
        Header::Invalid(message) => Err(Error::Typst(message)),
        Header::Snippet {
            width,
            height,
            baseline,
            pixel_width,
            pixel_height,
        } => {
            if pixels.len() != pixel_width as usize * pixel_height as usize * 4 {
                return Err(Error::Stopped);
            }
            Ok(Snippet {
                width,
                height,
                baseline,
                pixel_width,
                pixel_height,
                rgba: pixels.to_vec(),
            })
        }
    }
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

    fn request(source: &str) -> Request {
        Request {
            source: source.to_owned(),
            size: 16.,
            scale: 2.,
            ink: [20, 20, 20, 255],
        }
    }

    #[::core::prelude::v1::test]
    fn calls_typeset_in_colour_on_the_text_baseline() {
        let snippet = typeset(&request("#box(fill: red, inset: 2pt)[boxed]")).unwrap();
        assert!(snippet.width > 30. && snippet.height > 10.);
        assert!(snippet.baseline > 0. && snippet.baseline <= snippet.height);
        assert_eq!(snippet.rgba.len(), (snippet.pixel_width * snippet.pixel_height * 4) as usize);
        assert!(snippet.rgba.chunks(4).any(|pixel| pixel[0] > 200 && pixel[1] < 120 && pixel[3] == 255), "the red box is drawn");
        assert!(typeset(&request("$#calc.pow(2, 8)$")).is_ok());
    }

    #[::core::prelude::v1::test]
    fn files_packages_and_mistakes_are_errors_with_typst_messages() {
        assert!(matches!(typeset(&request("#read(\"/etc/passwd\")")), Err(Error::Typst(_))));
        assert!(matches!(typeset(&request("#import \"@preview/cetz:0.3.0\"")), Err(Error::Typst(_))));
        let Err(Error::Typst(message)) = typeset(&request("#box(fill: nope)[x]")) else { panic!("an unknown variable fails") };
        assert!(message.contains("nope"), "{message}");
        assert_eq!(typeset(&request(" ")), Err(Error::Empty));
    }

    #[::core::prelude::v1::test]
    fn answers_survive_the_trip_from_the_worker() {
        let snippet = typeset(&request("#underline[x]")).unwrap();
        assert_eq!(read_answer(&write_answer(&Ok(snippet.clone()))), Ok(snippet));
        assert_eq!(read_answer(&write_answer(&Err(Error::Typst("bad".into())))), Err(Error::Typst("bad".into())));
        assert_eq!(read_answer(b"garbage"), Err(Error::Stopped));
    }

    #[::core::prelude::v1::test]
    fn a_missing_worker_is_an_error_that_is_kept() {
        let snippets = Snippets::with_worker(vec![PathBuf::from("/no/such/worker")]);
        assert!(matches!(snippets.get(&request("#box[x]")).as_ref(), Err(Error::Worker(_))));
        assert!(snippets.cached(&request("#box[x]")).is_some());
    }

    #[::core::prelude::v1::test]
    fn the_allocator_refuses_past_its_limit_once_armed() {
        // Counted Directly, Since the Test Binary Keeps the System Allocator.
        assert!(Limited::take(usize::MAX / 4), "unarmed, nothing is counted");
        Limited::arm(1000);
        assert!(Limited::take(600));
        assert!(!Limited::take(600));
        Limited::give(600);
        assert!(Limited::take(900));
        LIMIT.store(0, Ordering::SeqCst);
    }
}
