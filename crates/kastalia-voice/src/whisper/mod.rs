/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Local recognition through a reusable child process. The executable must dispatch
//! [`WORKER_FLAG`] to [`serve`] before application startup.

/* === Modules === */

mod inference;
mod mel;
mod protocol;
mod worker;

/* === Re-Exports === */

pub use worker::serve;

/* === Imports === */

// Standard Library Imports
use std::sync::Mutex;

// Third Party Imports

// Local Imports
use crate::worker::Worker;
use crate::{DetailedTranscript, Error, LOCAL_MODELS, Models, Provider, ProviderKind, Recognizer, Recording, Result, Transcript};
use protocol::{Header, MAX_SAMPLES};

/* === Constants === */

/// Language tokens shared by the pinned multilingual Base and Small tokenizers.
pub const LANGUAGES: &[&str] = &[
    "en", "zh", "de", "es", "ru", "ko", "fr", "ja", "pt", "tr", "pl", "ca", "nl", "ar", "sv", "it", "id", "hi", "fi", "vi", "he", "uk",
    "el", "ms", "cs", "ro", "da", "hu", "ta", "no", "th", "ur", "hr", "bg", "lt", "la", "mi", "ml", "cy", "sk", "te", "fa", "lv", "bn",
    "sr", "az", "sl", "kn", "et", "mk", "br", "eu", "is", "hy", "ne", "mn", "bs", "kk", "sq", "sw", "gl", "mr", "pa", "si", "km", "sn",
    "yo", "so", "af", "oc", "ka", "be", "tg", "sd", "gu", "am", "yi", "lo", "uz", "fo", "ht", "ps", "tk", "nn", "mt", "sa", "lb", "my",
    "bo", "tl", "mg", "as", "tt", "haw", "ln", "ha", "ba", "jw", "su",
];

/// Re-execute the application as a local speech worker.
pub const WORKER_FLAG: &str = "--transcribe-whisper";

// Serialize use of each model independently, even across short-lived recognizers.
static WORKERS: [Mutex<Option<Worker>>; LOCAL_MODELS.len()] = [const { Mutex::new(None) }; LOCAL_MODELS.len()];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A local Whisper provider. Recognition requires 16 kHz mono PCM and uses only the primary
/// language hint. Set it to `auto` or leave it empty for automatic detection.
pub struct WhisperRecognizer {
    models: Models,
    index: usize,
    provider: Provider,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl WhisperRecognizer {
    /// Select a catalog model without downloading or loading it.
    pub fn new(models: &Models, id: &str) -> Result<Self> {
        let index = LOCAL_MODELS.iter().position(|model| model.id == id).ok_or(Error::Invalid("unknown Whisper model"))?;
        let model = LOCAL_MODELS[index];
        Ok(Self {
            models: models.clone(),
            index,
            provider: Provider {
                id: format!("whisper-{id}"),
                name: model.name.into(),
                revision: format!("candle-{}", model.revision),
                kind: ProviderKind::Local,
            },
        })
    }
}

impl Recognizer for WhisperRecognizer {
    fn provider(&self) -> &Provider {
        &self.provider
    }

    fn recognize(&self, recording: &Recording) -> Result<Transcript> {
        Ok(self.recognize_with_segments(recording)?.transcript)
    }

    fn recognize_with_segments(&self, recording: &Recording) -> Result<DetailedTranscript> {
        if recording.sample_rate != 16_000 {
            return Err(Error::Invalid("Whisper requires 16 kHz mono PCM"));
        }
        if recording.pcm.is_empty() {
            return Err(Error::Invalid("recording is empty"));
        }
        if recording.pcm.len() > MAX_SAMPLES {
            return Err(Error::Invalid("Whisper recordings cannot exceed 10 minutes"));
        }
        let language = language(&recording.language)?;
        // Always take the generation lock before the worker slot, as writers do.
        let (_generation, path) = self.models.acquire(&LOCAL_MODELS[self.index])?;
        let mut slot = WORKERS[self.index].lock().map_err(|_| Error::Worker("worker lock poisoned".into()))?;
        let header = Header { path, language };
        let result = worker::request(&mut slot, header, &recording.pcm)?;
        Ok(DetailedTranscript {
            transcript: Transcript {
                text: result.text,
                language: result.language,
                confidence: None,
            },
            segments: Some(result.segments),
        })
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// Called under the exclusive generation lock, after all active requests finish.
pub(crate) fn release(id: &str, path: &std::path::Path) {
    if let Some(index) = LOCAL_MODELS.iter().position(|model| model.id == id)
        && let Ok(mut slot) = WORKERS[index].lock()
        && slot.as_ref().is_some_and(|worker| worker.path == path)
    {
        slot.take();
    }
}

fn language(tag: &str) -> Result<Option<String>> {
    let tag = tag.trim();
    if tag.is_empty() || tag.eq_ignore_ascii_case("auto") {
        return Ok(None);
    }
    let primary = tag.split('-').next().unwrap_or_default();
    if !(2..=3).contains(&primary.len()) || !primary.bytes().all(|c| c.is_ascii_alphabetic()) {
        return Err(Error::Invalid("invalid Whisper language tag"));
    }
    let primary = primary.to_ascii_lowercase();
    Ok(match primary.as_str() {
        "und" => None,
        "nb" => Some("no".into()),
        "fil" => Some("tl".into()),
        "jv" => Some("jw".into()),
        "cmn" | "yue" => Some("zh".into()),
        "in" => Some("id".into()),
        "iw" => Some("he".into()),
        _ if LANGUAGES.contains(&primary.as_str()) => Some(primary),
        _ => return Err(Error::Invalid("unsupported Whisper language")),
    })
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_hints() {
        for (tag, code) in [
            ("DE-CH", "de"),
            ("zh-Hant-TW", "zh"),
            ("nb-NO", "no"),
            ("jv-ID", "jw"),
            ("fil-PH", "tl"),
            ("cmn-Hans-CN", "zh"),
            ("iw-IL", "he"),
            ("in-ID", "id"),
        ] {
            assert_eq!(language(tag).unwrap().as_deref(), Some(code));
        }
        for tag in ["", "auto", "und"] {
            assert_eq!(language(tag).unwrap(), None);
        }
        assert!(language("x\0").is_err());
        assert!(language("rw-RW").is_err());
        assert!(language("st-ZA").is_err());
    }

    #[test]
    fn validates_before_starting_a_worker() {
        let dir = tempfile::tempdir().unwrap();
        let models = Models::new(dir.path());
        assert!(WhisperRecognizer::new(&models, "unknown").is_err());
        let recognizer = WhisperRecognizer::new(&models, "small").unwrap();
        assert_eq!(recognizer.provider().id, "whisper-small");
        assert_eq!(recognizer.provider().kind, ProviderKind::Local);
        let mut clip = Recording {
            pcm: vec![],
            sample_rate: 16_000,
            language: "en".into(),
            alternatives: vec![],
        };
        assert!(matches!(recognizer.recognize(&clip), Err(Error::Invalid(_))));
        clip.pcm.resize(MAX_SAMPLES + 1, 0);
        assert!(matches!(recognizer.recognize(&clip), Err(Error::Invalid(_))));
        clip.pcm.pop();
        assert!(matches!(recognizer.recognize(&clip), Err(Error::Model(_))));
        clip.sample_rate = 8_000;
        assert!(matches!(recognizer.recognize(&clip), Err(Error::Invalid(_))));
    }
}
