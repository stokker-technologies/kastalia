/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Device caching and sharing across worker threads.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fs;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Duration;

// Third Party Imports

// Local Imports
use kastalia_voice::{
    Audio, AudioFormat, Error, Language, Passage, Provider, ProviderKind, Result, Speaker, Speech, Synthesizer, Translation, Translations,
    Translator, Voice,
};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

struct Fake {
    provider: Provider,
    calls: AtomicUsize,
    start: Option<Barrier>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Fake {
    fn new() -> Self {
        Self {
            provider: Provider {
                id: "fixture",
                name: "Fixture".into(),
                kind: ProviderKind::Local,
            },
            calls: AtomicUsize::new(0),
            start: None,
        }
    }
}

impl Synthesizer for Fake {
    fn provider(&self) -> &Provider {
        &self.provider
    }

    fn format(&self) -> AudioFormat {
        if let Some(start) = &self.start {
            start.wait();
        }
        AudioFormat::Mp3
    }

    fn voices(&self, _: Option<&str>) -> Result<Vec<Voice>> {
        Ok(Vec::new())
    }

    fn synthesize(&self, _: &Speech) -> Result<Audio> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if self.start.is_some() {
            thread::sleep(Duration::from_millis(100));
        }
        Ok(Audio {
            bytes: b"ID3clip".to_vec(),
            format: AudioFormat::Mp3,
        })
    }
}

impl Translator for Fake {
    fn provider(&self) -> &Provider {
        &self.provider
    }

    fn languages(&self, _: &str) -> Result<Vec<Language>> {
        Ok(Vec::new())
    }

    fn translate(&self, passage: &Passage) -> Result<Translation> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if passage.text.is_empty() {
            return Err(Error::Network("offline"));
        }
        Ok(Translation {
            text: passage.text.clone(),
            detected: None,
        })
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn speech() -> Speech {
    Speech {
        text: "Hello".into(),
        language: "en-US".into(),
        voice: "Anna".into(),
        rate: 1.0,
    }
}

/* === Tests === */

#[test]
fn persistent_clips() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("speech");
    let provider = Arc::new(Fake::new());
    let speaker = || Speaker::new(provider.clone(), Some(cache.clone()));
    let first = speaker().speak(&speech()).unwrap();
    assert!(!first.cached);
    let path = cache.join(format!("{}.mp3", first.key));
    assert_eq!(fs::read(&path).unwrap(), first.audio.bytes);

    let second = speaker().speak(&Speech { text: " Hello\n".into(), ..speech() }).unwrap();
    assert!(second.cached);
    assert_eq!(second.audio, first.audio);
    assert_eq!(provider.calls.load(Ordering::Relaxed), 1);

    fs::write(&path, b"corrupt").unwrap();
    let repaired = speaker().speak(&speech()).unwrap();
    assert_eq!(repaired, first);
    assert_eq!(provider.calls.load(Ordering::Relaxed), 2);
    assert_eq!(fs::read(&path).unwrap(), first.audio.bytes);
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);
}

#[test]
fn single_flight() {
    let provider = Arc::new(Fake {
        start: Some(Barrier::new(2)),
        ..Fake::new()
    });
    // With no disk cache, only sharing the in-flight result can avoid a second synthesis.
    let speaker = Speaker::new(provider.clone(), None);
    thread::scope(|scope| {
        let first = scope.spawn(|| speaker.speak(&speech()).unwrap());
        let second = speaker.speak(&speech()).unwrap();
        assert_eq!(first.join().unwrap(), second);
    });
    assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
}

#[test]
fn translation_recency() {
    let provider = Arc::new(Fake::new());
    let cache = Translations::new(provider.clone(), NonZeroUsize::new(2).unwrap());
    let translate = |text: &str, from: Option<&str>, to: &str| {
        cache.translate(&Passage {
            text: text.into(),
            from: from.map(str::to_owned),
            to: to.into(),
        })
    };
    translate("Café noir", None, "de").unwrap();
    translate("Café noir", Some("fr"), "de").unwrap();
    translate(" Cafe\u{301}  noir\n", None, "de").unwrap();
    assert_eq!(provider.calls.load(Ordering::Relaxed), 2);
    translate("Café noir", None, "it").unwrap();
    translate("Café noir", None, "de").unwrap();
    assert_eq!(provider.calls.load(Ordering::Relaxed), 3);
    translate("Café noir", Some("fr"), "de").unwrap();
    assert_eq!(provider.calls.load(Ordering::Relaxed), 4);
    assert!(translate("", None, "it").is_err());
    assert!(translate("", None, "it").is_err());
    assert_eq!(provider.calls.load(Ordering::Relaxed), 6);
}
