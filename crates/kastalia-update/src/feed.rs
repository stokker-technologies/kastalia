/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The release feed: one small JSON document naming the newest version, its notes, its release page
// and, per platform and install kind, the signed file that updates that install. The release
// workflow writes it as `latest.json`; any static host or update service can serve the same shape.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;

// Third Party Imports
use semver::Version;
use serde::{Deserialize, Serialize};

// Local Imports
use crate::Release;
use crate::error::{Error, Result};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Feed {
    /// The newest version, as semver; a leading `v` is allowed.
    pub version: String,

    /// Release notes, in Markdown.
    #[serde(default)]
    pub notes: String,

    /// When the release was published, as RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pub_date: Option<String>,

    /// The page people can download the release from by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,

    /// The update file per `<os>-<arch>-<kind>`, such as `windows-x86_64-setup`,
    /// `macos-universal-app` or `linux-aarch64-appimage`.
    #[serde(default)]
    pub platforms: BTreeMap<String, Asset>,
}

/// One signed update file.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Asset {
    pub url: String,

    /// The file's `.sig`, as cargo-packager's signer writes it.
    pub signature: String,

    /// The file's size in bytes, for progress before the server says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Feed {
    pub fn parse(text: &str) -> Result<Self> {
        serde_json::from_str(text).map_err(|error| Error::Feed(error.to_string()))
    }

    pub fn version(&self) -> Result<Version> {
        let text = self.version.trim();
        Version::parse(text.strip_prefix('v').unwrap_or(text)).map_err(|error| Error::Feed(format!("version {text:?}: {error}")))
    }

    /// The release to offer an app at `current`, if the feed's is newer. It carries the asset under
    /// the first of `keys` the feed lists, when a key can check the file; see
    /// [`Install::platform_keys`](crate::Install::platform_keys).
    pub fn offer(&self, current: &Version, keys: &[String], verifiable: bool) -> Result<Option<Release>> {
        let version = self.version()?;
        if version <= *current {
            return Ok(None);
        }
        let asset = if verifiable { keys.iter().find_map(|key| self.platforms.get(key)).cloned() } else { None };
        Ok(Some(Release {
            version,
            notes: self.notes.trim().to_owned(),
            page: self.page.clone(),
            asset,
        }))
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Install;
    use std::path::PathBuf;

    fn feed() -> Feed {
        Feed::parse(
            r#"{
                "version": "v0.1.2",
                "notes": "Faster.\n",
                "page": "https://example.com/releases/v0.1.2",
                "platforms": {
                    "windows-x86_64-setup": { "url": "https://example.com/a-setup.exe", "signature": "c2ln" },
                    "macos-universal-app": { "url": "https://example.com/a.tar.gz", "signature": "c2ln", "size": 7 }
                }
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn offers_only_newer_versions() {
        let setup = Install::Setup { exe: PathBuf::from("kastalia.exe") }.keys_for("windows", "x86_64");
        assert!(feed().offer(&Version::new(0, 1, 2), &setup, true).unwrap().is_none());
        assert!(feed().offer(&Version::new(0, 2, 0), &setup, true).unwrap().is_none());
        let release = feed().offer(&Version::new(0, 1, 1), &setup, true).unwrap().unwrap();
        assert_eq!(release.version, Version::new(0, 1, 2));
        assert_eq!(release.notes, "Faster.");
    }

    #[test]
    fn picks_the_asset_for_the_install() {
        let current = Version::new(0, 1, 0);
        let app = Install::App {
            bundle: PathBuf::from("/Applications/Kastalia.app"),
        }
        .keys_for("macos", "aarch64");
        let offered = feed().offer(&current, &app, true).unwrap().unwrap();
        // macOS Builds Are Universal, So Either Architecture Finds the Universal Entry.
        assert_eq!(offered.asset.and_then(|asset| asset.size), Some(7));
        // A Package or Portable Install, or No Key, Only Gets the Page.
        assert!(feed().offer(&current, &Install::Package.keys_for("linux", "x86_64"), true).unwrap().unwrap().asset.is_none());
        assert!(feed().offer(&current, &app, false).unwrap().unwrap().asset.is_none());
    }

    #[test]
    fn refuses_a_feed_without_a_version() {
        assert!(Feed::parse("{}").is_err());
        assert!(
            Feed {
                version: "soon".into(),
                ..Feed::default()
            }
            .version()
            .is_err()
        );
    }
}
