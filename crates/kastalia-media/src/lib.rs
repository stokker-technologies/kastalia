/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Incremental local audio decoding and playback.

/* === Modules === */

mod bundled;
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod native;
mod player;

/* === Re-Exports === */

pub use player::{Event, Player};

/* === Imports === */

// Standard Library Imports
use std::{
    fs::File,
    io::{Read, Seek},
    path::Path,
    time::Duration,
};

// Third Party Imports

// Local Imports

/* === Constants === */

const MAX_BYTES: usize = 4 * 1024 * 1024;

/* === Macros === */

/* === Type Aliases === */

pub type Result<T> = std::result::Result<T, Error>;

/* === Structs === */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub channels: usize,
    pub rate: u32,
    pub duration: Option<Duration>,
}

/// Interleaved frames starting at a position on the media timeline.
#[derive(Debug)]
pub struct Chunk {
    pub position: Duration,
    pub samples: Vec<f32>,
}

/// An open recording with a cursor measured in source frames.
pub struct Recording {
    format: Format,
    decoder: Box<dyn Decoder>,
    frame: u64,
    pending: Option<Chunk>,
}

/* === Enums === */

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("The file could not be read. {0}")]
    Read(#[from] std::io::Error),
    #[error("The file contains no audio.")]
    NotAudio,
    #[error("The {0} codec is not available.")]
    Codec(&'static str),
    #[error("The recording is damaged.")]
    Damaged,
    #[error("There is no output device.")]
    NoDevice,
    #[error("The output device failed.")]
    Device,
}

#[derive(Clone, Copy)]
enum Container {
    Adts,
    M4a,
    Mp4,
}

/* === Traits === */

/// A decoder stays on the thread that opened it.
trait Decoder {
    fn read(&mut self) -> Result<Option<Vec<f32>>>;
    /// Return the first frame available after repositioning.
    fn seek(&mut self, frame: u64) -> Result<u64>;
}

/* === Implementations === */

impl Container {
    fn unavailable(self) -> Error {
        Error::Codec(match self {
            Self::Adts => "AAC",
            Self::Mp4 | Self::M4a => "MP4 audio",
        })
    }
}

impl Format {
    fn new(channels: usize, rate: u32, frames: Option<u64>) -> Result<Self> {
        if !(1..=8).contains(&channels) || !(8000..=384000).contains(&rate) {
            return Err(Error::Damaged);
        }
        Ok(Self {
            channels,
            rate,
            duration: frames.map(|n| time(n, rate)),
        })
    }
}

impl Recording {
    /// Return the source format before device conversion.
    pub fn format(&self) -> Format {
        self.format
    }

    /// Probe the bytes because a blob's name is a hash.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let mut file = File::open(path)?;
        if !file.metadata()?.is_file() {
            return Err(Error::NotAudio);
        }
        let mut prefix = [0; 12];
        if file.read(&mut prefix)? < 8 {
            return Err(Error::NotAudio);
        }
        file.rewind()?;
        let container = match &prefix {
            [_, _, _, _, b'f', b't', b'y', b'p', b'M', b'4', b'A', _] => Some(Container::M4a),
            [_, _, _, _, b'f', b't', b'y', b'p', ..] => Some(Container::Mp4),
            [0xff, b, ..] if b & 0xf6 == 0xf0 => Some(Container::Adts),
            _ => None,
        };
        let (format, decoder) = if let Some(kind) = container { native::open(path, kind)? } else { guard(|| bundled::open(file))? };
        let mut recording = Self { format, decoder, frame: 0, pending: None };
        let first = recording.read()?.ok_or(Error::Damaged)?;
        recording.pending = Some(first);
        Ok(recording)
    }

    /// Return the next complete set of interleaved frames.
    pub fn read(&mut self) -> Result<Option<Chunk>> {
        if let Some(chunk) = self.pending.take() {
            return Ok(Some(chunk));
        }
        let Some(samples) = guard(|| self.decoder.read())? else { return Ok(None) };
        let channels = self.format.channels;
        if samples.is_empty() || samples.len() > MAX_BYTES / 4 || !samples.len().is_multiple_of(channels) {
            return Err(Error::Damaged);
        }
        let position = time(self.frame, self.format.rate);
        self.frame = self.frame.checked_add((samples.len() / channels) as u64).ok_or(Error::Damaged)?;
        Ok(Some(Chunk { position, samples }))
    }

    /// Decode the lead and retain the tail of the packet containing the target.
    pub fn seek(&mut self, position: Duration) -> Result<Duration> {
        let rate = self.format.rate;
        let position = self.format.duration.map_or(position, |end| position.min(end));
        let target = (position.as_secs_f64() * rate as f64).round() as u64;
        self.pending = None;
        self.frame = guard(|| self.decoder.seek(target))?;
        while self.frame < target {
            let start = self.frame;
            let Some(mut chunk) = self.read()? else { break };
            if self.frame > target {
                chunk.samples.drain(..(target - start) as usize * self.format.channels);
                chunk.position = time(target, rate);
                self.pending = Some(chunk);
                return Ok(time(target, rate));
            }
        }
        Ok(time(self.frame, rate))
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn time(n: u64, rate: u32) -> Duration {
    Duration::from_secs_f64(n as f64 / rate as f64)
}

fn guard<T>(run: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).map_err(|_| Error::Damaged)?
}

/* === Tests === */

#[cfg(test)]
mod tests {
    // Local Imports
    use super::*;

    #[test]
    fn codec_names_follow_the_container() {
        assert!(matches!(Container::Adts.unavailable(), Error::Codec("AAC")));
        for kind in [Container::Mp4, Container::M4a] {
            assert!(matches!(kind.unavailable(), Error::Codec("MP4 audio")));
        }
    }
}
