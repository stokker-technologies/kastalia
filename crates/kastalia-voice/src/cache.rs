/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Stable file names, per-clip work sharing and in-memory translation reuse.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io::Write;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

// Third Party Imports
use lru::LruCache;
use serde_json::json;
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

// Local Imports
use crate::{Audio, AudioFormat, Error, Language, Passage, Provider, Result, Speech, Synthesizer, Translation, Translator};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

type Flight = Arc<OnceLock<Result<Clip>>>;

/* === Structs === */

/// Lowercase hexadecimal SHA-256 of a versioned synthesis request.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ClipKey(String);

/// A requested clip and its origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clip {
    /// Stable identifier for finding an existing attachment.
    pub key: ClipKey,

    /// File ready to attach.
    pub audio: Audio,

    /// True when the device cache supplied the bytes.
    pub cached: bool,
}

/// Shares one in-flight operation per clip across callers of this speaker.
pub struct Speaker {
    synth: Arc<dyn Synthesizer>,
    cache: Option<PathBuf>,
    flights: Mutex<HashMap<ClipKey, Flight>>,
}

/// A translator that remembers recent successful translations in memory.
pub struct Translations {
    translator: Arc<dyn Translator>,
    recent: Mutex<LruCache<(&'static str, Passage), Translation>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl fmt::Display for ClipKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl ClipKey {
    /// Stable attachment name, including the encoding's file extension.
    pub fn file_name(&self, format: AudioFormat) -> String {
        format!("kastalia-{self}.{}", format.extension())
    }
}

impl Speaker {
    /// Use the supplied speech folder directly. Pass `None` to disable disk caching.
    pub fn new(synth: Arc<dyn Synthesizer>, cache: Option<PathBuf>) -> Self {
        Self { synth, cache, flights: Mutex::default() }
    }

    /// Load or synthesize one clip. Concurrent callers share failures too, but later calls can retry.
    pub fn speak(&self, speech: &Speech) -> Result<Clip> {
        speech.validate()?;
        let format = self.synth.format();
        let key = clip_key(speech, self.synth.provider().id, format);
        let flight = self.flights.lock().unwrap().entry(key.clone()).or_default().clone();
        flight.get_or_init(|| self.load(speech, &key, format));

        // A waiter finishing late must not remove the next attempt for the same key.
        let mut flights = self.flights.lock().unwrap();
        if flights.get(&key).is_some_and(|current| Arc::ptr_eq(current, &flight)) {
            flights.remove(&key);
        }
        drop(flights);
        // Move the bytes out for a single caller. Only concurrent readers need copies.
        Arc::unwrap_or_clone(flight).into_inner().expect("flight was initialized above")
    }

    fn load(&self, speech: &Speech, key: &ClipKey, format: AudioFormat) -> Result<Clip> {
        let path = self.cache.as_ref().map(|dir| dir.join(format!("{key}.{}", format.extension())));
        if let Some(file) = &path
            && let Ok(bytes) = fs::read(file)
        {
            if format.accepts(&bytes) {
                return Ok(Clip {
                    key: key.clone(),
                    audio: Audio { format, bytes },
                    cached: true,
                });
            }
            let _ = fs::remove_file(file);
        }

        let audio = self.synth.synthesize(speech)?;
        if audio.format != format || !format.accepts(&audio.bytes) {
            return Err(Error::InvalidAudio);
        }
        // A failed cache write should not discard audio the user has already paid for.
        if let Some(file) = path
            && let Err(error) = store(&file, &audio.bytes)
        {
            tracing::warn!(%error, "cannot cache speech audio");
        }
        Ok(Clip { key: key.clone(), audio, cached: false })
    }
}

impl Translations {
    /// Retain up to `capacity` passages, evicting the least recently used first.
    pub fn new(translator: Arc<dyn Translator>, capacity: NonZeroUsize) -> Self {
        Self {
            translator,
            recent: Mutex::new(LruCache::new(capacity)),
        }
    }
}

impl Translator for Translations {
    fn provider(&self) -> &Provider {
        self.translator.provider()
    }

    fn languages(&self, display: &str) -> Result<Vec<Language>> {
        self.translator.languages(display)
    }

    fn translate(&self, passage: &Passage) -> Result<Translation> {
        let key = (
            self.provider().id,
            Passage {
                text: normalize(&passage.text),
                from: passage.from.clone(),
                to: passage.to.clone(),
            },
        );
        if let Some(hit) = self.recent.lock().unwrap().get(&key) {
            return Ok(hit.clone());
        }
        let translated = self.translator.translate(passage)?;
        self.recent.lock().unwrap().put(key, translated.clone());
        Ok(translated)
    }
}

/* === Public Functions === */

/// Compute a clip identifier without contacting a provider. Normalize only text, preserving case.
pub fn clip_key(speech: &Speech, provider_id: &str, format: AudioFormat) -> ClipKey {
    // Keep fields sorted even when a workspace consumer enables serde_json's preserve_order.
    // Eight fractional digits distinguish adjacent f32 rates over the entire allowed range.
    let request = json!({
        "format": match format {
            AudioFormat::Mp3 => "mp3",
            AudioFormat::OggOpus => "ogg_opus",
            AudioFormat::Wav => "wav",
        },
        "language": speech.language,
        "provider": provider_id,
        "rate": format!("{:.8}", speech.rate),
        "text": normalize(&speech.text),
        "version": 1,
        "voice": speech.voice,
    });
    let hash = Sha256::digest(request.to_string().as_bytes());
    ClipKey(hash.iter().map(|byte| format!("{byte:02x}")).collect())
}

/* === Private Functions === */

fn normalize(text: &str) -> String {
    text.nfc().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

fn store(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let folder = file.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(folder)?;
    let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
    temporary.write_all(bytes)?;
    temporary.persist(file).map_err(|error| error.error)?;
    Ok(())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_identity() {
        let speech = Speech {
            text: "Café Sie".into(),
            voice: "Anna".into(),
            language: "de-DE".into(),
            rate: 1.0,
        };
        let key = clip_key(&speech, "test", AudioFormat::Mp3);
        assert_eq!(key.file_name(AudioFormat::Mp3), "kastalia-25de5f1ef1ff0519a0bf670e6245a83119cdc50033f1a6e7ac39c9141c3f32f7.mp3");
        let equivalent = Speech {
            text: "  Cafe\u{301}\n\t\u{a0}Sie  ".into(),
            ..speech.clone()
        };
        assert_eq!(key, clip_key(&equivalent, "test", AudioFormat::Mp3));
        assert_ne!(key, clip_key(&speech, "other", AudioFormat::Mp3));
        assert_ne!(key, clip_key(&speech, "test", AudioFormat::OggOpus));
        for changed in [
            Speech {
                text: "Café sie".into(),
                ..speech.clone()
            },
            Speech {
                rate: 1.0_f32.next_up(),
                ..speech.clone()
            },
            Speech {
                language: "de-CH".into(),
                ..speech.clone()
            },
            Speech { voice: "Berta".into(), ..speech.clone() },
        ] {
            assert_ne!(key, clip_key(&changed, "test", AudioFormat::Mp3));
        }
    }
}
