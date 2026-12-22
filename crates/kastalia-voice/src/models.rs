/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Explicit installation of catalogued local models.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

// Third Party Imports
use reqwest::blocking::Client;
use sha2::{Digest, Sha256};

// Local Imports
use crate::{Error, Result};

/* === Constants === */

/// Multilingual OpenAI checkpoints. The pinned Hugging Face trees supply sizes and
/// LFS SHA-256 values. JSON files are Git blobs, hashed after checking their Git IDs.
/// See <https://huggingface.co/api/models/openai/whisper-base/tree/e37978b90ca9030d5170a5c07aadb050351a65bb>
/// and <https://huggingface.co/api/models/openai/whisper-small/tree/973afd24965f72e36ca33b3055d56a652f456b4d>.
pub const LOCAL_MODELS: &[LocalModel] = &[
    LocalModel {
        id: "base",
        name: "Whisper Base",
        languages: "multilingual",
        revision: "e37978b90ca9030d5170a5c07aadb050351a65bb",
        files: &[
            ModelFile {
                name: "config.json",
                url: "https://huggingface.co/openai/whisper-base/resolve/e37978b90ca9030d5170a5c07aadb050351a65bb/config.json",
                bytes: 1_983,
                sha256: "a153c53883a6799b6f056b4a8d1a515c9926d03994682ba88a7616618d7da0c1",
            },
            ModelFile {
                name: "tokenizer.json",
                url: "https://huggingface.co/openai/whisper-base/resolve/e37978b90ca9030d5170a5c07aadb050351a65bb/tokenizer.json",
                bytes: 2_480_466,
                sha256: "27fc476bfe7f17299480be2273fc0608e4d5a99aba2ab5dec5374b4482d1a566",
            },
            ModelFile {
                name: "model.safetensors",
                url: "https://huggingface.co/openai/whisper-base/resolve/e37978b90ca9030d5170a5c07aadb050351a65bb/model.safetensors",
                bytes: 290_403_936,
                sha256: "07cadb9f25677c8d50df603e66a98fbd842cce45047139baeb16e6219a1e807b",
            },
        ],
    },
    LocalModel {
        id: "small",
        name: "Whisper Small",
        languages: "multilingual",
        revision: "973afd24965f72e36ca33b3055d56a652f456b4d",
        files: &[
            ModelFile {
                name: "config.json",
                url: "https://huggingface.co/openai/whisper-small/resolve/973afd24965f72e36ca33b3055d56a652f456b4d/config.json",
                bytes: 1_967,
                sha256: "e6a2b489da1b5aed65a8eb8d1e7466fa867ad5643a8bc138ba708bd56b2875c4",
            },
            ModelFile {
                name: "tokenizer.json",
                url: "https://huggingface.co/openai/whisper-small/resolve/973afd24965f72e36ca33b3055d56a652f456b4d/tokenizer.json",
                bytes: 2_480_466,
                sha256: "27fc476bfe7f17299480be2273fc0608e4d5a99aba2ab5dec5374b4482d1a566",
            },
            ModelFile {
                name: "model.safetensors",
                url: "https://huggingface.co/openai/whisper-small/resolve/973afd24965f72e36ca33b3055d56a652f456b4d/model.safetensors",
                bytes: 966_995_080,
                sha256: "1d7734884874f1a1513ed9aa760a4f8e97aaa02fd6d93a3a85d27b2ae9ca596b",
            },
        ],
    },
];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Published metadata for one local model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalModel {
    /// Stable identifier for settings and lookup.
    pub id: &'static str,

    /// Display name.
    pub name: &'static str,

    /// Language coverage for display.
    pub languages: &'static str,

    /// Hugging Face commit used for all files.
    pub revision: &'static str,

    /// Complete download in transfer order.
    pub files: &'static [ModelFile],
}

/// One verified file in a model directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelFile {
    /// File name relative to the model directory.
    pub name: &'static str,

    /// Revision-pinned HTTPS source.
    pub url: &'static str,

    /// Exact file length.
    pub bytes: u64,

    /// Lowercase hexadecimal SHA-256.
    pub sha256: &'static str,
}

/// A directory of local models. Only catalog IDs can select files.
#[derive(Clone, Debug)]
pub struct Models {
    directory: PathBuf,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl LocalModel {
    /// Combined download size in bytes.
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|file| file.bytes).sum()
    }
}

impl Models {
    /// Supply the models directory itself, usually `cache.join("models")`.
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self { directory: directory.into() }
    }

    /// Resolve the current model directory. Before installation this path is absent.
    pub fn path(&self, id: &str) -> Result<PathBuf> {
        let root = self.directory.join(model(id)?.id);
        Ok(current(&root)?.unwrap_or_else(|| root.join("uninstalled")))
    }

    /// Check the directory and every file size without rehashing the weights.
    pub fn installed(&self, id: &str) -> bool {
        model(id).is_ok_and(|model| self.installed_path(model).is_ok())
    }

    pub(crate) fn installed_path(&self, model: &LocalModel) -> Result<PathBuf> {
        let missing = || Error::Model(format!("{} is missing or incomplete", model.id));
        let path = current(&self.directory.join(model.id))?.ok_or_else(missing)?;
        if !path.symlink_metadata().is_ok_and(|meta| meta.is_dir())
            || !model
                .files
                .iter()
                .all(|file| path.join(file.name).symlink_metadata().is_ok_and(|meta| meta.is_file() && meta.len() == file.bytes))
        {
            return Err(missing());
        }
        Ok(path)
    }

    /// Pin the current generation across validation, child startup and inference.
    #[cfg(any(feature = "whisper", feature = "translate-local", test))]
    pub(crate) fn acquire(&self, model: &LocalModel) -> Result<(fs::File, PathBuf)> {
        let file = lock_file(&self.directory.join(model.id))?;
        file.lock_shared().map_err(file_error)?;
        Ok((file, self.installed_path(model)?))
    }

    /// Verify all files before publishing the directory. Progress is cumulative across
    /// files. Cancellation is checked between reads and before publication.
    pub fn download(&self, id: &str, progress: impl FnMut(u64, u64), cancel: &AtomicBool) -> Result<PathBuf> {
        let model = model(id)?;
        check_cancel(cancel)?;
        let client = Client::builder()
            .https_only(true)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| Error::Network("cannot initialize model downloader"))?;
        self.install(
            model,
            |file| {
                let response = client.get(file.url).send().map_err(|_| Error::Network("could not download local model"))?;
                if !response.status().is_success() {
                    return Err(Error::Http(response.status().as_u16(), "could not download local model".into()));
                }
                if response.content_length().is_some_and(|len| len != file.bytes) {
                    return Err(Error::Model("unexpected download size".into()));
                }
                Ok(response)
            },
            progress,
            cancel,
        )
    }

    /// Remove the current installation. An absent model already satisfies this request.
    pub fn remove(&self, id: &str) -> Result<()> {
        let root = self.directory.join(model(id)?.id);
        if !root.try_exists().map_err(file_error)? {
            return Ok(());
        }
        let _lock = lock(&root)?;
        let Some(path) = current(&root)? else { return Ok(()) };
        fs::remove_file(root.join("current")).map_err(file_error)?;
        #[cfg(feature = "whisper")]
        crate::whisper::release(id, &path);
        #[cfg(feature = "translate-local")]
        crate::marian::release(id, &path);
        match fs::remove_dir_all(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result.map_err(file_error),
        }
    }

    fn install<R: Read>(
        &self, model: &LocalModel, mut fetch: impl FnMut(&ModelFile) -> Result<R>, mut progress: impl FnMut(u64, u64), cancel: &AtomicBool,
    ) -> Result<PathBuf> {
        check_cancel(cancel)?;
        let root = self.directory.join(model.id);
        fs::create_dir_all(&root).map_err(file_error)?;
        let part = tempfile::Builder::new().prefix("").rand_bytes(16).tempdir_in(&root).map_err(file_error)?;
        let deadline = Instant::now() + Duration::from_secs(30 * 60);
        let total = model.bytes();
        let mut done = 0;
        progress(0, total);
        for file in model.files {
            check_cancel(cancel)?;
            let mut source = fetch(file)?;
            let mut output = fs::File::create_new(part.path().join(file.name)).map_err(file_error)?;
            let mut sha = Sha256::new();
            let mut written = 0;
            let mut buffer = [0; 64 * 1024];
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
                if written > file.bytes {
                    return Err(Error::Model("download exceeds expected size".into()));
                }
                output.write_all(&buffer[..count]).map_err(file_error)?;
                sha.update(&buffer[..count]);
                progress(done + written, total);
            }
            if written != file.bytes {
                return Err(Error::Model(format!("incomplete download of {}", file.name)));
            }
            let digest: String = sha.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
            if digest != file.sha256 {
                return Err(Error::Model(format!("SHA-256 mismatch for {}", file.name)));
            }
            output.sync_all().map_err(file_error)?;
            done += written;
        }

        // Replacing nonempty directories with rename isn't portable. Publish the
        // verified generation by atomically replacing one small file instead.
        let mut pointer = tempfile::NamedTempFile::new_in(&root).map_err(file_error)?;
        pointer.write_all(part.path().file_name().unwrap().as_encoded_bytes()).map_err(file_error)?;
        pointer.as_file().sync_all().map_err(file_error)?;
        let _lock = lock(&root)?;
        check_cancel(cancel)?;
        let previous = match current(&root) {
            Err(Error::Invalid(_)) => {
                // Never follow a malformed pointer, even during cleanup.
                let quarantine = root.join(format!("invalid-{}", part.path().file_name().unwrap().to_string_lossy()));
                fs::rename(root.join("current"), quarantine).map_err(file_error)?;
                None
            }
            other => other?,
        };
        pointer.persist(root.join("current")).map_err(|e| file_error(e.error))?;
        let path = part.keep();
        if let Some(previous) = previous {
            #[cfg(feature = "whisper")]
            crate::whisper::release(model.id, &previous);
            #[cfg(feature = "translate-local")]
            crate::marian::release(model.id, &previous);
            if let Err(error) = fs::remove_dir_all(&previous) {
                tracing::warn!(%error, "could not remove previous local model");
            }
        }
        Ok(path)
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn current(root: &Path) -> Result<Option<PathBuf>> {
    match fs::read_to_string(root.join("current")) {
        Ok(name) if name.len() == 16 && name.bytes().all(|b| b.is_ascii_alphanumeric()) => Ok(Some(root.join(name))),
        Ok(_) => Err(Error::Invalid("invalid model directory name")),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => Err(Error::Invalid("invalid model directory encoding")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(file_error(e)),
    }
}

fn lock_file(root: &Path) -> Result<fs::File> {
    fs::File::options().create(true).truncate(false).read(true).write(true).open(root.join(".lock")).map_err(file_error)
}

fn lock(root: &Path) -> Result<fs::File> {
    let file = lock_file(root)?;
    file.lock().map_err(file_error)?;
    Ok(file)
}

fn model(id: &str) -> Result<&'static LocalModel> {
    #[cfg(feature = "translate-local")]
    if let Some(pair) = crate::TRANSLATION_PAIRS.iter().find(|pair| pair.model.id == id) {
        return Ok(&pair.model);
    }
    LOCAL_MODELS.iter().find(|model| model.id == id).ok_or(Error::Invalid("unknown local model"))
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
        files: &[
            ModelFile {
                name: "config.json",
                url: "fixture:config",
                bytes: 2,
                sha256: "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a",
            },
            ModelFile {
                name: "model.safetensors",
                url: "fixture:weights",
                bytes: 3,
                sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            },
        ],
        ..LOCAL_MODELS[0]
    };

    fn fixture(file: &ModelFile) -> Result<&'static [u8]> {
        match file.url {
            "fixture:config" => Ok(b"{}"),
            "fixture:weights" => Ok(b"abc"),
            _ => panic!("unexpected fetch"),
        }
    }

    #[cfg(feature = "translate-local")]
    #[test]
    fn translation_download() {
        let dir = tempfile::tempdir().unwrap();
        let models = Models::new(dir.path());
        let catalog = model("opus-mt-en-de").unwrap();
        let sample = LocalModel { files: SAMPLE.files, ..*catalog };
        let cancel = AtomicBool::new(false);
        let path = models.install(&sample, fixture, |_, _| {}, &cancel).unwrap();
        let corrupt = |file: &ModelFile| if file.name == "config.json" { Ok(&b"[]"[..]) } else { fixture(file) };
        assert!(matches!(models.install(&sample, corrupt, |_, _| {}, &cancel), Err(Error::Model(_))));
        assert_eq!(models.path(sample.id).unwrap(), path);
        assert_eq!(fs::read(path.join("config.json")).unwrap(), b"{}");
        assert!(!models.installed(sample.id));
        models.remove(sample.id).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn install_replace_and_remove() {
        let dir = tempfile::tempdir().unwrap();
        let models = Models::new(dir.path());
        let mut progress = Vec::new();
        let cancel = AtomicBool::new(false);
        let path = models.install(&SAMPLE, fixture, |done, total| progress.push((done, total)), &cancel).unwrap();
        assert_eq!(progress, [(0, 5), (2, 5), (5, 5)]);
        assert_eq!(path, models.path("base").unwrap());
        assert_eq!(fs::read(path.join("model.safetensors")).unwrap(), b"abc");
        assert!(models.installed_path(&SAMPLE).is_ok());
        fs::write(path.join("config.json"), b"x").unwrap();
        assert!(models.installed_path(&SAMPLE).is_err());
        let new_path = models.install(&SAMPLE, fixture, |_, _| assert_eq!(models.path("base").unwrap(), path), &cancel).unwrap();
        assert!(!path.exists());
        assert_eq!(new_path, models.path("base").unwrap());
        assert!(models.installed_path(&SAMPLE).is_ok());
        assert!(!models.installed("base"));
        assert!(models.path("../base").is_err());
        assert!(models.remove("../base").is_err());
        models.remove("base").unwrap();
        models.remove("base").unwrap();
        assert!(!new_path.exists());
    }

    #[test]
    fn generation_is_pinned_until_the_last_reader_finishes() {
        let dir = tempfile::tempdir().unwrap();
        let models = Models::new(dir.path());
        let path = models.install(&SAMPLE, fixture, |_, _| {}, &AtomicBool::new(false)).unwrap();
        let (first, loaded) = models.acquire(&SAMPLE).unwrap();
        let (second, _) = models.acquire(&SAMPLE).unwrap();
        assert_eq!(loaded, path);
        let writer = lock_file(path.parent().unwrap()).unwrap();
        drop(first);
        assert!(matches!(writer.try_lock(), Err(fs::TryLockError::WouldBlock)));
        drop(second);
        writer.try_lock().unwrap();
    }

    #[test]
    fn verified_install_quarantines_malformed_pointers() {
        let dir = tempfile::tempdir().unwrap();
        let models = Models::new(dir.path());
        let root = dir.path().join("base");
        fs::create_dir(&root).unwrap();
        for bad in [b"../untrusted".as_slice(), &[0xff]] {
            fs::write(root.join("current"), bad).unwrap();
            assert!(models.installed_path(&SAMPLE).is_err());
            let path = models.install(&SAMPLE, fixture, |_, _| {}, &AtomicBool::new(false)).unwrap();
            assert_eq!(models.installed_path(&SAMPLE).unwrap(), path);
            let quarantine = root.join(format!("invalid-{}", path.file_name().unwrap().to_string_lossy()));
            assert_eq!(fs::read(quarantine).unwrap(), bad);
        }
    }

    #[test]
    fn failed_or_cancelled_download_preserves_previous_copy() {
        let dir = tempfile::tempdir().unwrap();
        let models = Models::new(dir.path());
        let cancel = AtomicBool::new(false);
        let path = models.install(&SAMPLE, fixture, |_, _| {}, &cancel).unwrap();
        let entries = || dir.path().join("base").read_dir().unwrap().count();
        let before = entries();
        for data in ["ab", "abcd", "bad"] {
            let fetch = |file: &ModelFile| if file.url == "fixture:weights" { Ok(data.as_bytes()) } else { fixture(file) };
            assert!(matches!(models.install(&SAMPLE, fetch, |_, _| {}, &cancel), Err(Error::Model(_))));
        }
        let interrupted = |file: &ModelFile| if file.url == "fixture:weights" { Err(Error::Network("interrupted")) } else { fixture(file) };
        assert!(matches!(models.install(&SAMPLE, interrupted, |_, _| {}, &cancel), Err(Error::Network(_))));
        let result = models.install(&SAMPLE, fixture, |done, _| cancel.store(done == 5, Ordering::Relaxed), &cancel);
        assert_eq!(result, Err(Error::Cancelled));
        assert_eq!(models.path("base").unwrap(), path);
        assert!(models.installed_path(&SAMPLE).is_ok());
        assert_eq!(entries(), before);
    }
}
