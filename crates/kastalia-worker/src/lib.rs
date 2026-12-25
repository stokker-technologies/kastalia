/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Runs work that may loop, crash or allocate without end in a helper process: the app's own
//! executable, started with a flag of its own. [`run`] hands it one request on standard input,
//! reads one answer from standard output, and stops it at the time limit. [`serve`] is the
//! helper's side. A helper that arms [`Limited`], the app's global allocator, also ends when it
//! allocates past its memory limit.

/* === Imports === */

// Standard Library Imports
use std::alloc::{GlobalAlloc, Layout, System};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/* === Constants === */

/// Set for a helper that a test starts from its own test binary.
pub const TEST_CHILD: &str = "KASTALIA_WORKER_CHILD";

/* === Structs === */

/// The app's global allocator: the system's, counting what is held once a worker arms it with a
/// limit, so work that allocates past it fails instead of exhausting the computer's memory.
/// Until it is armed it only reads one atomic per allocation.
pub struct Limited;

/* === Enums === */

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The helper ran past its time limit and was stopped.
    #[error("the helper took too long")]
    Timeout,

    /// The helper ended without an answer, by crashing or running out of its memory limit.
    #[error("the helper stopped before it finished")]
    Stopped,

    /// The helper could not be started or spoken to.
    #[error("{0}")]
    Failed(String),
}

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

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Failed(error.to_string())
    }
}

/* === Public Functions === */

/// Starts `worker`, a program and its arguments, sends it `input` and returns its answer.
pub fn run(worker: &[PathBuf], input: Vec<u8>, timeout: Duration) -> Result<Vec<u8>, Error> {
    if timeout.is_zero() {
        return Err(Error::Timeout);
    }
    let deadline = Instant::now() + timeout;
    let (program, args) = worker.split_first().ok_or_else(|| Error::Failed("no worker program".into()))?;
    let test = args.first().is_some_and(|arg| arg.as_os_str() == "--exact");
    let mut command = Command::new(program);
    if test {
        command.env(TEST_CHILD, "1");
    }
    command.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    hide_window(&mut command);
    let mut child = command.spawn()?;
    let mut stdin = child.stdin.take().ok_or_else(|| Error::Failed("no worker input".into()))?;
    let mut stdout = child.stdout.take().ok_or_else(|| Error::Failed("no worker output".into()))?;
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let reader = std::thread::spawn(move || {
        let mut output = Vec::new();
        stdout.read_to_end(&mut output).map(|_| output)
    });
    let status = loop {
        if let Some(status) = child.try_wait()? {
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
    let output = reader.join().map_err(|_| Error::Failed("worker output thread".into()))??;
    if !status.success() {
        return Err(Error::Stopped);
    }
    // A Test Binary Prints Its Own Banner Before the Zero Byte That Starts the Answer.
    Ok(if test { output.splitn(2, |byte| *byte == 0).nth(1).unwrap_or_default().to_vec() } else { output })
}

/// The helper's side of [`run`]: reads the request and writes what `answer` makes of it. Call it
/// from `main` before anything else starts.
pub fn serve(answer: impl FnOnce(Vec<u8>) -> Option<Vec<u8>>) -> ExitCode {
    let mut input = Vec::new();
    if std::io::stdin().read_to_end(&mut input).is_err() {
        return ExitCode::FAILURE;
    }
    let Some(answer) = answer(input) else { return ExitCode::FAILURE };
    let mut stdout = std::io::stdout().lock();
    match stdout.write_all(&answer).and_then(|()| stdout.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// The body of the test a test binary answers [`run`] from; it does nothing in an ordinary run.
pub fn test_child(serve: impl FnOnce() -> ExitCode) {
    if std::env::var_os(TEST_CHILD).is_some() {
        std::io::stdout().write_all(&[0]).expect("the parent reads the answer");
        std::process::exit(i32::from(serve() != ExitCode::SUCCESS));
    }
}

/// Keeps a console program started from the app from opening a window on Windows.
#[cfg(windows)]
pub fn hide_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub fn hide_window(_: &mut Command) {}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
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
    fn child() {
        test_child(|| {
            serve(|input| {
                if input == b"loop" {
                    std::thread::sleep(Duration::from_secs(60));
                }
                (input != b"fail").then_some(input)
            })
        });
    }

    #[test]
    fn a_helper_answers_fails_or_is_stopped() {
        let worker = [std::env::current_exe().unwrap(), "--exact".into(), "tests::child".into(), "--nocapture".into()];
        let run = |input: &[u8], seconds| run(&worker, input.to_vec(), Duration::from_secs(seconds));
        assert_eq!(run(b"a request", 30).unwrap(), b"a request");
        assert_eq!(run(b"fail", 30), Err(Error::Stopped));
        assert_eq!(run(b"loop", 1), Err(Error::Timeout));
        assert!(matches!(super::run(&[], Vec::new(), Duration::from_secs(1)), Err(Error::Failed(_))));
    }
}
