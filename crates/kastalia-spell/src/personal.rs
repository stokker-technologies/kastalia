/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The personal word list: words added from the editor, one per line in a plain text file the
// person can also edit by hand. A word written in lower case is accepted in any capitalisation;
// one with capitals only as written or in all capitals. The file is read again when it changes,
// looked at no more than every few seconds.

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};

// Third Party Imports

// Local Imports

/* === Constants === */

/// How long the file is trusted before its modification time is looked at again.
const RECHECK: Duration = Duration::from_secs(2);

/* === Structs === */

/// The personal word list and the file it is kept in, if any.
#[derive(Default)]
pub struct Personal {
    path: Option<PathBuf>,
    words: RwLock<BTreeSet<String>>,

    /// When the file was last looked at, and its modification time then.
    seen: Mutex<Option<(Instant, Option<SystemTime>)>>,
}

/* === Implementations === */

impl Personal {
    /// The word list kept in `path`, read now; a missing file is an empty list.
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let personal = Self {
            path: Some(path.into()),
            ..Self::default()
        };
        personal.reload();
        personal
    }

    /// The file the words are kept in.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// How many words the list holds.
    pub fn len(&self) -> usize {
        self.words.read().map_or(0, |words| words.len())
    }

    /// Whether the list holds no words.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether `word` is in the list, in a capitalisation the list accepts.
    pub fn contains(&self, word: &str) -> bool {
        let Ok(words) = self.words.read() else { return false };
        words.contains(word)
            || words.contains(&word.to_lowercase())
            || (word.chars().all(|c| !c.is_lowercase()) && words.iter().any(|known| known.to_uppercase() == word))
    }

    /// Adds `word` to the list and to the end of its file.
    pub fn add(&self, word: &str) {
        let word = word.trim();
        if word.is_empty() || self.contains(word) {
            return;
        }
        if let Ok(mut words) = self.words.write() {
            words.insert(word.to_owned());
        }
        let Some(path) = &self.path else { return };
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::OpenOptions::new().create(true).append(true).open(path))
            .and_then(|mut file| writeln!(file, "{word}"));
        if let Err(error) = written {
            tracing::warn!("cannot add {word} to {}: {error}", path.display());
        }
        self.mark_seen();
    }

    /// Reads the file again if it changed since it was last read.
    pub fn refresh(&self) {
        let Some(path) = &self.path else { return };
        {
            let Ok(seen) = self.seen.lock() else { return };
            if seen.is_some_and(|(at, _)| at.elapsed() < RECHECK) {
                return;
            }
        }
        let modified = modified(path);
        let changed = self.seen.lock().is_ok_and(|seen| seen.is_none_or(|(_, before)| before != modified));
        if changed {
            self.reload();
        } else if let Ok(mut seen) = self.seen.lock() {
            *seen = Some((Instant::now(), modified));
        }
    }

    fn reload(&self) {
        let Some(path) = &self.path else { return };
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let read: BTreeSet<String> =
            text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')).map(str::to_owned).collect();
        if let Ok(mut words) = self.words.write() {
            *words = read;
        }
        self.mark_seen();
    }

    fn mark_seen(&self) {
        let modified = self.path.as_deref().and_then(modified);
        if let Ok(mut seen) = self.seen.lock() {
            *seen = Some((Instant::now(), modified));
        }
    }
}

/* === Private Functions === */

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|metadata| metadata.modified()).ok()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn added_words_persist_and_match_capitals() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("words.txt");
        let personal = Personal::open(&path);
        personal.add("kastalia");
        personal.add("GPUI");
        assert!(personal.contains("Kastalia") && personal.contains("KASTALIA"));
        assert!(personal.contains("GPUI") && !personal.contains("gpui"));
        let again = Personal::open(&path);
        assert_eq!(again.len(), 2);
        assert!(again.contains("kastalia"));
    }
}
