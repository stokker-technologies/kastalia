/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Content-addressed blob stores for the files attached to a Kastalia graph.

/* === Modules === */

pub mod error;
pub mod folder;
pub mod layout;
pub mod memory;
#[cfg(feature = "s3")]
pub mod s3;

/* === Re-Exports === */

pub use error::{Error, Result};
pub use folder::{BlobWriter, Folder};
pub use layout::{OpenOutcome, StorageLayout};
pub use memory::Memory;
#[cfg(feature = "s3")]
pub use s3::S3;

/* === Imports === */

// Standard Library Imports
use std::io::{Read, Write};
use std::path::PathBuf;

// Third Party Imports
use sha2::{Digest, Sha256};

// Local Imports

/* === Constants === */

const HEX: &[u8; 16] = b"0123456789abcdef";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/// Bytes stored under their SHA-256, so equal files share one blob and a blob never changes.
///
/// The calls block for as long as the disk or the bucket takes. A file can be of any size, so its bytes
/// are stored and read off the UI thread, with [`BlobStore::put_from`] and [`BlobStore::copy_to`], which
/// never hold a whole file in memory. The UI thread asks only where a blob is.
///
/// Every store is a Harmos [`StorageLayout`]: it declares the format of its root and how opening it
/// went, so callers report an upgrade and refuse a root a newer build wrote.
pub trait BlobStore: StorageLayout {
    /// Stores `bytes` and returns their hash. Storing bytes the store already has does nothing.
    fn put(&self, bytes: &[u8]) -> Result<String>;

    /// Stores what `reader` yields, a piece at a time, and returns its hash and size. With `expected`,
    /// bytes that hash to anything else are not stored.
    fn put_from(&self, reader: &mut dyn Read, expected: Option<&str>) -> Result<(String, u64)> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes)?;
        if let Some(expected) = expected
            && hash(&bytes) != expected
        {
            return Err(Error::Corrupt(expected.to_owned()));
        }
        Ok((self.put(&bytes)?, bytes.len() as u64))
    }

    /// Like [`BlobStore::put_from`], without waiting for the disk to confirm the bytes, which takes longer
    /// than copying them. Until [`BlobStore::confirm`] did, a power cut can damage the blob, so the store
    /// lists it as [`BlobStore::unconfirmed`]. A store that always waits has nothing to list.
    fn put_unconfirmed(&self, reader: &mut dyn Read) -> Result<(String, u64)> {
        self.put_from(reader, None)
    }

    /// Waits until the disk holds the blob stored under `hash`.
    fn confirm(&self, hash: &str) -> Result<()> {
        check(hash)
    }

    /// The hashes stored with [`BlobStore::put_unconfirmed`] and not confirmed since. Those an earlier run
    /// left are for [`BlobStore::settle`] to check.
    fn unconfirmed(&self) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    /// Reads the blob stored under `hash` through and returns whether it is there and whole, which the disk
    /// then confirms. A damaged one is taken out, so it is missing until its bytes are stored again.
    fn settle(&self, hash: &str) -> Result<bool> {
        self.has(hash)
    }

    /// Writes the bytes stored under `hash` to `writer`, a piece at a time, and returns how many there
    /// are. A damaged blob fails once all of it is written, so the caller drops what it wrote.
    fn copy_to(&self, hash: &str, writer: &mut dyn Write) -> Result<u64> {
        let bytes = self.get(hash)?;
        writer.write_all(&bytes)?;
        Ok(bytes.len() as u64)
    }

    /// Replace a damaged copy with verified bytes under their own content hash.
    fn repair(&self, bytes: &[u8]) -> Result<String> {
        self.put(bytes)
    }

    /// The bytes stored under `hash`.
    fn get(&self, hash: &str) -> Result<Vec<u8>>;

    /// Check stored length before allocating and cap the read even if the blob changes.
    fn get_limited(&self, hash: &str, limit: u64) -> Result<Vec<u8>>;

    /// Whether the store holds `hash`.
    fn has(&self, hash: &str) -> Result<bool>;

    /// A local file holding the blob, for image views and the system's opener. A remote store
    /// downloads the blob into its local cache first.
    fn local_path(&self, hash: &str) -> Result<PathBuf>;

    /// Every hash the store holds, for collecting blobs nothing references. A store that cannot
    /// list its blobs returns none, so nothing is collected from it.
    fn list(&self) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    /// Removes the blob stored under `hash`; a missing blob is not an error. A store that can keep
    /// removed blobs for a while, as a folder does in its trash, does so until [`BlobStore::purge`].
    fn remove(&self, hash: &str) -> Result<()> {
        check(hash)
    }

    /// Brings a removed blob back from the trash, returning whether it was there.
    fn restore(&self, hash: &str) -> Result<bool> {
        check(hash)?;
        Ok(false)
    }

    /// Deletes for good the removed blobs that have waited at least `kept`, returning how many went.
    fn purge(&self, kept: std::time::Duration) -> Result<usize> {
        let _ = kept;
        Ok(0)
    }
}

/* === Implementations === */

/* === Public Functions === */

/// The lowercase hexadecimal SHA-256 of `bytes`: a blob's address.
pub fn hash(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Refuses anything but a lowercase hexadecimal SHA-256, so a hash can name a path safely.
pub fn check(hash: &str) -> Result<()> {
    match hash.len() == 64 && hash.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) {
        true => Ok(()),
        false => Err(Error::InvalidHash(hash.to_owned())),
    }
}

/// The blob's path below a store's root: `ab/abcdef…`, so no folder grows past 256 entries of folders.
pub fn relative(hash: &str) -> Result<PathBuf> {
    check(hash)?;
    Ok(PathBuf::from(&hash[..2]).join(hash))
}

/* === Private Functions === */

/// `digest` in lowercase hexadecimal.
fn hex(digest: &[u8]) -> String {
    let mut out = String::with_capacity(2 * digest.len());
    for byte in digest {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0xf)]));
    }
    out
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_are_sha256_in_lowercase_hex() {
        assert_eq!(hash(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert!(check(&hash(b"")).is_ok());
        assert!(check("../etc/passwd").is_err(), "a hash never names another path");
        assert!(check(&"A".repeat(64)).is_err());
    }
}
