/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Blob stores as Harmos storage layouts. Every root a graph keeps its files in carries a stamp naming
// its format and version, so a build refuses a root written by a newer one instead of misreading it.

/* === Modules === */

/* === Re-Exports === */

pub use harmos_storage::{Incompatible, IncompatibleReason, LayoutFingerprint, OpenOutcome, StorageFormat, StorageLayout};

/* === Imports === */

// Standard Library Imports
use std::num::NonZeroU32;

// Third Party Imports
use harmos_storage::Identifier;

// Local Imports
use crate::{Error, Result, hash, relative};

/* === Constants === */

/// The format of a content-addressed root, on disk or in a bucket: `ab/abcdef…` under the root.
pub const FORMAT: &str = "kastalia.blobs";

/// The format of the in-memory store, which keeps nothing between processes.
pub const MEMORY_FORMAT: &str = "kastalia.blobs.memory";

/// The layout version this build writes. Version 1 is the layout every release has written.
pub const VERSION: u32 = 1;

/// The oldest layout version this build upgrades.
pub const MINIMUM: u32 = 1;

/// The stamp file (or object) at a root's top: `<format> <version>`. Blob names are hashes inside
/// two-letter folders, so the stamp is never taken for a blob.
pub const STAMP: &str = "kastalia-blobs.format";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// The format a blob root declares.
pub fn format() -> StorageFormat {
    declared(FORMAT, VERSION, MINIMUM)
}

/// The format the in-memory store declares; it has one layout and nothing to upgrade.
pub fn memory_format() -> StorageFormat {
    declared(MEMORY_FORMAT, 1, 1)
}

/// The stamp text a root of this build's layout carries.
pub fn stamp() -> String {
    format!("{FORMAT} {VERSION}\n")
}

/// The digest of the addressing scheme: where a blob lives under the root and where the stamp is.
/// A change to either must bump [`VERSION`] and declare how older roots move.
pub fn fingerprint() -> LayoutFingerprint {
    let example = relative(&hash(b"")).map(|path| path.to_string_lossy().replace('\\', "/")).unwrap_or_default();
    LayoutFingerprint::of(format!("blob {example}\nstamp {STAMP}\n{}", stamp()).as_bytes())
}

/// How a root with `found` stamp text opens, before any upgrade runs. A root without a stamp is
/// either new or written before stamps existed, by a release that wrote layout 1, so it is current.
pub fn classify(found: Option<&str>) -> Result<OpenOutcome> {
    let Some(text) = found else { return Ok(OpenOutcome::Current) };
    let format = format();
    let version = text.trim().split_once(' ').filter(|(id, _)| *id == FORMAT).and_then(|(_, version)| version.trim().parse::<u32>().ok());
    match format.classify(version).map_err(|refusal| Error::Incompatible(Box::new(refusal)))? {
        None => Ok(OpenOutcome::Current),
        // No Upgrade Steps Exist Yet; the First One Rewrites the Root Here, Then Restamps It.
        Some(from) => Ok(OpenOutcome::Upgraded { from, to: format.version }),
    }
}

/* === Private Functions === */

fn declared(id: &str, version: u32, minimum: u32) -> StorageFormat {
    StorageFormat {
        id: Identifier::new(id).expect("blob format ids are valid identifiers"),
        version: NonZeroU32::new(version).expect("layout versions start at 1"),
        minimum: NonZeroU32::new(minimum).expect("layout versions start at 1"),
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_classify_by_format_and_version() {
        assert_eq!(classify(None).unwrap(), OpenOutcome::Current, "an unstamped root is layout 1");
        assert_eq!(classify(Some(&stamp())).unwrap(), OpenOutcome::Current);
        let newer = classify(Some("kastalia.blobs 2")).unwrap_err();
        assert!(matches!(newer, Error::Incompatible(refusal) if refusal.reason == IncompatibleReason::Newer));
        let foreign = classify(Some("something.else 1")).unwrap_err();
        assert!(matches!(foreign, Error::Incompatible(refusal) if refusal.reason == IncompatibleReason::Unrecognized));
    }

    #[test]
    fn the_fingerprint_covers_the_addressing_scheme() {
        assert_eq!(fingerprint(), fingerprint());
        format().validate().unwrap();
    }
}
