/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A blob store in memory, for tests and in-memory workspaces.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

// Third Party Imports

// Local Imports
use crate::layout::{self, LayoutFingerprint, OpenOutcome, StorageFormat, StorageLayout};
use crate::{BlobStore, Error, Folder, Result, check, hash};
use harmos_storage::StorageFuture;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Blobs held in memory. `local_path` writes a blob out to a folder in the system's temporary
/// directory, since viewers need a file.
#[derive(Debug, Default)]
pub struct Memory {
    blobs: Mutex<HashMap<String, Vec<u8>>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl StorageLayout for Memory {
    fn format(&self) -> StorageFormat {
        layout::memory_format()
    }

    fn open_outcome(&self) -> OpenOutcome {
        OpenOutcome::Current
    }

    fn layout_fingerprint(&self) -> StorageFuture<'_, LayoutFingerprint> {
        Box::pin(async { Ok(LayoutFingerprint::of(layout::MEMORY_FORMAT.as_bytes())) })
    }
}

impl BlobStore for Memory {
    fn put(&self, bytes: &[u8]) -> Result<String> {
        let hash = hash(bytes);
        self.blobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).entry(hash.clone()).or_insert_with(|| bytes.to_vec());
        Ok(hash)
    }

    fn get(&self, hash: &str) -> Result<Vec<u8>> {
        self.get_limited(hash, u64::MAX)
    }

    fn get_limited(&self, hash: &str, limit: u64) -> Result<Vec<u8>> {
        check(hash)?;
        let blobs = self.blobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let bytes = blobs.get(hash).ok_or_else(|| Error::Missing(hash.to_owned()))?;
        if bytes.len() as u64 > limit {
            return Err(Error::Limit(limit));
        }
        Ok(bytes.clone())
    }

    fn has(&self, hash: &str) -> Result<bool> {
        check(hash)?;
        Ok(self.blobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains_key(hash))
    }

    fn list(&self) -> Result<Vec<String>> {
        Ok(self.blobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).keys().cloned().collect())
    }

    fn remove(&self, hash: &str) -> Result<()> {
        check(hash)?;
        self.blobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(hash);
        Ok(())
    }

    fn local_path(&self, hash: &str) -> Result<PathBuf> {
        let bytes = self.get(hash)?;
        let folder = Folder::new(std::env::temp_dir().join("kastalia-blobs"));
        folder.put_hashed(hash, &bytes)?;
        folder.local_path(hash)
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
