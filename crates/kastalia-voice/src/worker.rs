/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Shared process supervision and bounded frames for local inference.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::{Error, Result};

const IDLE: Duration = Duration::from_secs(180);

pub(crate) struct Worker {
    pub(crate) path: PathBuf,
    pub(crate) input: ChildStdin,
    pub(crate) output: ChildStdout,
    pub(crate) timer: SyncSender<Duration>,
    pub(crate) supervisor: JoinHandle<bool>,
}

impl Worker {
    pub(crate) fn request<T>(
        slot: &mut Option<Self>, flag: &str, path: &Path, timeout: Duration,
        exchange: impl FnOnce(&mut Self) -> io::Result<Result<T, String>>,
    ) -> Result<T> {
        let mut worker = match slot.take() {
            Some(worker) if worker.path == path && worker.timer.send(timeout).is_ok() => worker,
            _ => {
                let mut command = Command::new(std::env::current_exe().map_err(failed)?);
                command.arg(flag);
                Self::start(command, path, timeout).map_err(failed)?
            }
        };
        let reply = exchange(&mut worker);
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
                    Err(Error::Worker("local inference timed out".into()))
                } else {
                    Err(failed(error))
                }
            }
        }
    }

    pub(crate) fn start(mut command: Command, path: &Path, timeout: Duration) -> io::Result<Self> {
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
        let supervisor = thread::Builder::new().name("inference-watchdog".into()).spawn(move || {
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
}

fn failed(error: io::Error) -> Error {
    Error::Worker(error.to_string())
}

pub(crate) fn read_frame(mut reader: impl Read, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let mut length = [0; 4];
    if reader.read(&mut length[..1])? == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut length[1..])?;
    read_body(reader, length, limit).map(Some)
}

pub(crate) fn write_frame(mut writer: impl Write, bytes: &[u8], limit: usize) -> io::Result<()> {
    write_length(&mut writer, bytes.len(), limit)?;
    writer.write_all(bytes)
}

pub(crate) fn write_length(mut writer: impl Write, length: usize, limit: usize) -> io::Result<()> {
    validate(length, limit)?;
    writer.write_all(&(length as u32).to_le_bytes())
}

pub(crate) fn read_body(mut reader: impl Read, length: [u8; 4], limit: usize) -> io::Result<Vec<u8>> {
    let length = u32::from_le_bytes(length) as usize;
    validate(length, limit)?;
    let mut bytes = vec![0; length];
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn validate(length: usize, limit: usize) -> io::Result<()> {
    if length == 0 || length > limit {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid worker frame length"));
    }
    Ok(())
}
