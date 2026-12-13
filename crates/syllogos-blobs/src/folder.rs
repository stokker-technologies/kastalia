/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A blob store in a local folder: one file per blob, named by its hash.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

// Third Party Imports

// Local Imports
use crate::{BlobStore, Error, Result, check, hash, relative};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Blobs under `root`, as `root/ab/abcdef…`. A blob is written to a temporary file and renamed into
/// place, so a crash never leaves a partial blob under a hash.
#[derive(Clone, Debug)]
pub struct Folder {
    root: PathBuf,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Folder {
    /// A store rooted at `root`; the folder is created with the first blob.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The folder the blobs live in.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Stores `bytes` already known to hash to `hash`.
    pub(crate) fn put_hashed(&self, hash: &str, bytes: &[u8]) -> Result<()> {
        let path = self.root.join(relative(hash)?);
        if path.exists() {
            return Ok(());
        }
        let folder = path.parent().unwrap_or(&self.root);
        fs::create_dir_all(folder)?;
        let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
        temporary.write_all(bytes)?;
        temporary.as_file().sync_all()?;
        match temporary.persist_noclobber(&path) {
            Ok(_) => Ok(()),
            // Another Writer Stored the Same Bytes First.
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error.error.into()),
        }
    }
}

impl BlobStore for Folder {
    fn put(&self, bytes: &[u8]) -> Result<String> {
        let hash = hash(bytes);
        self.put_hashed(&hash, bytes)?;
        Ok(hash)
    }

    fn get(&self, hash: &str) -> Result<Vec<u8>> {
        let bytes = fs::read(self.local_path(hash)?)?;
        // A Blob Damaged on Disk Is Reported Rather Than Shown as the File.
        if crate::hash(&bytes) != hash {
            return Err(Error::Corrupt(hash.to_owned()));
        }
        Ok(bytes)
    }

    fn has(&self, hash: &str) -> Result<bool> {
        Ok(self.root.join(relative(hash)?).is_file())
    }

    fn list(&self) -> Result<Vec<String>> {
        let mut hashes = Vec::new();
        let shards = match fs::read_dir(&self.root) {
            Ok(shards) => shards,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(hashes),
            Err(error) => return Err(error.into()),
        };
        for shard in shards {
            let shard = shard?.path();
            if !shard.is_dir() {
                continue;
            }
            for blob in fs::read_dir(&shard)? {
                let name = blob?.file_name().to_string_lossy().into_owned();
                // Only Names Shaped Like a Hash Are Blobs; Temporary Files Are Left Alone.
                if check(&name).is_ok() && name.starts_with(&*shard.file_name().unwrap_or_default().to_string_lossy()) {
                    hashes.push(name);
                }
            }
        }
        Ok(hashes)
    }

    fn remove(&self, hash: &str) -> Result<()> {
        match fs::remove_file(self.root.join(relative(hash)?)) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }

    fn local_path(&self, hash: &str) -> Result<PathBuf> {
        check(hash)?;
        let path = self.root.join(relative(hash)?);
        match path.is_file() {
            true => Ok(path),
            false => Err(Error::Missing(hash.to_owned())),
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
