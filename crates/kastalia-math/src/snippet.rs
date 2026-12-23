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
// and ends it. Its world can read only the built-in helpers and supplied project, with no packages or clock.
// The cache key includes the project fingerprint, source, size, scale and ink.

/* === Modules === */

pub mod cards;

/* === Re-Exports === */

pub use kastalia_bibliography::cited_keys;

/* === Imports === */

// Standard Library Imports
use std::alloc::{GlobalAlloc, Layout, System};
use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

// Third Party Imports
use kastalia_typst::{ANKI, BIBLIOGRAPHY, HELPERS, HELPERS_PATH, Project};
use serde::{Deserialize, Serialize};
use typst::diag::{FileError, FileResult};
use typst::foundations::{Bytes, Datetime, Duration as TypstDuration};
use typst::layout::Point;
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World, WorldExt};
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

/// The callout functions of the built-in helpers, which every snippet can call without importing them.
const CALLOUTS: &str = "#import \"/kastalia.typ\": callout, note, info, tip, success, warning, danger, example, question\n";

/* === Macros === */

/* === Type Aliases === */

type Selections = HashMap<String, Arc<[String]>>;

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

/// A borrowed project snapshot. Only a cache miss serializes its files.
#[derive(Clone, Copy)]
pub struct Job<'a> {
    request: &'a Request,
    project: Option<&'a Project>,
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
    memory: Mutex<HashMap<Key, Cached>>,
    cards: Mutex<cards::Cache>,
    selections: Mutex<Selections>,
}

/// The app's global allocator: the system's, counting what is held once a worker arms it with a
/// limit, so a snippet that allocates past it fails instead of exhausting the computer's memory.
/// Until it is armed it only reads one atomic per allocation.
pub struct Limited;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    project: Option<[u8; 32]>,
    bibliography: Vec<[u8; 32]>,
    source: String,
    size: u32,
    scale: u32,
    ink: [u8; 4],
}

struct Cached {
    answer: Arc<Result<Snippet>>,
    // Only check the full fingerprint if the worker tried to open /anki.typ.
    with_anki: Option<[u8; 32]>,
}

#[derive(Debug, PartialEq)]
struct Compilation<T> {
    result: Result<T>,
    read_anki: bool,
}

/// The header for a snippet reply. Only this reply kind carries RGBA pixels.
#[derive(Debug, Serialize, Deserialize)]
enum SnippetHeader {
    Snippet { width: f32, height: f32, baseline: f32, pixel_width: u32, pixel_height: u32, read_anki: bool },
    Invalid { message: String, read_anki: bool },
}

/// The fonts and standard library every snippet is laid out with.
struct Fonts {
    library: LazyHash<Library>,
    book: LazyHash<FontBook>,
    fonts: Vec<Font>,
}

/// The virtual world a snippet compiles in.
struct Sheet<'a> {
    fonts: &'a Fonts,
    project: Option<&'a Project>,
    read_anki: AtomicBool,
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

impl Request {
    /// Typesets with the given overlay. The job borrows it for cheap frame-by-frame lookups.
    pub fn with_project<'a>(&'a self, project: &'a Project) -> Job<'a> {
        Job { request: self, project: Some(project) }
    }
}

impl<'a> From<&'a Request> for Job<'a> {
    fn from(request: &'a Request) -> Self {
        Self { request, project: None }
    }
}

impl Snippets {
    /// Starts workers as `program` followed by `WORKER_FLAG`.
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self::with_worker(vec![program.into(), PathBuf::from(WORKER_FLAG)])
    }

    /// Starts workers with the command line `worker`, program first.
    pub fn with_worker(worker: Vec<PathBuf>) -> Self {
        Self {
            worker,
            memory: Mutex::default(),
            cards: Mutex::default(),
            selections: Mutex::default(),
        }
    }

    /// The answer for `request` if one is kept, without asking a worker.
    pub fn cached<'a>(&self, request: impl Into<Job<'a>>) -> Option<Arc<Result<Snippet>>> {
        let job = request.into();
        let keys = self.selection(job, false)?;
        let key = Self::key(job, &keys);
        self.lookup(&key, job.project)
    }

    fn lookup(&self, key: &Key, project: Option<&Project>) -> Option<Arc<Result<Snippet>>> {
        let memory = self.memory.lock().unwrap_or_else(|poison| poison.into_inner());
        let cached = memory.get(key)?;
        if cached.with_anki.is_some() && cached.with_anki != project.map(Project::snippet_fingerprint) {
            return None;
        }
        Some(cached.answer.clone())
    }

    /// The snippet for `request`, from memory or a worker. Blocks while a worker typesets, so call
    /// it off the UI thread.
    pub fn get<'a>(&self, request: impl Into<Job<'a>>) -> Arc<Result<Snippet>> {
        let request = request.into();
        let keys = self.selection(request, true).expect("selection populated");
        let key = Self::key(request, &keys);
        if let Some(answer) = self.lookup(&key, request.project) {
            return answer;
        }
        // Worker failures may have happened while resolving an import.
        let Compilation { result, read_anki } =
            self.ask(request, &keys).unwrap_or_else(|error| Compilation { result: Err(error), read_anki: true });
        let answer = Arc::new(result);
        let with_anki = if read_anki { request.project.map(Project::snippet_fingerprint) } else { None };
        let mut memory = self.memory.lock().unwrap_or_else(|poison| poison.into_inner());
        if memory.len() >= CACHE_LIMIT {
            memory.clear();
        }
        memory.insert(key, Cached { answer: answer.clone(), with_anki });
        answer
    }

    fn ask(&self, job: Job<'_>, keys: &[String]) -> Result<Compilation<Snippet>> {
        // Preserve the JSON Protocol for Standalone Snippets.
        let input = if let Some(project) = job.project {
            let mut input = vec![0];
            let project = selected_project(project, keys)?;
            bincode::serialize_into(&mut input, &(job.request, project)).map_err(|e| Error::Worker(e.to_string()))?;
            input
        } else {
            serde_json::to_vec(job.request).map_err(|e| Error::Worker(e.to_string()))?
        };
        read_snippet(&self.run(input, TIME_LIMIT)?)
    }

    fn run(&self, input: Vec<u8>, timeout: Duration) -> Result<Vec<u8>> {
        let output = run_worker(&self.worker, input, timeout)?;
        // The test harness prints its own banner before the child writes a zero byte.
        if self.worker.get(1).is_some_and(|arg| arg.as_os_str() == "--exact") {
            return Ok(output.splitn(2, |byte| *byte == 0).nth(1).unwrap_or_default().to_vec());
        }
        Ok(output)
    }

    // Only the blocking path parses Typst. The UI uses the cached targets
    // and the per-entry fingerprints computed in the project pass.
    fn selection(&self, job: Job<'_>, populate: bool) -> Option<Arc<[String]>> {
        if !job.project.is_some_and(|p| p.files().contains_key(BIBLIOGRAPHY)) {
            return Some(Arc::default());
        }
        let source = &job.request.source;
        if let Some(keys) = self.selections.lock().unwrap_or_else(|e| e.into_inner()).get(source) {
            return Some(keys.clone());
        }
        if !populate {
            return None;
        }
        let keys: Arc<[String]> = cited_keys(source).into();
        let mut cache = self.selections.lock().unwrap_or_else(|e| e.into_inner());
        if cache.len() >= CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(source.clone(), keys.clone());
        Some(keys)
    }

    fn key(job: Job<'_>, keys: &[String]) -> Key {
        let request = job.request;
        let bibliography = keys.iter().filter_map(|key| job.project?.bibliography().fingerprint(key)).collect();
        Key {
            project: job.project.map(Project::without_anki),
            bibliography,
            source: request.source.clone(),
            size: request.size.to_bits(),
            scale: request.scale.to_bits(),
            ink: request.ink,
        }
    }
}

impl Fonts {
    fn for_project(project: Option<&Project>) -> Arc<Self> {
        static BUNDLED: OnceLock<Arc<Fonts>> = OnceLock::new();
        let Some(project) = project else {
            return BUNDLED.get_or_init(|| Arc::new(Self::new(None))).clone();
        };
        Arc::new(Self::new(Some(project)))
    }

    fn new(project: Option<&Project>) -> Self {
        let mut fonts: Vec<Font> = FONTS.iter().flat_map(|data| Font::iter(Bytes::new(*data))).collect();
        if let Some(project) = project {
            for (path, data) in project.files() {
                if path.rsplit_once('.').is_some_and(|(_, ext)| matches!(ext.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc")) {
                    fonts.extend(Font::iter(Bytes::new(data.clone())));
                }
            }
        }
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
        let bytes = self.file(id)?;
        let text = std::str::from_utf8(&bytes).map_err(|_| FileError::InvalidUtf8)?;
        Ok(Source::new(id, text.to_owned()))
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        if id.root() != &VirtualRoot::Project {
            return Err(FileError::AccessDenied);
        }
        let path = id.vpath().get_without_slash();
        if path == ANKI {
            self.read_anki.store(true, Ordering::Relaxed);
        }
        if path == HELPERS_PATH {
            return Ok(Bytes::new(HELPERS.as_bytes()));
        }
        self.project.and_then(|p| p.files().get(path)).map(|data| Bytes::new(data.clone())).ok_or(FileError::AccessDenied)
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.fonts.get(index).cloned()
    }

    fn today(&self, _offset: Option<TypstDuration>) -> Option<Datetime> {
        None
    }
}

/* === Public Functions === */

/// Runs a Typst worker with bounded wall time. PDF export shares this pipe and termination path.
pub fn run_worker(worker: &[PathBuf], input: Vec<u8>, timeout: Duration) -> Result<Vec<u8>> {
    if timeout.is_zero() {
        return Err(Error::Timeout);
    }
    let deadline = Instant::now() + timeout;
    let failed = |error: std::io::Error| Error::Worker(error.to_string());
    let (program, args) = worker.split_first().ok_or_else(|| Error::Worker("no worker program".into()))?;
    let mut command = Command::new(program);
    if args.first().is_some_and(|arg| arg.as_os_str() == "--exact") {
        command.env("KASTALIA_TYPST_CHILD", "1");
    }
    command.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    hide_window(&mut command);
    let mut child = command.spawn().map_err(failed)?;
    let mut stdin = child.stdin.take().ok_or_else(|| Error::Worker("no worker input".into()))?;
    let mut stdout = child.stdout.take().ok_or_else(|| Error::Worker("no worker output".into()))?;
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let reader = std::thread::spawn(move || {
        let mut output = Vec::new();
        stdout.read_to_end(&mut output).map(|_| output)
    });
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
    Ok(output)
}

/// Runs the worker: arms the memory limit, reads one request from standard input and answers on
/// standard output. Call it from `main` when the arguments hold `WORKER_FLAG`, before anything else.
pub fn serve() -> std::process::ExitCode {
    Limited::arm(MEMORY_LIMIT);
    let mut input = Vec::new();
    if std::io::stdin().read_to_end(&mut input).is_err() {
        return std::process::ExitCode::FAILURE;
    }
    let Some(answer) = answer(input) else { return std::process::ExitCode::FAILURE };
    let mut stdout = std::io::stdout().lock();
    match stdout.write_all(&answer).and_then(|_| stdout.flush()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(_) => std::process::ExitCode::FAILURE,
    }
}

/* === Private Functions === */

fn selected_project<'a>(project: &'a Project, keys: &[String]) -> Result<Cow<'a, Project>> {
    if !project.files().contains_key(BIBLIOGRAPHY) {
        return Ok(Cow::Borrowed(project));
    }
    let yaml = project.bibliography().subset(keys.iter().map(String::as_str)).map_err(|e| Error::Worker(e.to_string()))?;
    Ok(Cow::Owned(project.for_snippet(yaml.as_deref())))
}

/// Dispatch the request before choosing the reply format.
fn answer(input: Vec<u8>) -> Option<Vec<u8>> {
    if input.first() == Some(&cards::REQUEST) {
        return cards::answer(input);
    }
    let (request, project) = match input.strip_prefix(&[0]) {
        Some(binary) => bincode::deserialize::<(Request, Project)>(binary).ok().map(|(request, project)| (request, Some(project))),
        None => serde_json::from_slice::<Request>(&input).ok().map(|request| (request, None)),
    }?;
    drop(input);
    let compiled = typeset_tracked(&request, project.as_ref());
    Some(write_snippet(&compiled.result, compiled.read_anki))
}

/// Typesets `request` in this process. Snippets may run Typst code, so only the worker calls this;
/// the app goes through `Snippets`.
fn typeset_tracked(request: &Request, project: Option<&Project>) -> Compilation<Snippet> {
    if request.source.trim().is_empty() {
        return Compilation {
            result: Err(Error::Empty),
            read_anki: false,
        };
    }
    let Compilation { result, read_anki } = compile(&Fonts::for_project(project), project, &document(request));
    Compilation {
        result: result.and_then(|doc| render(request, doc)),
        read_anki,
    }
}

/// Compile one independent document inside the worker, without rasterizing it.
fn compile(fonts: &Fonts, project: Option<&Project>, body: &str) -> Compilation<PagedDocument> {
    let imports = project.map(Project::imports).unwrap_or_default();
    let sources = if project.is_some_and(|p| p.files().contains_key(BIBLIOGRAPHY)) {
        "#show bibliography: none\n#bibliography(\"/bibliography.yml\", style: \"chicago-author-date\")\n"
    } else {
        ""
    };
    // Callouts Read the Same in a Line of Text as in a Block of Their Own; the Libraries Can Redefine Them.
    let text = format!("{CALLOUTS}{imports}{sources}{body}");
    let source = if project.is_some() {
        let path = VirtualPath::new("/.kastalia-main.typ").expect("fixed virtual path");
        Source::new(RootedPath::new(VirtualRoot::Project, path).intern(), text)
    } else {
        Source::detached(text)
    };
    let sheet = Sheet {
        fonts,
        project,
        source,
        read_anki: AtomicBool::default(),
    };
    let result = typst::compile(&sheet).output.map_err(|errors| {
        Error::Typst(
            errors
                .iter()
                .map(|error| {
                    if let Some(id) = error.span.id().filter(|&id| id != sheet.main()) {
                        let line =
                            sheet.range(error.span).and_then(|range| sheet.source(id).ok()?.lines().byte_to_line(range.start)).unwrap_or(0);
                        format!("{}:{}: {}", id.vpath().get_without_slash(), line + 1, error.message)
                    } else {
                        error.message.to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join("; "),
        )
    });
    Compilation {
        result,
        read_anki: sheet.read_anki.into_inner(),
    }
}

fn render(request: &Request, document: PagedDocument) -> Result<Snippet> {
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

/// Each reply kind defines its own JSON header and may append a binary payload.
fn write_frame(header: &impl Serialize, payload: &[u8]) -> Vec<u8> {
    let mut out = serde_json::to_vec(header).unwrap_or_default();
    out.push(b'\n');
    out.extend_from_slice(payload);
    out
}

fn read_frame<'a, H: Deserialize<'a>>(output: &'a [u8]) -> Result<(H, &'a [u8])> {
    let newline = output.iter().position(|&byte| byte == b'\n').ok_or(Error::Stopped)?;
    let header = serde_json::from_slice(&output[..newline]).map_err(|_| Error::Stopped)?;
    Ok((header, &output[newline + 1..]))
}

fn write_snippet(answer: &Result<Snippet>, read_anki: bool) -> Vec<u8> {
    let (header, pixels) = match answer {
        Ok(snippet) => (
            SnippetHeader::Snippet {
                width: snippet.width,
                height: snippet.height,
                baseline: snippet.baseline,
                pixel_width: snippet.pixel_width,
                pixel_height: snippet.pixel_height,
                read_anki,
            },
            snippet.rgba.as_slice(),
        ),
        Err(error) => (SnippetHeader::Invalid { message: error.to_string(), read_anki }, &[][..]),
    };
    write_frame(&header, pixels)
}

fn read_snippet(output: &[u8]) -> Result<Compilation<Snippet>> {
    let (header, pixels) = read_frame(output)?;
    match header {
        SnippetHeader::Invalid { message, read_anki } => Ok(Compilation {
            result: Err(Error::Typst(message)),
            read_anki,
        }),
        SnippetHeader::Snippet {
            width,
            height,
            baseline,
            pixel_width,
            pixel_height,
            read_anki,
        } => {
            if (pixel_width as usize).checked_mul(pixel_height as usize).and_then(|count| count.checked_mul(4)) != Some(pixels.len()) {
                return Err(Error::Stopped);
            }
            Ok(Compilation {
                result: Ok(Snippet {
                    width,
                    height,
                    baseline,
                    pixel_width,
                    pixel_height,
                    rgba: pixels.to_vec(),
                }),
                read_anki,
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

    fn typeset(request: &Request) -> Result<Snippet> {
        typeset_tracked(request, None).result
    }

    #[test]
    fn child() {
        if std::env::var_os("KASTALIA_TYPST_CHILD").is_some() {
            std::io::stdout().write_all(&[0]).unwrap();
            std::process::exit(if serve() == std::process::ExitCode::SUCCESS { 0 } else { 1 });
        }
    }

    pub(super) fn worker() -> Snippets {
        Snippets::with_worker(vec![
            std::env::current_exe().unwrap(),
            "--exact".into(),
            "snippet::tests::child".into(),
            "--nocapture".into(),
        ])
    }

    #[test]
    fn helpers_are_available_with_and_without_a_project() {
        let service = worker();
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join("kastalia.typ"), "#panic()").unwrap();
        std::fs::write(root.join("anki.typ"), "#import \"/kastalia.typ\": *\n#let card(body) = reference(body)").unwrap();
        let project = Project::load(&root.join("user"), root).unwrap();
        assert_eq!(project.skipped, ["kastalia.typ"]);
        let block = request("#import \"anki.typ\": card\n#card[Notes]");
        let card = service.get(block.with_project(&project));
        let direct = service.get(&request("#import \"/kastalia.typ\": *\n#reference[Notes]"));
        assert_eq!(card.as_ref().as_ref().unwrap(), direct.as_ref().as_ref().unwrap());
    }

    #[test]
    fn project_worker() {
        let service = worker();
        let tmp = tempfile::tempdir().unwrap();
        let user = tmp.path().join("user");
        let graph = tmp.path().join("graph");
        std::fs::create_dir_all(user.join("data")).unwrap();
        std::fs::create_dir(&graph).unwrap();
        std::fs::write(user.join("data/value.txt"), "OK").unwrap();
        std::fs::write(
            user.join("lib.typ"),
            r#"#let one() = read("data/value.txt")
#let two() = [old]"#,
        )
        .unwrap();
        let lib = graph.join("lib.typ");
        std::fs::write(&lib, r#"#let two() = read("/data/value.txt")"#).unwrap();
        let load = || Project::load(&user, &graph).unwrap();
        let project = load();
        let block = request("#one() #two()");
        let result = service.get(block.with_project(&project));
        let snippet = result.as_ref().as_ref().unwrap();
        assert!(snippet == &typeset(&request("OK OK")).unwrap());
        assert!(service.cached(&block).is_none());
        std::fs::write(&lib, "\n#let two() = missing()").unwrap();
        let broken = load();
        assert!(service.cached(block.with_project(&broken)).is_none());
        let error = service.get(block.with_project(&broken)).as_ref().as_ref().unwrap_err().to_string();
        assert!(error.contains("lib.typ:2"), "{error}");
        std::fs::write(&lib, "#let x = { let i = 0; while i >= 0 { i += 1 } }").unwrap();
        let result = service.get(block.with_project(&load()));
        assert!(matches!(result.as_ref(), Err(Error::Timeout | Error::Stopped | Error::Typst(_))));
        assert!(service.get(&request("still here")).is_ok());
    }

    pub(super) fn request(source: &str) -> Request {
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
    fn a_word_with_descenders_keeps_its_baseline() {
        let depth = |source: &str| typeset(&request(source)).map(|snippet| snippet.height - snippet.baseline).unwrap();
        assert!((depth("#text(red)[gap]") - depth("#text(red)[M]#text(red)[gap]")).abs() < 0.01);
    }

    #[::core::prelude::v1::test]
    fn callouts_typeset_without_an_import() {
        for source in ["#warning[Mind the gap]", "#tip(title: \"Shortcut\")[Press *Tab*]", "#callout(\"example\")[x]"] {
            let result = typeset(&request(source));
            assert!(result.is_ok(), "{source}: {:?}", result.err());
        }
        // A Snippet's Own Definition Still Wins.
        assert!(typeset(&request("#let note(body) = strong(body)\n#note[x]")).is_ok());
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
        for (result, read_anki) in [(Ok(snippet), true), (Err(Error::Typst("bad".into())), false)] {
            let bytes = write_snippet(&result, read_anki);
            assert_eq!(read_snippet(&bytes), Ok(Compilation { result, read_anki }));
        }
        assert_eq!(read_snippet(b"garbage"), Err(Error::Stopped));
    }

    #[test]
    fn a_reply_can_carry_structured_data_without_pixels() {
        let frame = write_frame(&["one", "two\nlines"], &[]);
        let (items, payload) = read_frame::<Vec<String>>(&frame).unwrap();
        assert_eq!(items, ["one", "two\nlines"]);
        assert!(payload.is_empty());
        assert_eq!(read_snippet(&frame), Err(Error::Stopped));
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

    #[test]
    fn cold_lookup_does_not_build_a_selection() {
        let service = worker();
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join(BIBLIOGRAPHY), "a: {type: Book}").unwrap();
        let project = Project::load(&tmp.path().join("user"), tmp.path()).unwrap();
        assert!(service.cached(request("@a").with_project(&project)).is_none());
        assert!(service.selections.lock().unwrap().is_empty());
    }

    #[test]
    fn changing_the_written_author_invalidates_the_snippet() {
        let service = worker();
        let tmp = tempfile::tempdir().unwrap();
        let load = |author| {
            let text = format!("acme: {{type: Book, date: 2020, author: {author}}}");
            std::fs::write(tmp.path().join(BIBLIOGRAPHY), text).unwrap();
            Project::load(&tmp.path().join("user"), tmp.path()).unwrap()
        };
        let block = request("@acme");
        let organization = load("{name: \"Acme, Inc.\"}");
        let rendered = service.get(block.with_project(&organization));
        let scalar = load("\"Acme, Inc.\"");
        assert!(service.cached(block.with_project(&scalar)).is_none());
        assert!(rendered.as_ref().as_ref().unwrap().rgba != service.get(block.with_project(&scalar)).as_ref().as_ref().unwrap().rgba);
    }

    #[test]
    fn worker_renders_block_quote_attribution_lines() {
        let service = worker();
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join(BIBLIOGRAPHY), "k: {type: Book, author: Adams, date: 2020}").unwrap();
        let project = Project::load(&tmp.path().join("user"), tmp.path()).unwrap();
        let body = typeset(&request("#quote(block: true)[Body]")).unwrap();
        for (attribution, text) in [("[@k]", "(Adams 2020)"), ("[#cite(<k>)]", "(Adams 2020)"), ("<k>", "Adams (2020)")] {
            let expected = typeset(&request(&format!("#quote(block: true, attribution: [{text}])[Body]"))).unwrap();
            let actual = service.get(request(&format!("#quote(block: true, attribution: {attribution})[Body]")).with_project(&project));
            let image = actual.as_ref().as_ref().unwrap();
            assert!(image.height > body.height && image.rgba == expected.rgba, "{attribution}");
        }
    }

    #[test]
    fn worker_cites_only_referenced_sources_and_prefers_local_labels() {
        let service = worker();
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(BIBLIOGRAPHY);
        let load = || Project::load(&tmp.path().join("user"), tmp.path()).unwrap();
        let article =
            kastalia_bibliography::import("sources.bib", "@article{diaz, author={Díaz, María}, title={Luz}, journal={Sol}, year={2020}}")
                .unwrap()
                .entries
                .remove(0);
        let yaml = kastalia_bibliography::entry_yaml(&article).unwrap();
        std::fs::write(&path, &yaml).unwrap();
        let project = load();
        let expected = typeset(&request("(Díaz 2020)")).unwrap();
        for source in ["@diaz", "#cite(<diaz>)"] {
            let actual = service.get(request(source).with_project(&project));
            let actual = actual.as_ref().as_ref().unwrap();
            assert_eq!((actual.width, actual.height), (expected.width, expected.height), "{source}");
            assert!(actual.rgba == expected.rgba, "{source}");
        }
        let local = request("#figure([a], caption: [X]) <diaz> @diaz");
        let image = service.get(local.with_project(&project));
        assert!(image.as_ref().as_ref().unwrap() == &typeset(&local).unwrap());
        std::fs::write(&path, format!("{yaml}other: {{type: Book}}\n")).unwrap();
        assert!(service.cached(request("@diaz").with_project(&load())).is_some());
        std::fs::write(&path, yaml.replace("2020", "2021")).unwrap();
        assert!(service.cached(request("@diaz").with_project(&load())).is_none());
    }
}
