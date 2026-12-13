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
