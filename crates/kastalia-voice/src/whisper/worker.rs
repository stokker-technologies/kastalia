/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Process supervision and the child-only whisper.cpp entry point.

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
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, get_lang_id, get_lang_str};

// Local Imports
use super::WORKER_FLAG;
use super::protocol::{self, Header, Recognition, Reply};
use crate::{Error, Result, Segment};

/* === Constants === */

const TIMEOUT: Duration = Duration::from_secs(120);
const IDLE: Duration = Duration::from_secs(180);

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

pub(super) struct Worker {
    path: PathBuf,
    input: ChildStdin,
    output: ChildStdout,
    timer: SyncSender<Duration>,
    supervisor: JoinHandle<bool>,
}

#[derive(Default)]
struct Engine {
    loaded: Option<(PathBuf, WhisperContext)>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Worker {
    pub(super) fn request(slot: &mut Option<Self>, header: Header, pcm: &[i16]) -> Result<Recognition> {
        let mut worker = match slot.take() {
            Some(worker) if worker.path == header.path && worker.timer.send(TIMEOUT).is_ok() => worker,
            _ => {
                let mut command = Command::new(std::env::current_exe().map_err(failed)?);
                command.arg(WORKER_FLAG);
                Self::start(command, &header.path, TIMEOUT).map_err(failed)?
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
        if let Some(language) = &header.language
            && (language.contains('\0') || get_lang_id(language).is_none())
        {
            return Err("unsupported Whisper language".into());
        }
        let context = match &self.loaded {
            Some((path, context)) if *path == header.path => context,
            Some(_) => return Err("worker model changed".into()),
            None => {
                let context =
                    WhisperContext::new_with_params(&header.path, Default::default()).map_err(|e| format!("cannot load model: {e}"))?;
                &self.loaded.insert((header.path, context)).1
            }
        };

        // Share only weights. Decoder state and prompts belong to a single recording.
        let mut state = context.create_state().map_err(|e| e.to_string())?;
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_language(header.language.as_deref());
        params.set_translate(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_print_special(false);
        state.full(params, samples).map_err(|e| e.to_string())?;
        let language = header.language.or_else(|| get_lang_str(state.full_lang_id_from_state()).map(str::to_owned));
        let mut text = String::new();
        let mut segments = Vec::new();
        for segment in state.as_iter() {
            let words = segment.to_str_lossy().map_err(|e| e.to_string())?;
            // Leading spaces encode word boundaries. Some languages have none.
            text.push_str(&words);
            segments.push(Segment {
                text: words.trim().to_owned(),
                start_ms: milliseconds(segment.start_timestamp()),
                end_ms: milliseconds(segment.end_timestamp()),
            });
        }
        Ok(Recognition {
            text: text.trim().to_owned(),
            segments,
            language,
        })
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

fn milliseconds(centiseconds: i64) -> u64 {
    (centiseconds.max(0) as u64).saturating_mul(10)
}

fn failed(error: io::Error) -> Error {
    Error::Worker(error.to_string())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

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
        if std::env::var(CHILD).as_deref() == Ok("native") {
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
                    start_ms: milliseconds(2),
                    end_ms: milliseconds(18),
                }],
                text,
                language: header.language,
            })
        });
        std::process::exit(i32::from(result.is_err()));
    }

    fn header(language: &str) -> Header {
        Header {
            path: "test.bin".into(),
            language: Some(language.into()),
        }
    }

    fn start(mode: &str) -> Worker {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "whisper::worker::tests::child", "--nocapture"]).env(CHILD, mode);
        let mut worker = Worker::start(command, Path::new("test.bin"), Duration::from_secs(10)).unwrap();
        let mut marker = [1];
        while marker[0] != 0 {
            worker.output.read_exact(&mut marker).unwrap();
        }
        worker
    }

    #[test]
    fn native_worker_reports_a_missing_model() {
        let dir = tempfile::tempdir().unwrap();
        let mut worker = start("native");
        let request = Header {
            path: dir.path().join("missing.bin"),
            language: Some("fr".into()),
        };
        let error = worker.exchange(&request, &[0]).unwrap().unwrap_err();
        assert!(error.contains("cannot load model"), "{error}");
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
