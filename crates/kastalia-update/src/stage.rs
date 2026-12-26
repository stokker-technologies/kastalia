/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A staged update: a verified release unpacked and ready to go in, waiting for the app to restart or
// quit. A small marker file in the updates folder records it, so an app that crashed or was killed
// before it could install still finds it at its next launch.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};

// Third Party Imports
use semver::Version;
use serde::{Deserialize, Serialize};

// Local Imports
use crate::error::Result;

/* === Constants === */

/// The marker's file name in the updates folder.
pub const MARKER: &str = "staged.json";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// One staged update.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Staged {
    /// The version it installs.
    #[serde(with = "version_text")]
    pub version: Version,

    /// What goes in: the new `.app` bundle, the new AppImage, or the folder of new Windows files.
    pub path: PathBuf,

    /// What it replaces: the bundle, the AppImage, or the install folder.
    pub target: PathBuf,

    /// Scratch space to delete once the update is in or dropped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scratch: Option<PathBuf>,

    /// The updates folder the marker lives in.
    #[serde(skip)]
    pub folder: PathBuf,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Staged {
    /// Records this update in its folder's marker.
    pub fn save(&self) -> Result<()> {
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        let marker = self.folder.join(MARKER);
        let partial = self.folder.join(format!("{MARKER}.part"));
        std::fs::write(&partial, text)?;
        std::fs::rename(&partial, &marker)?;
        Ok(())
    }

    /// The update recorded in `folder`, if a readable marker is there.
    pub fn load(folder: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(folder.join(MARKER)).ok()?;
        let mut staged: Self = serde_json::from_str(&text).ok()?;
        staged.folder = folder.to_owned();
        Some(staged)
    }

    /// Deletes the staged files, the scratch space and the marker.
    pub fn discard(&self) {
        remove(&self.path);
        if let Some(scratch) = &self.scratch {
            remove(scratch);
        }
        self.forget();
    }

    /// Deletes the marker and the helper's leftovers, keeping the files (they are in place now).
    pub fn forget(&self) {
        let _ = std::fs::remove_file(self.folder.join(MARKER));
    }
}

/* === Public Functions === */

/// Removes `path`, a file or a folder, ignoring failures.
pub fn remove(path: &Path) {
    if path.is_dir() {
        let _ = std::fs::remove_dir_all(path);
    } else {
        let _ = std::fs::remove_file(path);
    }
}

/* === Private Functions === */

/// Writes a version as its text, since `semver` is built without serde.
mod version_text {
    use semver::Version;
    use serde::{Deserialize as _, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(version: &Version, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(version)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Version, D::Error> {
        Version::parse(&String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marker_round_trips_and_discards() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("0.2.0");
        std::fs::create_dir_all(&path).unwrap();
        let staged = Staged {
            version: Version::new(0, 2, 0),
            path: path.clone(),
            target: PathBuf::from("/app"),
            scratch: None,
            folder: folder.path().to_owned(),
        };
        staged.save().unwrap();
        assert_eq!(Staged::load(folder.path()), Some(staged.clone()));
        staged.discard();
        assert!(!path.exists());
        assert_eq!(Staged::load(folder.path()), None);
    }
}
