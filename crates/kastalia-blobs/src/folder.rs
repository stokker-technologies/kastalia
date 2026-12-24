/* ***
 *
 * kastalia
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
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

// Third Party Imports
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

// Local Imports
use crate::layout::{self, LayoutFingerprint, OpenOutcome, STAMP, StorageFormat, StorageLayout};
use crate::{BlobStore, Error, Result, check, hash, relative};
use harmos_storage::StorageFuture;

/* === Constants === */

/// The folder under the root that removed blobs move to, laid out like the root itself. Older builds
/// never look inside it: its entries are not shaped like hashes.
pub const TRASH: &str = ".trash";

/// How the name of a file still being written under the root starts. It is no hash, so it is no blob.
pub const UPLOAD: &str = ".upload-";

/// How long a file a crash left half-written stays, so one another process is writing is never taken.
const UPLOAD_KEPT: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// The bytes read, hashed and written at once.
const PIECE: usize = 1024 * 1024;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Blobs under `root`, as `root/ab/abcdef…`. A blob is written to a temporary file and renamed into
/// place, so a crash never leaves a partial blob under a hash.
#[derive(Clone, Debug)]
pub struct Folder {
    root: PathBuf,
    outcome: OpenOutcome,
}

/// A blob being written to a [`Folder`], hashed on the way. It joins the store with
/// [`BlobWriter::finish`]; dropped before, it leaves nothing.
#[derive(Debug)]
pub struct BlobWriter {
    folder: Folder,
    temporary: NamedTempFile,
    hash: Sha256,
    size: u64,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Write for BlobWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let written = self.temporary.write(bytes)?;
        self.hash.update(&bytes[..written]);
        self.size += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.temporary.flush()
    }
}

impl BlobWriter {
    /// Stores what was written and returns its hash and size. With `expected`, bytes that hash to
    /// anything else are dropped.
    pub fn finish(self, expected: Option<&str>) -> Result<(String, u64)> {
        let hash = crate::hex(&self.hash.finalize());
        if let Some(expected) = expected
            && hash != expected
        {
            return Err(Error::Corrupt(expected.to_owned()));
        }
        self.folder.persist(self.temporary, &hash)?;
        Ok((hash, self.size))
    }
}

impl Folder {
    /// A store rooted at `root` without reading its stamp, for a disposable folder such as a cache;
    /// the folder is created with the first blob. A graph's files open with [`Folder::open`].
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            outcome: OpenOutcome::Current,
        }
    }

    /// Opens the root a graph keeps its files in: reads its stamp, refuses a layout this build cannot
    /// read without touching it, and stamps a new or unstamped root with this build's layout.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        let (found, outcome) = read_stamp(&root)?;
        let stamp = root.join(STAMP);
        if found.as_deref() != Some(layout::stamp().as_str()) {
            fs::create_dir_all(&root)?;
            let mut temporary = tempfile::NamedTempFile::new_in(&root)?;
            temporary.write_all(layout::stamp().as_bytes())?;
            temporary.as_file().sync_all()?;
            temporary.persist(&stamp).map_err(|error| error.error)?;
        }
        Ok(Self { root, outcome })
    }

    /// Opens a root beside the process that writes it, such as a read-only reader of a graph:
    /// refuses a layout this build cannot read, and never writes the stamp.
    pub fn open_read_only(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        let (_, outcome) = read_stamp(&root)?;
        Ok(Self { root, outcome })
    }

    /// The folder the blobs live in.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Deletes the files a crash left half-written.
    fn drop_unfinished(&self) -> Result<()> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let now = std::time::SystemTime::now();
        for entry in entries {
            let entry = entry?;
            if !entry.file_name().to_string_lossy().starts_with(UPLOAD) {
                continue;
            }
            // One That Goes Meanwhile Was Finished or Dropped by Whoever Wrote It.
            let old = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .is_ok_and(|at| now.duration_since(at).is_ok_and(|age| age >= UPLOAD_KEPT));
            if old {
                fs::remove_file(entry.path()).ok();
            }
        }
        Ok(())
    }

    /// Where a removed blob waits in the trash.
    fn trashed(&self, hash: &str) -> Result<PathBuf> {
        Ok(self.root.join(TRASH).join(relative(hash)?))
    }

    /// Starts a blob whose bytes come a piece at a time and whose hash is not known yet.
    pub fn writer(&self) -> Result<BlobWriter> {
        Ok(BlobWriter {
            folder: self.clone(),
            temporary: self.upload()?,
            hash: Sha256::new(),
            size: 0,
        })
    }

    /// An empty file under the root for bytes on their way in; see [`Folder::adopt`].
    pub fn upload(&self) -> Result<NamedTempFile> {
        fs::create_dir_all(&self.root)?;
        Ok(tempfile::Builder::new().prefix(UPLOAD).tempfile_in(&self.root)?)
    }

    /// Takes in a file made by [`Folder::upload`] as the blob `hash`, once its bytes check out.
    pub fn adopt(&self, mut file: NamedTempFile, hash: &str) -> Result<()> {
        std::io::Seek::rewind(&mut file)?;
        if digest_of(&mut file)?.0 != hash {
            return Err(Error::Corrupt(hash.to_owned()));
        }
        self.persist(file, hash)
    }

    /// Reads the blob `hash` through and fails when it is missing or damaged, without keeping it in
    /// memory. Returns its file and size.
    pub fn verify(&self, hash: &str) -> Result<(PathBuf, u64)> {
        let path = self.local_path(hash)?;
        let (found, size) = digest_of(&mut fs::File::open(&path)?)?;
        match found == hash {
            true => Ok((path, size)),
            false => Err(Error::Corrupt(hash.to_owned())),
        }
    }

    /// Stores `bytes` already known to hash to `hash`.
    pub(crate) fn put_hashed(&self, hash: &str, bytes: &[u8]) -> Result<()> {
        if self.root.join(relative(hash)?).exists() {
            return Ok(());
        }
        let mut temporary = self.upload()?;
        temporary.write_all(bytes)?;
        self.persist(temporary, hash)
    }

    /// Moves a whole file into place as the blob `hash`, once the disk holds it.
    fn persist(&self, temporary: NamedTempFile, hash: &str) -> Result<()> {
        let path = self.root.join(relative(hash)?);
        if path.exists() {
            return Ok(());
        }
        fs::create_dir_all(path.parent().unwrap_or(&self.root))?;
        temporary.as_file().sync_all()?;
        match temporary.persist_noclobber(&path) {
            Ok(_) => Ok(()),
            // Another Writer Stored the Same Bytes First.
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error.error.into()),
        }
    }
}

impl StorageLayout for Folder {
    fn format(&self) -> StorageFormat {
        layout::format()
    }

    fn open_outcome(&self) -> OpenOutcome {
        self.outcome.clone()
    }

    fn layout_fingerprint(&self) -> StorageFuture<'_, LayoutFingerprint> {
        Box::pin(async { Ok(layout::fingerprint()) })
    }
}

impl BlobStore for Folder {
    fn put(&self, bytes: &[u8]) -> Result<String> {
        let hash = hash(bytes);
        self.put_hashed(&hash, bytes)?;
        Ok(hash)
    }

    fn put_from(&self, reader: &mut dyn Read, expected: Option<&str>) -> Result<(String, u64)> {
        let mut writer = self.writer()?;
        pieces(reader, |piece| writer.write_all(piece))?;
        writer.finish(expected)
    }

    fn copy_to(&self, hash: &str, writer: &mut dyn Write) -> Result<u64> {
        let (mut found, mut size) = (Sha256::new(), 0);
        pieces(&mut fs::File::open(self.local_path(hash)?)?, |piece| {
            found.update(piece);
            size += piece.len() as u64;
            writer.write_all(piece)
        })?;
        match crate::hex(&found.finalize()) == hash {
            true => Ok(size),
            false => Err(Error::Corrupt(hash.to_owned())),
        }
    }

    fn repair(&self, bytes: &[u8]) -> Result<String> {
        let key = hash(bytes);
        let path = self.root.join(relative(&key)?);
        let folder = path.parent().unwrap_or(&self.root);
        fs::create_dir_all(folder)?;
        let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
        temporary.write_all(bytes)?;
        temporary.as_file().sync_all()?;
        temporary.persist(path).map_err(|error| error.error)?;
        Ok(key)
    }

    fn get(&self, hash: &str) -> Result<Vec<u8>> {
        self.get_limited(hash, u64::MAX)
    }

    fn get_limited(&self, hash: &str, limit: u64) -> Result<Vec<u8>> {
        let file = fs::File::open(self.local_path(hash)?)?;
        if file.metadata()?.len() > limit {
            return Err(Error::Limit(limit));
        }
        let mut bytes = Vec::new();
        file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(Error::Limit(limit));
        }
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

    /// Moves the blob into the trash rather than deleting it, stamped with the time it went, so a
    /// build that still needs it, or a restore, can bring it back until [`BlobStore::purge`] lets it go.
    fn remove(&self, hash: &str) -> Result<()> {
        let path = self.root.join(relative(hash)?);
        let trashed = self.trashed(hash)?;
        fs::create_dir_all(trashed.parent().unwrap_or(&self.root))?;
        match fs::rename(&path, &trashed) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        }
        // Renaming Keeps the Old Time; the Trash Counts From the Removal.
        fs::OpenOptions::new().write(true).open(&trashed)?.set_modified(std::time::SystemTime::now())?;
        Ok(())
    }

    fn restore(&self, hash: &str) -> Result<bool> {
        let trashed = self.trashed(hash)?;
        if !trashed.is_file() {
            return Ok(false);
        }
        let path = self.root.join(relative(hash)?);
        fs::create_dir_all(path.parent().unwrap_or(&self.root))?;
        match fs::rename(&trashed, &path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(path.is_file()),
            Err(error) => Err(error.into()),
        }
    }

    fn purge(&self, kept: std::time::Duration) -> Result<usize> {
        self.drop_unfinished()?;
        let trash = self.root.join(TRASH);
        let shards = match fs::read_dir(&trash) {
            Ok(shards) => shards,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error.into()),
        };
        let now = std::time::SystemTime::now();
        let mut purged = 0;
        for shard in shards {
            let shard = shard?.path();
            if !shard.is_dir() {
                continue;
            }
            for blob in fs::read_dir(&shard)? {
                let blob = blob?;
                if check(&blob.file_name().to_string_lossy()).is_err() {
                    continue;
                }
                let removed = blob.metadata()?.modified()?;
                if now.duration_since(removed).is_ok_and(|age| age >= kept) {
                    fs::remove_file(blob.path())?;
                    purged += 1;
                }
            }
        }
        Ok(purged)
    }

    /// The blob's file, or its file in the trash, which a reader may still open; only
    /// [`BlobStore::restore`] moves it back.
    fn local_path(&self, hash: &str) -> Result<PathBuf> {
        check(hash)?;
        let path = self.root.join(relative(hash)?);
        if path.is_file() {
            return Ok(path);
        }
        let trashed = self.trashed(hash)?;
        match trashed.is_file() {
            true => Ok(trashed),
            false => Err(Error::Missing(hash.to_owned())),
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// Hands what `reader` yields to `take`, a piece at a time.
fn pieces(reader: &mut dyn Read, mut take: impl FnMut(&[u8]) -> std::io::Result<()>) -> std::io::Result<()> {
    let mut piece = vec![0; PIECE];
    loop {
        match reader.read(&mut piece) {
            Ok(0) => return Ok(()),
            Ok(read) => take(&piece[..read])?,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

/// The hash and size of what `reader` yields.
fn digest_of(reader: &mut dyn Read) -> Result<(String, u64)> {
    let (mut hash, mut size) = (Sha256::new(), 0);
    pieces(reader, |piece| {
        hash.update(piece);
        size += piece.len() as u64;
        Ok(())
    })?;
    Ok((crate::hex(&hash.finalize()), size))
}

/// The stamp at `root`, if any, and how a root carrying it opens.
fn read_stamp(root: &Path) -> Result<(Option<String>, OpenOutcome)> {
    let found = match fs::read_to_string(root.join(STAMP)) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let outcome = layout::classify(found.as_deref())?;
    Ok((found, outcome))
}

/* === Tests === */

#[test]
fn oversized_blobs_are_rejected_before_hashing() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = Folder::new(tmp.path());
    let key = folder.put(b"abc").unwrap();
    assert_eq!(folder.get_limited(&key, 3).unwrap(), b"abc");
    fs::write(folder.local_path(&key).unwrap(), b"corrupt").unwrap();
    assert!(matches!(folder.get_limited(&key, 3), Err(Error::Limit(3))));
}

#[test]
fn a_file_streams_in_and_out_and_only_whole_and_right_ones_stay() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = Folder::new(tmp.path().join("files"));
    let bytes: Vec<u8> = (0..3 * PIECE + 5).map(|at| (at % 251) as u8).collect();
    let key = hash(&bytes);
    let left = || fs::read_dir(folder.root()).unwrap().filter(|entry| entry.as_ref().unwrap().path().is_file()).count();

    assert!(matches!(folder.put_from(&mut bytes.as_slice(), Some(&hash(b"other"))), Err(Error::Corrupt(_))));
    assert!(folder.list().unwrap().is_empty());
    assert_eq!(folder.put_from(&mut bytes.as_slice(), Some(&key)).unwrap(), (key.clone(), bytes.len() as u64));
    assert_eq!(folder.put_from(&mut bytes.as_slice(), None).unwrap().0, key, "storing it again does nothing");
    assert_eq!(folder.list().unwrap(), [key.as_str()]);
    assert_eq!(left(), 0, "nothing half-written stays");

    let mut out = Vec::new();
    assert_eq!(folder.copy_to(&key, &mut out).unwrap(), bytes.len() as u64);
    assert!(out == bytes);
    assert_eq!(folder.verify(&key).unwrap().1, bytes.len() as u64);

    let mut upload = folder.upload().unwrap();
    upload.write_all(b"abc").unwrap();
    assert!(matches!(folder.adopt(upload, &key), Err(Error::Corrupt(_))));
    let mut upload = folder.upload().unwrap();
    upload.write_all(b"abc").unwrap();
    folder.adopt(upload, &hash(b"abc")).unwrap();
    assert_eq!(folder.get(&hash(b"abc")).unwrap(), b"abc");

    fs::write(folder.local_path(&key).unwrap(), b"damaged").unwrap();
    assert!(matches!(folder.verify(&key), Err(Error::Corrupt(_))));
    assert!(matches!(folder.copy_to(&key, &mut Vec::new()), Err(Error::Corrupt(_))));
}
