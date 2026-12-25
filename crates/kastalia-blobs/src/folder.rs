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
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::{panic, thread};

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

/// The folder under the root that damaged blobs are set aside in, laid out like the root itself. They are
/// missing to every reader, and go for good when the trash does.
pub const DAMAGED: &str = ".damaged";

/// The folder under the root with an empty file, named by its hash, for each blob the disk has not
/// confirmed yet. One that is still there when a graph opens names a blob a power cut may have damaged.
pub const UNCONFIRMED: &str = ".unconfirmed";

/// How the name of a file still being written under the root starts. It is no hash, so it is no blob.
pub const UPLOAD: &str = ".upload-";

/// How long a file a crash left half-written stays, so one another process is writing is never taken.
const UPLOAD_KEPT: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// The bytes read, hashed and written at once.
const PIECE: usize = 1024 * 1024;

/// How many pieces are on their way from the reader to the disk at once.
const PIECES: usize = 4;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Blobs under `root`, as `root/ab/abcdef…`. A blob is written to a temporary file and renamed into
/// place, so a crash never leaves a partial blob under a hash. A power cut can, for a blob that came with
/// [`BlobStore::put_unconfirmed`], until the disk confirms it.
#[derive(Clone, Debug)]
pub struct Folder {
    root: PathBuf,
    outcome: OpenOutcome,

    /// Held while a blob moves into place or out of it, so one just stored is never set aside for the
    /// damaged one it replaces.
    moving: Arc<Mutex<()>>,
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
        self.folder.persist(self.temporary, &hash, true)?;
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
            moving: Arc::default(),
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
        Ok(Self { root, outcome, moving: Arc::default() })
    }

    /// Opens a root beside the process that writes it, such as a read-only reader of a graph:
    /// refuses a layout this build cannot read, and never writes the stamp.
    pub fn open_read_only(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        let (_, outcome) = read_stamp(&root)?;
        Ok(Self { root, outcome, moving: Arc::default() })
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
        self.persist(file, hash, true)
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
        if self.root.join(relative(hash)?).exists() && !self.mark(hash)?.exists() {
            return Ok(());
        }
        let mut temporary = self.upload()?;
        temporary.write_all(bytes)?;
        self.persist(temporary, hash, true)
    }

    /// Stores what `reader` yields, and waits for the disk to hold it when `confirmed`.
    fn take_in(&self, reader: &mut dyn Read, expected: Option<&str>, confirmed: bool) -> Result<(String, u64)> {
        let mut temporary = self.upload()?;
        let (hash, size) = copy_hashed(reader, temporary.as_file_mut())?;
        if let Some(expected) = expected
            && hash != expected
        {
            return Err(Error::Corrupt(expected.to_owned()));
        }
        self.persist(temporary, &hash, confirmed)?;
        Ok((hash, size))
    }

    /// The file that says the disk has not confirmed the blob `hash`.
    fn mark(&self, hash: &str) -> Result<PathBuf> {
        check(hash)?;
        Ok(self.root.join(UNCONFIRMED).join(hash))
    }

    fn moving(&self) -> MutexGuard<'_, ()> {
        self.moving.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Like [`BlobStore::settle`], for a caller that holds [`Folder::moving`].
    fn settle_held(&self, hash: &str) -> Result<bool> {
        let mark = self.mark(hash)?;
        let whole = match self.verify(hash) {
            Ok((path, _)) => {
                sync(&path)?;
                true
            }
            Err(Error::Missing(_)) => false,
            Err(Error::Corrupt(_)) => {
                let aside = self.root.join(DAMAGED).join(relative(hash)?);
                move_aside(&self.local_path(hash)?, &aside)?;
                false
            }
            Err(error) => return Err(error),
        };
        remove_if_there(&mark)?;
        Ok(whole)
    }

    /// Moves a whole file into place as the blob `hash`: once the disk holds it when `confirmed`, else at
    /// once, marked as one a power cut may damage.
    fn persist(&self, temporary: NamedTempFile, hash: &str, confirmed: bool) -> Result<()> {
        let path = self.root.join(relative(hash)?);
        let mark = self.mark(hash)?;
        if path.exists() && !mark.exists() {
            return Ok(());
        }
        fs::create_dir_all(path.parent().unwrap_or(&self.root))?;
        if confirmed {
            temporary.as_file().sync_all()?;
        }
        let _moving = self.moving();
        // One That Is There but Unconfirmed May Be Damaged, So It Stays Only Once It Reads Right.
        if path.exists() && (!mark.exists() || self.settle_held(hash)?) {
            return Ok(());
        }
        if !confirmed {
            // The Mark Comes First: File Systems Keep the Order in Which Names Were Made, So No Power Cut
            // Leaves the Blob Without It.
            fs::create_dir_all(self.root.join(UNCONFIRMED))?;
            fs::File::create(&mark)?;
        }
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
        self.take_in(reader, expected, true)
    }

    fn put_unconfirmed(&self, reader: &mut dyn Read) -> Result<(String, u64)> {
        self.take_in(reader, None, false)
    }

    fn confirm(&self, hash: &str) -> Result<()> {
        let mark = self.mark(hash)?;
        if !mark.exists() {
            return Ok(());
        }
        match self.local_path(hash) {
            Ok(path) => sync(&path)?,
            Err(Error::Missing(_)) => {}
            Err(error) => return Err(error),
        }
        Ok(remove_if_there(&mark)?)
    }

    fn unconfirmed(&self) -> Result<Vec<String>> {
        let marks = match fs::read_dir(self.root.join(UNCONFIRMED)) {
            Ok(marks) => marks,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut hashes = Vec::new();
        for mark in marks {
            let name = mark?.file_name().to_string_lossy().into_owned();
            if check(&name).is_ok() {
                hashes.push(name);
            }
        }
        Ok(hashes)
    }

    fn settle(&self, hash: &str) -> Result<bool> {
        let _moving = self.moving();
        self.settle_held(hash)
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
        remove_if_there(&self.mark(&key)?)?;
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
        Ok(move_aside(&self.root.join(relative(hash)?), &self.trashed(hash)?)?)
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
        let now = std::time::SystemTime::now();
        let mut purged = 0;
        for folder in [TRASH, DAMAGED] {
            let shards = match fs::read_dir(self.root.join(folder)) {
                Ok(shards) => shards,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            };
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

/// Copies what `reader` yields to `file` and returns its hash and size. A second thread writes, so a large
/// file takes as long as its slowest step rather than all of them in turn.
fn copy_hashed(reader: &mut dyn Read, file: &mut fs::File) -> std::io::Result<(String, u64)> {
    let mut hash = Sha256::new();
    let mut piece = Vec::new();
    let mut size = next_piece(reader, &mut piece, &mut hash)?;
    if piece.len() < PIECE {
        file.write_all(&piece)?;
        return Ok((crate::hex(&hash.finalize()), size));
    }
    let (full, to_write) = mpsc::sync_channel::<Vec<u8>>(PIECES);
    let (empty, to_fill) = mpsc::channel::<Vec<u8>>();
    let copied = thread::scope(|scope| {
        let writer = scope.spawn(move || -> std::io::Result<()> {
            for piece in to_write {
                file.write_all(&piece)?;
                // The Reader Is Done When Nobody Takes the Buffer Back.
                empty.send(piece).ok();
            }
            Ok(())
        });
        let mut buffers = 1;
        let copied = loop {
            let last = piece.len() < PIECE;
            // The Writer Stops Early Only When It Failed, Which Joining It Tells.
            if full.send(piece).is_err() || last {
                break Ok(());
            }
            piece = match to_fill.try_recv() {
                Ok(piece) => piece,
                Err(_) if buffers < PIECES => {
                    buffers += 1;
                    Vec::new()
                }
                Err(_) => match to_fill.recv() {
                    Ok(piece) => piece,
                    Err(_) => break Ok(()),
                },
            };
            match next_piece(reader, &mut piece, &mut hash) {
                Ok(read) => size += read,
                Err(error) => break Err(error),
            }
        };
        drop(full);
        copied.and(writer.join().unwrap_or_else(|panicked| panic::resume_unwind(panicked)))
    });
    copied.map(|()| (crate::hex(&hash.finalize()), size))
}

/// Fills `piece` anew from `reader`, adds it to `hash` and returns its size: less than [`PIECE`] at the end.
fn next_piece(reader: &mut dyn Read, piece: &mut Vec<u8>, hash: &mut Sha256) -> std::io::Result<u64> {
    piece.resize(PIECE, 0);
    let mut filled = 0;
    while filled < PIECE {
        match reader.read(&mut piece[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    piece.truncate(filled);
    hash.update(&piece);
    Ok(filled as u64)
}

/// Waits until the disk holds the file at `path`.
fn sync(path: &Path) -> std::io::Result<()> {
    // Windows Flushes Only a File Open for Writing.
    fs::OpenOptions::new().write(true).open(path)?.sync_all()
}

/// Moves the file at `path`, if there is one, to `aside`, stamped with the time it went.
fn move_aside(path: &Path, aside: &Path) -> std::io::Result<()> {
    if let Some(folder) = aside.parent() {
        fs::create_dir_all(folder)?;
    }
    match fs::rename(path, aside) {
        // Renaming Keeps the Old Time; What Is Aside Is Kept for a While From Its Removal.
        Ok(()) => fs::OpenOptions::new().write(true).open(aside)?.set_modified(std::time::SystemTime::now()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn remove_if_there(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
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

#[test]
fn copying_keeps_every_byte_and_reports_the_side_that_failed() {
    struct Failing(usize);
    impl Read for Failing {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let read = buffer.len().min(self.0);
            self.0 -= read;
            match read {
                0 => Err(std::io::Error::other("stopped")),
                _ => Ok(read),
            }
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("copy");
    for size in [0, 1, PIECE - 1, PIECE, PIECE + 1, 9 * PIECE, 9 * PIECE + 7] {
        let bytes: Vec<u8> = (0..size).map(|at| (at % 251) as u8).collect();
        let copied = copy_hashed(&mut bytes.as_slice(), &mut fs::File::create(&path).unwrap()).unwrap();
        assert_eq!(copied, (hash(&bytes), size as u64));
        assert!(fs::read(&path).unwrap() == bytes, "{size}");
    }
    for size in [0, 9 * PIECE + 7] {
        let failed = copy_hashed(&mut Failing(size), &mut fs::File::create(&path).unwrap()).unwrap_err();
        assert_eq!(failed.to_string(), "stopped");
    }
    let bytes = vec![0; 20 * PIECE];
    let mut read_only = fs::File::open(&path).unwrap();
    assert!(copy_hashed(&mut bytes.as_slice(), &mut read_only).is_err(), "a disk that refuses ends the copy");
}

#[test]
fn a_blob_is_marked_until_the_disk_confirms_it() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = Folder::new(tmp.path());
    let (key, size) = folder.put_unconfirmed(&mut b"abc".as_slice()).unwrap();
    assert_eq!((key.as_str(), size), (hash(b"abc").as_str(), 3));
    assert_eq!(folder.get(&key).unwrap(), b"abc", "it reads right away");
    assert_eq!(folder.unconfirmed().unwrap(), [key.as_str()]);
    assert_eq!(folder.list().unwrap(), [key.as_str()], "its mark is no blob");
    folder.confirm(&key).unwrap();
    assert!(folder.unconfirmed().unwrap().is_empty());

    folder.put_unconfirmed(&mut b"abc".as_slice()).unwrap();
    assert!(folder.unconfirmed().unwrap().is_empty(), "one the disk holds stays confirmed");
    folder.put(b"kept").unwrap();
    assert!(folder.unconfirmed().unwrap().is_empty(), "the other ways in wait for the disk");
}

#[test]
fn a_blob_a_power_cut_damaged_is_set_aside_and_comes_back_when_stored_again() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = Folder::new(tmp.path());
    let damage = |bytes: &[u8]| {
        let (key, _) = folder.put_unconfirmed(&mut b"abc".as_slice()).unwrap();
        fs::write(folder.local_path(&key).unwrap(), bytes).unwrap();
        key
    };
    let key = damage(b"");
    assert!(!folder.settle(&key).unwrap());
    assert!(matches!(folder.local_path(&key), Err(Error::Missing(_))));
    assert!(folder.unconfirmed().unwrap().is_empty());
    assert!(folder.list().unwrap().is_empty());
    assert!(tmp.path().join(DAMAGED).join(relative(&key).unwrap()).is_file(), "what is left of it is kept for a while");
    assert_eq!(folder.purge(std::time::Duration::ZERO).unwrap(), 1);

    // Stored Again Before Anything Checked It: the Damaged One Makes Way, However the Bytes Come.
    let key = damage(b"abx");
    folder.put_unconfirmed(&mut b"abc".as_slice()).unwrap();
    assert_eq!(folder.get(&key).unwrap(), b"abc");
    assert!(folder.settle(&key).unwrap(), "a whole one stays");
    assert!(folder.unconfirmed().unwrap().is_empty());
    folder.remove(&key).unwrap();
    folder.purge(std::time::Duration::ZERO).unwrap();
    let key = damage(b"ab");
    folder.put(b"abc").unwrap();
    assert_eq!(folder.get(&key).unwrap(), b"abc");
    assert!(folder.unconfirmed().unwrap().is_empty());

    assert!(!folder.settle(&hash(b"never stored")).unwrap());
}
