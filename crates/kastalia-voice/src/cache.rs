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
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

// Third Party Imports
use lru::LruCache;
use serde_json::json;
use sha2::{Digest, Sha256};

// Local Imports
use crate::{Audio, AudioFormat, Error, Language, Passage, Provider, Result, Speech, Synthesizer, Translation, Translator, normalize};

/* === Constants === */

const MAX_CLIP: u64 = 16 * 1024 * 1024;

/* === Macros === */

/* === Type Aliases === */

type Flight = Arc<OnceLock<Result<Clip>>>;

type Flights = Mutex<HashMap<ClipKey, Flight>>;
type TranslationKey = (String, String, Passage);

/* === Structs === */

struct FlightGuard<'a> {
    flights: &'a Flights,
    key: &'a ClipKey,
    flight: &'a Flight,
}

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
    flights: Flights,
}

/// A translator that remembers recent successful translations in memory.
pub struct Translations {
    translator: Arc<dyn Translator>,
    recent: Mutex<LruCache<TranslationKey, Translation>>,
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

impl Drop for FlightGuard<'_> {
    fn drop(&mut self) {
        // A late waiter must not remove a newer attempt, even during unwinding.
        let mut flights = self.flights.lock().unwrap();
        if flights.get(self.key).is_some_and(|current| Arc::ptr_eq(current, self.flight)) {
            flights.remove(self.key);
        }
    }
}

impl Speaker {
    /// Use the supplied speech folder directly. Pass `None` to disable disk caching.
    pub fn new(synth: Arc<dyn Synthesizer>, cache: Option<PathBuf>) -> Self {
        Self { synth, cache, flights: Mutex::default() }
    }

    /// Load or synthesize one clip. Concurrent callers share failures too, but later calls can retry.
    pub fn speak(&self, speech: &Speech) -> Result<Clip> {
        let speech = speech.normalized();
        speech.validate()?;
        let format = self.synth.format();
        let key = normalized_key(&speech, self.synth.provider(), format);
        single_flight(&self.flights, &key, || self.load(&speech, &key, format))
    }

    fn load(&self, speech: &Speech, key: &ClipKey, format: AudioFormat) -> Result<Clip> {
        let Some(dir) = &self.cache else {
            return self.generate(speech, key, format);
        };
        let path = dir.join(format!("{key}.{}", format.extension()));
        let cached = || read_clip(&path, format).map_err(|error| Error::Cache(error.kind()));
        if let Some(audio) = cached()? {
            return Ok(Clip { key: key.clone(), audio, cached: true });
        }

        // Lock a stable sibling. Replacing the clip must never change the lock's identity.
        let _lock = lock_clip(dir, &path).map_err(|error| Error::Cache(error.kind()))?;
        if let Some(audio) = cached()? {
            return Ok(Clip { key: key.clone(), audio, cached: true });
        }
        let clip = self.generate(speech, key, format)?;
        // Return paid audio even if publication fails.
        if let Err(error) = store(&path, &clip.audio.bytes) {
            tracing::warn!(%error, "cannot cache speech audio");
        }
        Ok(clip)
    }

    fn generate(&self, speech: &Speech, key: &ClipKey, format: AudioFormat) -> Result<Clip> {
        let audio = self.synth.synthesize(speech)?;
        if audio.format != format || audio.bytes.len() as u64 > MAX_CLIP || !format.accepts(&audio.bytes) {
            return Err(Error::InvalidAudio);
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
            self.provider().id.clone(),
            self.provider().revision.clone(),
            Passage {
                text: normalize(&passage.text),
                from: passage.from.clone(),
                to: passage.to.clone(),
            },
        );
        if let Some(hit) = self.recent.lock().unwrap().get(&key) {
            return Ok(hit.clone());
        }
        let translated = self.translator.translate(&key.2)?;
        self.recent.lock().unwrap().put(key, translated.clone());
        Ok(translated)
    }
}

/* === Public Functions === */

/// Compute a clip identifier without contacting a provider. Normalize only text, preserving case.
pub fn clip_key(speech: &Speech, provider: &Provider, format: AudioFormat) -> ClipKey {
    normalized_key(&speech.normalized(), provider, format)
}

/* === Private Functions === */

fn single_flight(flights: &Flights, key: &ClipKey, load: impl FnOnce() -> Result<Clip>) -> Result<Clip> {
    let flight = flights.lock().unwrap().entry(key.clone()).or_default().clone();
    {
        let _guard = FlightGuard { flights, key, flight: &flight };
        flight.get_or_init(load);
    }
    // Move the bytes out for a single caller. Only concurrent readers need copies.
    Arc::unwrap_or_clone(flight).into_inner().expect("flight was initialized above")
}

fn normalized_key(speech: &Speech, provider: &Provider, format: AudioFormat) -> ClipKey {
    // Keep fields sorted even when a workspace consumer enables serde_json's preserve_order.
    // Eight fractional digits distinguish adjacent f32 rates over the entire allowed range.
    let request = json!({
        "format": match format {
            AudioFormat::Mp3 => "mp3",
            AudioFormat::OggOpus => "ogg_opus",
            AudioFormat::Wav => "wav",
        },
        "language": speech.language,
        "provider": provider.id,
        "rate": format!("{:.8}", speech.rate),
        "revision": provider.revision,
        "text": speech.text,
        "version": 2,
        "voice": speech.voice,
    });
    let hash = Sha256::digest(request.to_string().as_bytes());
    ClipKey(hash.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn lock_clip(dir: &Path, path: &Path) -> io::Result<File> {
    fs::create_dir_all(dir)?;
    let file = File::options().read(true).write(true).create(true).truncate(false).open(path.with_extension("lock"))?;
    file.lock()?;
    Ok(file)
}

fn read_clip(path: &Path, format: AudioFormat) -> io::Result<Option<Audio>> {
    // Check before opening so a pipe or device cannot stall the worker.
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() || meta.len() > MAX_CLIP => return Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
        Ok(_) => {}
    }
    let mut file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > MAX_CLIP {
        return Ok(None);
    }
    let mut header = [0; 12];
    if meta.len() < header.len() as u64 {
        return Ok(None);
    }
    file.read_exact(&mut header)?;
    if !format.accepts_header(&header) {
        return Ok(None);
    }
    let mut bytes = header.to_vec();
    file.take(MAX_CLIP + 1 - header.len() as u64).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != meta.len() || !format.accepts(&bytes) {
        return Ok(None);
    }
    Ok(Some(Audio { bytes, format }))
}

fn store(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let folder = file.parent().unwrap_or(Path::new("."));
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
    fn panic_cleanup() {
        let flights = Flights::default();
        let key = ClipKey("test".into());
        let result = std::panic::catch_unwind(|| single_flight(&flights, &key, || panic!("provider panic")));
        assert!(result.is_err());
        assert!(flights.lock().unwrap().is_empty());

        let newer = Flight::default();
        let _ = single_flight(&flights, &key, || {
            flights.lock().unwrap().insert(key.clone(), newer.clone());
            Err(Error::InvalidAudio)
        });
        assert!(Arc::ptr_eq(&flights.lock().unwrap()[&key], &newer));
    }

    #[test]
    fn stable_identity() {
        let speech = Speech {
            text: "Café Sie".into(),
            voice: "Anna".into(),
            language: "de-DE".into(),
            rate: 1.0,
        };
        let provider = Provider {
            id: "test".into(),
            revision: String::new(),
            name: "Fixture".into(),
            kind: crate::ProviderKind::Local,
        };
        let key = clip_key(&speech, &provider, AudioFormat::Mp3);
        let revised = Provider {
            revision: "v2".into(),
            ..provider.clone()
        };
        assert_ne!(key, clip_key(&speech, &revised, AudioFormat::Mp3));
        assert_eq!(key.file_name(AudioFormat::Mp3), "kastalia-6af5e14a9ee5cdf607c2bb3545aa327bbf9decf1f283158f58401f4062b74e63.mp3");
        let equivalent = Speech {
            text: "  Cafe\u{301}\n\t\u{a0}Sie  ".into(),
            ..speech.clone()
        };
        assert_eq!(key, clip_key(&equivalent, &provider, AudioFormat::Mp3));
        assert_ne!(key, clip_key(&speech, &Provider { id: "other".into(), ..provider.clone() }, AudioFormat::Mp3));
        assert_ne!(key, clip_key(&speech, &provider, AudioFormat::OggOpus));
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
            assert_ne!(key, clip_key(&changed, &provider, AudioFormat::Mp3));
        }
    }
}
