/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Process supervision and the child-only Candle entry point.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, ChildStdout, Command, ExitCode, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

// Third Party Imports

// Local Imports
use super::WORKER_FLAG;
use super::inference::Context;
use super::protocol::{self, Header, Recognition, Reply};
use crate::{Error, Result};

/* === Constants === */

const TIMEOUT: Duration = Duration::from_secs(120);
const IDLE: Duration = Duration::from_secs(180);

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

pub(super) struct Worker {
    pub(super) path: PathBuf,
    input: ChildStdin,
    output: ChildStdout,
    timer: SyncSender<Duration>,
    supervisor: JoinHandle<bool>,
}

#[derive(Default)]
struct Engine {
    loaded: Option<(PathBuf, Context)>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Worker {
    pub(super) fn request(slot: &mut Option<Self>, header: Header, pcm: &[i16]) -> Result<Recognition> {
        // Allow the same budget per 30 s encoder window, including in dev builds.
        let timeout = TIMEOUT * pcm.len().div_ceil(candle_transformers::models::whisper::N_SAMPLES).max(1) as u32;
        let mut worker = match slot.take() {
            Some(worker) if worker.path == header.path && worker.timer.send(timeout).is_ok() => worker,
            _ => {
                let mut command = Command::new(std::env::current_exe().map_err(failed)?);
                command.arg(WORKER_FLAG);
                Self::start(command, &header.path, timeout).map_err(failed)?
            }
        };
        let reply = worker.exchange(&header, pcm);
        match reply {
            Ok(reply) => {
                if worker.timer.send(IDLE).is_ok() {
                    *slot = Some(worker);
                }
                reply.map_err(Error::Worker)
            }
            Err(error) => {
                drop(worker.timer);
                if worker.supervisor.join().unwrap_or(false) {
                    Err(Error::Worker("transcription timed out".into()))
                } else {
                    Err(failed(error))
                }
            }
        }
    }

    fn start(mut command: Command, path: &Path, timeout: Duration) -> io::Result<Self> {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let input = child.stdin.take().expect("piped stdin");
        let output = child.stdout.take().expect("piped stdout");
        // A rendezvous either rearms the watchdog or reports that the idle process is gone.
        // Owning the child here lets a deadline interrupt blocked pipe writes as well as reads.
        let (timer, receiver) = mpsc::sync_channel(0);
        let supervisor = thread::Builder::new().name("whisper-watchdog".into()).spawn(move || {
            let mut duration = timeout;
            let expired = loop {
                match receiver.recv_timeout(duration) {
                    Ok(next) => duration = next,
                    Err(reason) => break reason == RecvTimeoutError::Timeout,
                }
            };
            let _ = child.kill();
            let _ = child.wait();
            expired
        })?;
        Ok(Self {
            path: path.to_owned(),
            input,
            output,
            timer,
            supervisor,
        })
    }

    fn exchange(&mut self, header: &Header, pcm: &[i16]) -> io::Result<Reply> {
        protocol::send_request(&mut self.input, header, pcm)?;
        protocol::receive_reply(&mut self.output)
    }
}

impl Engine {
    fn transcribe(&mut self, header: Header, samples: &[f32]) -> Reply {
        let context = match &mut self.loaded {
            Some((path, context)) if *path == header.path => context,
            Some(_) => return Err("worker model changed".into()),
            None => {
                let context = Context::load(&header.path).map_err(|e| format!("cannot load model: {e}"))?;
                &mut self.loaded.insert((header.path, context)).1
            }
        };
        context.transcribe(samples, header.language.as_deref()).map_err(|e| e.to_string())
    }
}

/* === Public Functions === */

/// Run the Whisper child before starting the GUI or installing application logging.
pub fn serve() -> ExitCode {
    let mut engine = Engine::default();
    match serve_with(io::stdin().lock(), io::stdout().lock(), |header, samples| engine.transcribe(header, samples)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/* === Private Functions === */

fn serve_with(mut input: impl Read, mut output: impl Write, mut transcribe: impl FnMut(Header, &[f32]) -> Reply) -> io::Result<()> {
    while let Some((header, samples)) = protocol::receive_request(&mut input)? {
        protocol::send_reply(&mut output, &transcribe(header, &samples))?;
    }
    Ok(())
}

fn failed(error: io::Error) -> Error {
    Error::Worker(error.to_string())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Segment;

    const CHILD: &str = "KASTALIA_WHISPER_TEST_CHILD";

    #[test]
    fn child() {
        if std::env::var_os(CHILD).is_none() {
            return;
        }
        // Separate the test harness's banner from the first binary frame.
        let mut output = io::stdout().lock();
        output.write_all(&[0]).unwrap();
        output.flush().unwrap();
        if std::env::var(CHILD).as_deref() == Ok("candle") {
            drop(output);
            std::process::exit(i32::from(serve() != ExitCode::SUCCESS));
        }
        let mut count = 0;
        let result = serve_with(io::stdin().lock(), output, |header, samples| {
            count += 1;
            match header.language.as_deref() {
                Some("error") => return Err("test error".into()),
                Some("stop") => std::process::exit(1),
                Some("hang") => thread::sleep(Duration::from_secs(30)),
                _ => {}
            }
            assert_eq!(samples, [-0.5, 0.0]);
            let text = format!("test {count}");
            Ok(Recognition {
                segments: vec![Segment {
                    text: text.clone(),
                    start_ms: 20,
                    end_ms: 180,
                }],
                text,
                language: header.language,
            })
        });
        std::process::exit(i32::from(result.is_err()));
    }

    fn header(language: &str) -> Header {
        Header {
            path: "test-model".into(),
            language: Some(language.into()),
        }
    }

    fn start(mode: &str) -> Worker {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "whisper::worker::tests::child", "--nocapture"]).env(CHILD, mode);
        let mut worker = Worker::start(command, Path::new("test-model"), Duration::from_secs(10)).unwrap();
        let mut marker = [1];
        while marker[0] != 0 {
            worker.output.read_exact(&mut marker).unwrap();
        }
        worker
    }

    #[test]
    fn candle_worker_reports_a_missing_model() {
        let dir = tempfile::tempdir().unwrap();
        let mut worker = start("candle");
        let request = Header {
            path: dir.path().join("missing"),
            language: Some("fr".into()),
        };
        let error = worker.exchange(&request, &[0]).unwrap().unwrap_err();
        assert!(error.contains("cannot load model"), "{error}");
    }

    #[test]
    #[ignore = "requires KASTALIA_WHISPER_MODEL pointing to an existing multilingual model directory"]
    fn transcribes_fixture_wav() {
        let path = std::env::var_os("KASTALIA_WHISPER_MODEL").expect("set KASTALIA_WHISPER_MODEL");
        // Canonical 44-byte PCM header, 16 kHz mono. Synthetic "Hello, this is a test."
        let wav = include_bytes!("../../tests/fixtures/hello.wav");
        assert_eq!(&wav[36..40], b"data");
        let pcm: Vec<_> = wav[44..].as_chunks::<2>().0.iter().map(|bytes| i16::from_le_bytes(*bytes)).collect();
        let mut worker = start("candle");
        worker.timer.send(TIMEOUT).unwrap();
        let reply = worker.exchange(&Header { path: path.into(), language: None }, &pcm).unwrap().unwrap();
        assert_eq!(reply.language.as_deref(), Some("en"));
        assert!(reply.text.to_lowercase().contains("test"), "{}", reply.text);
        assert!(!reply.segments.is_empty());
        assert!(reply.segments.iter().all(|s| s.start_ms < s.end_ms && s.end_ms <= pcm.len() as u64 / 16));
    }

    #[test]
    fn reuses_child_and_recovers_from_provider_error() {
        let mut slot = Some(start("mock"));
        let pcm = [-16384, 0];
        let first = Worker::request(&mut slot, header("fr"), &pcm).unwrap();
        assert_eq!(first.language.as_deref(), Some("fr"));
        assert_eq!(first.text, "test 1");
        assert_eq!(first.segments[0].start_ms, 20);
        assert_eq!(first.segments[0].end_ms, 180);
        assert!(matches!(Worker::request(&mut slot, header("error"), &pcm), Err(Error::Worker(message)) if message == "test error"));
        assert_eq!(Worker::request(&mut slot, header("it"), &pcm).unwrap().text, "test 3");
        assert!(Worker::request(&mut slot, header("stop"), &pcm).is_err());
        assert!(slot.is_none());
    }

    #[test]
    fn timeout_interrupts_a_stalled_reply() {
        let mut worker = start("mock");
        worker.timer.send(Duration::from_millis(100)).unwrap();
        assert!(worker.exchange(&header("hang"), &[0]).is_err());
        assert!(worker.supervisor.join().unwrap());
    }

    #[test]
    fn idle_deadline_reaps_child() {
        let worker = start("mock");
        worker.timer.send(Duration::from_millis(50)).unwrap();
        assert!(worker.supervisor.join().unwrap());
        assert!(worker.timer.send(TIMEOUT).is_err());
    }
}
