/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Only the manifest and its named component ever reach the installation directory.

/* === Imports === */

use std::collections::BTreeSet;
use std::fmt::Write;
use std::fs::{self, File};
use std::io::{Cursor, Read};
use std::path::Path;

use sha2::{Digest, Sha256};
use zip::ZipArchive;

use crate::Manifest;
use crate::runtime::{Error, Result};

/* === Constants === */

pub(crate) const MIB: usize = 1024 * 1024;
pub(crate) const COMPONENT: usize = 16 * MIB;
const MANIFEST: usize = 256 * 1024;
const ARCHIVE: usize = 32 * MIB;
const EXPANDED: usize = 64 * MIB;
const ENTRIES: usize = 256;
const RATIO: u64 = 200;

/* === Structs === */

pub(crate) struct Package {
    pub manifest: Manifest,
    pub component: Vec<u8>,
    source: String,
}

/* === Implementations === */

impl Package {
    pub fn read(path: &Path) -> Result<Self> {
        let metadata = fs::symlink_metadata(path)?;
        if linked(&metadata) {
            return Err(Error::Invalid("linked package"));
        }
        if metadata.is_dir() {
            let source = text(file(&path.join("plugin.toml"), MANIFEST)?)?;
            let manifest = Manifest::parse(&source)?;
            let component = file(&path.join(&manifest.module), COMPONENT)?;
            Ok(Self { manifest, source, component })
        } else if path.extension().is_some_and(|ext| ext == "kastalia-plugin") {
            Self::archive(file(path, ARCHIVE)?)
        } else {
            Err(Error::Invalid("expected a folder or .kastalia-plugin"))
        }
    }

    pub fn digest(&self) -> String {
        let mut hash = Sha256::new();
        hash.update((self.source.len() as u64).to_le_bytes());
        hash.update(self.source.as_bytes());
        hash.update(&self.component);

        let mut digest = String::with_capacity(64);
        for byte in hash.finalize() {
            write!(digest, "{byte:02x}").expect("write to string");
        }
        digest
    }

    pub fn stage(&self, root: &Path) -> Result<()> {
        fs::create_dir_all(root)?;
        let destination = root.join(self.digest());
        if destination.exists() {
            if Self::read(&destination)?.digest() != self.digest() {
                return Err(Error::Invalid("cached plugin changed"));
            }
            return Ok(());
        }
        let stage = tempfile::tempdir_in(root)?;
        fs::write(stage.path().join("plugin.toml"), &self.source)?;
        fs::write(stage.path().join(&self.manifest.module), &self.component)?;
        fs::rename(stage.path(), destination)?;
        Ok(())
    }

    fn archive(bytes: Vec<u8>) -> Result<Self> {
        let mut zip = ZipArchive::new(Cursor::new(bytes))?;
        if zip.len() > ENTRIES || zip.has_duplicate_names() || zip.has_overlapping_entries()? {
            return Err(Error::Invalid("too many, duplicate or overlapping zip entries"));
        }
        let mut names = BTreeSet::new();
        let mut remaining = EXPANDED;
        // V1 packages are flat. Never use archive paths as filesystem paths.
        for index in 0..zip.len() {
            let mut entry = zip.by_index(index)?;
            let name = entry.name()?;
            let kind = entry.unix_mode().unwrap_or_default() & 0o170000;
            if entry.is_symlink()
                || !matches!(kind, 0 | 0o100000)
                || name.is_empty()
                || name.ends_with('.')
                || name.starts_with('.')
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                || name.as_bytes() != entry.name_raw()
                || crate::reserved(&name.split('.').next().unwrap_or_default().to_ascii_lowercase())
                || !names.insert(name.to_ascii_lowercase())
            {
                return Err(Error::Invalid("unsafe or colliding zip entry"));
            }
            if entry.size() > remaining as u64 || entry.size() > entry.compressed_size().saturating_mul(RATIO) {
                return Err(Error::Invalid("zip expansion limit"));
            }
            let size = entry.size();
            if std::io::copy(&mut entry.by_ref().take(size + 1), &mut std::io::sink())? != size {
                return Err(Error::Invalid("zip size mismatch"));
            }
            remaining -= size as usize;
        }
        let source = text(bounded(zip.by_name("plugin.toml")?, MANIFEST)?)?;
        let manifest = Manifest::parse(&source)?;
        let component = bounded(zip.by_name(&manifest.module)?, COMPONENT)?;
        Ok(Self { manifest, source, component })
    }
}

/* === Private Functions === */

fn text(bytes: Vec<u8>) -> Result<String> {
    String::from_utf8(bytes).map_err(|_| Error::Invalid("manifest must be UTF-8"))
}

fn linked(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    metadata.is_symlink()
}

fn file(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || linked(&meta) || meta.len() > limit as u64 {
        return Err(Error::Invalid("expected a bounded regular file"));
    }
    bounded(File::open(path)?, limit)
}

fn bounded(reader: impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(Error::Invalid("package file exceeds limit"));
    }
    Ok(bytes)
}
