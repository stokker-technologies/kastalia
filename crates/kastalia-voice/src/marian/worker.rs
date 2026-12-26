/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Framed requests and replies for a single warm model generation.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::inference::Context;
use super::{WORKER_FLAG, validate};
use crate::worker::{Worker, read_frame, write_frame};

const TIMEOUT: Duration = Duration::from_secs(120);
const FRAME_LIMIT: usize = 256 * 1024;

type Reply = Result<String, String>;

#[derive(Serialize, Deserialize)]
struct Request {
    path: PathBuf,
    text: String,
}

pub(super) fn request(slot: &mut Option<Worker>, path: &Path, text: &str) -> crate::Result<String> {
    Worker::request(slot, WORKER_FLAG, path, TIMEOUT, |worker| {
        let request = Request { path: path.to_owned(), text: text.into() };
        write_frame(&mut worker.input, &serde_json::to_vec(&request)?, FRAME_LIMIT)?;
        worker.input.flush()?;
        let bytes = read_frame(&mut worker.output, FRAME_LIMIT)?.ok_or(io::ErrorKind::UnexpectedEof)?;
        Ok(serde_json::from_slice(&bytes)?)
    })
}

/// Serve Marian requests on standard I/O in the child process.
pub fn serve() -> ExitCode {
    let mut loaded = None;
    let result = serve_with(io::stdin().lock(), io::stdout().lock(), |request| {
        let context = match &mut loaded {
            Some((path, context)) if *path == request.path => context,
            Some(_) => return Err("worker model changed".into()),
            None => {
                let model = Context::load(&request.path).map_err(|e| format!("cannot load model: {e}"))?;
                &mut loaded.insert((request.path, model)).1
            }
        };
        context.translate(&request.text).map_err(|e| e.to_string())
    });
    if result.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn serve_with(mut input: impl Read, mut output: impl Write, mut translate: impl FnMut(Request) -> Reply) -> io::Result<()> {
    while let Some(bytes) = read_frame(&mut input, FRAME_LIMIT)? {
        let request: Request = serde_json::from_slice(&bytes)?;
        let reply = validate(&request.text).map_err(|e| e.to_string()).and_then(|()| translate(request));
        write_frame(&mut output, &serde_json::to_vec(&reply)?, FRAME_LIMIT)?;
        output.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consecutive_requests() {
        let mut input = Vec::new();
        for text in ["Hello", "", "你好"] {
            let request = Request { path: "café".into(), text: text.into() };
            write_frame(&mut input, &serde_json::to_vec(&request).unwrap(), FRAME_LIMIT).unwrap();
        }
        let mut output = Vec::new();
        serve_with(&input[..], &mut output, |r| {
            assert_eq!(r.path, Path::new("café"));
            Ok(r.text)
        })
        .unwrap();
        let mut replies = &output[..];
        let mut next = || serde_json::from_slice::<Reply>(&read_frame(&mut replies, FRAME_LIMIT).unwrap().unwrap()).unwrap();
        assert_eq!(next().unwrap(), "Hello");
        assert!(next().is_err());
        assert_eq!(next().unwrap(), "你好");
        assert!(replies.is_empty());
        assert!(serve_with(&u32::MAX.to_le_bytes()[..], io::sink(), |_| unreachable!()).is_err());
    }

    #[test]
    fn child() {
        if std::env::var_os("KASTALIA_MARIAN_TEST_CHILD").is_some() {
            // Separate the test harness banner from the binary protocol.
            io::stdout().write_all(&[0]).unwrap();
            io::stdout().flush().unwrap();
            std::process::exit(i32::from(serve() != ExitCode::SUCCESS));
        }
    }

    fn start(path: &Path) -> Option<Worker> {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "marian::worker::tests::child", "--nocapture"]).env("KASTALIA_MARIAN_TEST_CHILD", "1");
        let mut worker = Worker::start(command, path, TIMEOUT).unwrap();
        let mut marker = [1];
        while marker != [0] {
            worker.output.read_exact(&mut marker).unwrap();
        }
        Some(worker)
    }

    #[test]
    fn missing_model() {
        let dir = tempfile::tempdir().unwrap();
        let mut slot = start(dir.path());
        let error = request(&mut slot, dir.path(), "Hello").unwrap_err();
        assert!(matches!(error, crate::Error::Worker(message) if message.contains("cannot load model")));
    }

    #[test]
    #[ignore = "requires KASTALIA_MARIAN_MODEL pointing to an installed English to German model"]
    fn translates_german() {
        let path = PathBuf::from(std::env::var_os("KASTALIA_MARIAN_MODEL").expect("set KASTALIA_MARIAN_MODEL"));
        let mut slot = start(&path);
        let first = request(&mut slot, &path, "Good morning!").unwrap();
        assert!(first.to_lowercase().contains("morgen"), "{first}");
        let second = request(&mut slot, &path, "Thank you. Good morning!").unwrap();
        assert!(second.to_lowercase().contains("dank") && second.ends_with(&first), "{second}");
    }

    #[test]
    #[ignore = "requires KASTALIA_MARIAN_MODEL pointing to an installed English to Russian model"]
    fn translates_russian_vocabulary() {
        let path = PathBuf::from(std::env::var_os("KASTALIA_MARIAN_MODEL").expect("set KASTALIA_MARIAN_MODEL"));
        let mut slot = start(&path);
        for (input, expected) in [("soul", "душа"), ("to read", "читать"), ("“to read”", "“читать”"), ("to write", "писать")]
        {
            let output = request(&mut slot, &path, input).unwrap();
            assert_eq!(output.to_lowercase(), expected, "{input}");
        }
    }
}
