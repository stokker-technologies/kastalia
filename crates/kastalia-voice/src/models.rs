/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Explicit installation of catalogued Whisper weights.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

// Third Party Imports
use reqwest::blocking::Client;
use sha2::{Digest, Sha256};

// Local Imports
use crate::{Error, Result};

/* === Constants === */

/// Multilingual whisper.cpp models. Sizes and SHA-256 values are the LFS size and oid
/// from <https://huggingface.co/api/models/ggerganov/whisper.cpp/tree/main>.
pub const LOCAL_MODELS: &[LocalModel] = &[
    LocalModel {
        id: "base",
        name: "Whisper Base",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin",
        bytes: 147_951_465,
        sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
        languages: "multilingual",
    },
    LocalModel {
        id: "small",
        name: "Whisper Small",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.bin",
        bytes: 487_601_967,
        sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
        languages: "multilingual",
    },
];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Published metadata for one local recognition model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalModel {
    /// Stable identifier for settings and lookup.
    pub id: &'static str,

    /// Display name.
    pub name: &'static str,

    /// HTTPS source of the weights.
    pub url: &'static str,

    /// Exact file length.
    pub bytes: u64,

    /// Lowercase hexadecimal digest of the file.
    pub sha256: &'static str,

    /// Language coverage for display.
    pub languages: &'static str,
}

/// A directory of local models. Only catalog IDs can select files.
#[derive(Clone, Debug)]
pub struct Models {
    directory: PathBuf,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Models {
    /// Supply the models directory itself, usually `cache.join("models")`.
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self { directory: directory.into() }
    }

    /// Destination for a known ID, whether or not it is installed.
    pub fn path(&self, id: &str) -> Result<PathBuf> {
        Ok(self.destination(model(id)?))
    }

    /// Check presence and size without hashing a large file again.
    pub fn installed(&self, id: &str) -> bool {
        model(id)
            .is_ok_and(|model| self.destination(model).symlink_metadata().is_ok_and(|file| file.is_file() && file.len() == model.bytes))
    }

    /// Download and verify a model before replacing any existing copy.
    /// Progress receives bytes written and the expected total. Cancellation is checked between reads.
    pub fn download(&self, id: &str, progress: impl FnMut(u64, u64), cancel: &AtomicBool) -> Result<PathBuf> {
        let model = model(id)?;
        check_cancel(cancel)?;
        let client = Client::builder()
            .https_only(true)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| Error::Network("cannot initialize model downloader"))?;
        let response = client.get(model.url).send().map_err(|_| Error::Network("could not download Whisper model"))?;
        if !response.status().is_success() {
            return Err(Error::Http(response.status().as_u16(), "could not download Whisper model".into()));
        }
        if response.content_length().is_some_and(|len| len != model.bytes) {
            return Err(Error::Model("unexpected download size".into()));
        }
        self.install(model, response, progress, cancel)
    }

    /// Remove a known model. An absent file already satisfies this request.
    pub fn remove(&self, id: &str) -> Result<()> {
        match fs::remove_file(self.path(id)?) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result.map_err(file_error),
        }
    }

    fn destination(&self, model: &LocalModel) -> PathBuf {
        self.directory.join(format!("ggml-{}.bin", model.id))
    }

    fn install(
        &self, model: &LocalModel, mut source: impl Read, mut progress: impl FnMut(u64, u64), cancel: &AtomicBool,
    ) -> Result<PathBuf> {
        check_cancel(cancel)?;
        fs::create_dir_all(&self.directory).map_err(file_error)?;
        // Unique names keep concurrent downloads independent. Drop removes an unpublished part.
        let mut part = tempfile::Builder::new().suffix(".part").tempfile_in(&self.directory).map_err(file_error)?;
        let mut sha = Sha256::new();
        let mut written = 0;
        let mut buffer = [0; 64 * 1024];
        let deadline = Instant::now() + Duration::from_secs(30 * 60);
        progress(0, model.bytes);
        loop {
            check_cancel(cancel)?;
            if Instant::now() >= deadline {
                return Err(Error::Network("model download timed out"));
            }
            let read = source.read(&mut buffer);
            check_cancel(cancel)?;
            let count = read.map_err(|_| Error::Network("interrupted model download"))?;
            if count == 0 {
                break;
            }
            written += count as u64;
            if written > model.bytes {
                return Err(Error::Model("download exceeds expected size".into()));
            }
            part.write_all(&buffer[..count]).map_err(file_error)?;
            sha.update(&buffer[..count]);
            progress(written, model.bytes);
        }
        if written != model.bytes {
            return Err(Error::Model("incomplete model download".into()));
        }
        let digest: String = sha.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
        if digest != model.sha256 {
            return Err(Error::Model("SHA-256 mismatch".into()));
        }
        part.as_file().sync_all().map_err(file_error)?;
        check_cancel(cancel)?;
        let path = self.destination(model);
        part.persist(&path).map_err(|err| file_error(err.error))?;
        Ok(path)
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn model(id: &str) -> Result<&'static LocalModel> {
    LOCAL_MODELS.iter().find(|model| model.id == id).ok_or(Error::Invalid("unknown Whisper model"))
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) { Err(Error::Cancelled) } else { Ok(()) }
}

fn file_error(error: io::Error) -> Error {
    Error::Model(error.to_string())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: LocalModel = LocalModel {
        bytes: 3,
        sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ..LOCAL_MODELS[0]
    };

    #[test]
    fn install_and_remove() {
        let dir = tempfile::tempdir().unwrap();
        let models = Models::new(dir.path());
        let mut progress = Vec::new();
        let path = models.install(&SAMPLE, &b"abc"[..], |done, total| progress.push((done, total)), &AtomicBool::new(false)).unwrap();
        assert_eq!(progress, [(0, 3), (3, 3)]);
        assert_eq!(path, models.path("base").unwrap());
        assert_eq!(fs::read(&path).unwrap(), b"abc");
        assert!(!models.installed("base"));
        assert!(models.path("../base").is_err());
        assert!(models.remove("../base").is_err());
        models.remove("base").unwrap();
        models.remove("base").unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn failed_or_cancelled_download_preserves_previous_copy() {
        struct Interrupted;
        impl Read for Interrupted {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::ConnectionReset.into())
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let models = Models::new(dir.path());
        let path = models.path("base").unwrap();
        fs::write(&path, b"old").unwrap();
        let cancel = AtomicBool::new(false);
        for data in ["ab", "abcd", "bad"] {
            assert!(matches!(models.install(&SAMPLE, data.as_bytes(), |_, _| {}, &cancel), Err(Error::Model(_))));
        }
        let interrupted = (&b"ab"[..]).chain(Interrupted);
        assert!(matches!(models.install(&SAMPLE, interrupted, |_, _| {}, &cancel), Err(Error::Network(_))));
        let result = models.install(&SAMPLE, &b"abc"[..], |done, _| cancel.store(done > 0, Ordering::Relaxed), &cancel);
        assert_eq!(result, Err(Error::Cancelled));
        assert_eq!(fs::read(path).unwrap(), b"old");
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }
}
