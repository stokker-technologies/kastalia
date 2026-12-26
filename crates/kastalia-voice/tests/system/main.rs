/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Verify cache coordination across processes.

/* === Modules === */

#[path = "../support/mod.rs"]
mod support;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::env;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

// Third Party Imports

// Local Imports
use kastalia_voice::{Audio, AudioFormat, Provider, ProviderKind, Result, Speaker, Speech, Synthesizer, Voice, clip_key};

/* === Constants === */

const CHILD_CACHE: &str = "KASTALIA_VOICE_TEST_CHILD_CACHE";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

struct Fixture {
    provider: Provider,
    cache: PathBuf,
    child: Mutex<Option<Child>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Synthesizer for Fixture {
    fn provider(&self) -> &Provider {
        &self.provider
    }

    fn voices(&self, _: Option<&str>) -> Result<Vec<Voice>> {
        unreachable!()
    }

    fn synthesize(&self, _: &Speech) -> Result<Audio> {
        assert!(env::var_os(CHILD_CACHE).is_none(), "child repeated synthesis");
        // Wait for the other process to observe our lock before allowing publication.
        let mut child = Command::new(env::current_exe().unwrap())
            .args(["--exact", "shared_cache", "--nocapture"])
            .env(CHILD_CACHE, &self.cache)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.as_mut().unwrap()).lines();
        assert!(lines.any(|line| line.unwrap().contains("lock observed")));
        *self.child.lock().unwrap() = Some(child);
        Ok(Audio {
            bytes: support::mp3(),
            format: AudioFormat::Mp3,
        })
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[test]
fn shared_cache() {
    let temp = tempfile::tempdir().unwrap();
    let child_cache = env::var_os(CHILD_CACHE);
    let cache = child_cache.as_ref().map(PathBuf::from).unwrap_or_else(|| temp.path().to_owned());
    let fixture = Arc::new(Fixture {
        provider: Provider {
            id: "fixture".into(),
            revision: "1".into(),
            name: "Fixture".into(),
            kind: ProviderKind::Local,
        },
        cache: cache.clone(),
        child: Mutex::new(None),
    });
    let speech = Speech {
        text: "Hello".into(),
        language: "en-US".into(),
        voice: "Anna".into(),
        rate: 1.0,
    };
    let speaker = Speaker::new(fixture.clone(), Some(cache.clone()));
    if child_cache.is_some() {
        let key = clip_key(&speech, &fixture.provider, AudioFormat::Mp3);
        let lock = File::options().write(true).open(cache.join(format!("{key}.lock"))).unwrap();
        assert!(matches!(lock.try_lock(), Err(std::fs::TryLockError::WouldBlock)));
        println!("lock observed");
        let clip = speaker.speak(&speech).unwrap();
        assert!(clip.cached);
        assert_eq!(clip.audio.bytes, support::mp3());
    } else {
        assert!(!speaker.speak(&speech).unwrap().cached);
        let child = fixture.child.lock().unwrap().take().unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    }
}
