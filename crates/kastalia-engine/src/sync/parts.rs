/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The host's side of moving files in parts: files on their way in, and reading a stored file a part at
// a time. A part is a message of its own, so a file of any size takes little memory on either side.

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::io::{ErrorKind, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// Third Party Imports
use kastalia_protocol::sync::v1 as pb;
use kastalia_transport::MAX_MESSAGE;
use tempfile::NamedTempFile;
use tonic::Status;

// Local Imports
use kastalia_blobs::folder::UPLOAD;

/* === Constants === */

/// The bytes one part carries. Large enough that a fast link is not spent waiting for answers, small
/// enough for the proxies people put in front of a server.
pub const PART: usize = 8 * 1024 * 1024;

/// The largest file one message carries whole, leaving room for the message's other fields.
pub(super) const MAX_WHOLE: u64 = MAX_MESSAGE as u64 - 1024;

/// How long a file nobody sends more of is kept.
const IDLE: Duration = Duration::from_secs(60 * 60);

/// The most unfinished files kept at once, each of which is an open file. The one idle the longest goes
/// for another.
const MOST: usize = 64;

/* === Type Aliases === */

/// Unfinished files by name and size, so a wrong size never disturbs someone else's upload.
type Partials = HashMap<(String, u64), Arc<Mutex<Partial>>>;

/* === Structs === */

/// The files on their way into one graph's folder. They last as long as the process: after a restart
/// a sender starts over, so no file is ever completed from bytes a crash may have damaged.
pub struct Incoming {
    folder: PathBuf,
    files: Mutex<Partials>,
    bytes: Arc<AtomicU64>,
}

struct Partial {
    file: Option<NamedTempFile>,
    received: u64,
    touched: Instant,

    /// The bytes of every unfinished file, which this one's leave with it.
    bytes: Arc<AtomicU64>,
}

/* === Enums === */

/// What became of a part.
pub enum Arrived {
    /// The file is not whole yet; this many bytes are here.
    Part(u64),

    /// Every byte is here, for the host to check and store.
    Whole(NamedTempFile),
}

/* === Implementations === */

impl Incoming {
    /// Files on their way into `folder`, where whatever an earlier process left unfinished is deleted.
    pub fn open(folder: &Path) -> std::io::Result<Self> {
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            if entry.file_name().to_string_lossy().starts_with(UPLOAD) {
                std::fs::remove_file(entry.path())?;
            }
        }
        Ok(Self::new(folder))
    }

    /// Files on their way into `folder`, which others may be writing to as well.
    pub fn new(folder: &Path) -> Self {
        Self {
            folder: folder.to_owned(),
            files: Mutex::default(),
            bytes: Arc::default(),
        }
    }

    /// An empty file in the folder, for bytes that come some other way.
    pub fn file(&self) -> std::io::Result<NamedTempFile> {
        tempfile::Builder::new().prefix(UPLOAD).tempfile_in(&self.folder)
    }

    /// The bytes unfinished files take up.
    pub fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }

    /// How much of the file `name` of `size` bytes is here.
    pub fn received(&self, name: &str, size: u64) -> u64 {
        let found = self.files.lock().expect("incoming lock").get(&(name.to_owned(), size)).cloned();
        found.map_or(0, |partial| partial.lock().expect("partial lock").received)
    }

    /// Adds `data`, which starts at `offset`, to the file `name` of `size` bytes. Data that starts
    /// anywhere but where the file ends, or runs past its size, changes nothing.
    pub fn write(&self, name: &str, size: u64, offset: u64, data: &[u8]) -> std::io::Result<Arrived> {
        let key = (name.to_owned(), size);
        let partial = {
            let mut files = self.files.lock().expect("incoming lock");
            // One That Is Locked Is Being Written Right Now.
            let idle = |partial: &Mutex<Partial>| partial.try_lock().map_or(Duration::ZERO, |partial| partial.touched.elapsed());
            files.retain(|_, partial| idle(partial) < IDLE);
            if files.len() >= MOST
                && !files.contains_key(&key)
                && let Some(oldest) = files.iter().max_by_key(|(_, partial)| idle(partial)).map(|(key, _)| key.clone())
            {
                files.remove(&oldest);
            }
            let new = || {
                Arc::new(Mutex::new(Partial {
                    file: None,
                    received: 0,
                    touched: Instant::now(),
                    bytes: Arc::clone(&self.bytes),
                }))
            };
            Arc::clone(files.entry(key.clone()).or_insert_with(new))
        };
        let mut partial = partial.lock().expect("partial lock");
        let added = data.len() as u64;
        if offset != partial.received || added > size.saturating_sub(offset) {
            return Ok(Arrived::Part(partial.received));
        }
        let mut file = match partial.file.take() {
            Some(file) => file,
            None => self.file()?,
        };
        if let Err(error) = file.write_all(data) {
            // Some of the Part May Be Written, So the File Starts Over.
            partial.clear();
            return Err(error);
        }
        partial.received += added;
        partial.touched = Instant::now();
        self.bytes.fetch_add(added, Ordering::Relaxed);
        if partial.received < size {
            partial.file = Some(file);
            return Ok(Arrived::Part(partial.received));
        }
        partial.clear();
        self.files.lock().expect("incoming lock").remove(&key);
        Ok(Arrived::Whole(file))
    }
}

impl Partial {
    /// Forgets what arrived.
    fn clear(&mut self) {
        self.bytes.fetch_sub(self.received, Ordering::Relaxed);
        self.received = 0;
        self.file = None;
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        self.clear();
    }
}

/* === Public Functions === */

/// The part of the file at `path` a request asks for, or all of it when it names no limit.
pub fn read_part(path: &Path, offset: u64, limit: u64) -> Result<pb::GetBlobResponse, Status> {
    let failed = |error: std::io::Error| match error.kind() {
        ErrorKind::NotFound => Status::not_found("the server does not have that file"),
        _ => Status::internal(error.to_string()),
    };
    let mut file = std::fs::File::open(path).map_err(failed)?;
    let size = file.metadata().map_err(failed)?.len();
    let mut data = Vec::new();
    if limit == 0 {
        if size > MAX_WHOLE {
            return Err(Status::failed_precondition("Update the app to download files this large."));
        }
        file.read_to_end(&mut data).map_err(failed)?;
        return Ok(pb::GetBlobResponse { data, size: 0 });
    }
    file.seek(SeekFrom::Start(offset)).map_err(failed)?;
    file.take(limit.min(PART as u64)).read_to_end(&mut data).map_err(failed)?;
    Ok(pb::GetBlobResponse { data, size })
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn part(arrived: std::io::Result<Arrived>) -> u64 {
        match arrived.unwrap() {
            Arrived::Part(received) => received,
            Arrived::Whole(_) => panic!("the file is not whole"),
        }
    }

    #[test]
    fn a_file_grows_only_at_its_end_and_leaves_once_whole() {
        let folder = tempfile::tempdir().unwrap();
        let left = || std::fs::read_dir(folder.path()).unwrap().count();
        std::fs::write(folder.path().join(format!("{UPLOAD}old")), b"half").unwrap();
        std::fs::write(folder.path().join("stored"), b"whole").unwrap();
        let incoming = Incoming::open(folder.path()).unwrap();
        assert_eq!(left(), 1, "only what a crash left unfinished goes");

        assert_eq!(part(incoming.write("a", 6, 0, b"abc")), 3);
        assert_eq!(part(incoming.write("a", 6, 0, b"abc")), 3, "a part sent twice counts once");
        assert_eq!(part(incoming.write("a", 6, 5, b"f")), 3, "a gap is refused");
        assert_eq!(part(incoming.write("a", 6, 3, b"defg")), 3, "so is more than the size");
        assert_eq!(part(incoming.write("a", 9, 0, b"x")), 1, "another size is another file");
        assert_eq!((incoming.received("a", 6), incoming.received("b", 6), incoming.bytes()), (3, 0, 4));
        let Arrived::Whole(file) = incoming.write("a", 6, 3, b"def").unwrap() else { panic!("the file is whole") };
        assert_eq!(std::fs::read(file.path()).unwrap(), b"abcdef");
        assert_eq!((incoming.received("a", 6), incoming.bytes()), (0, 1));
        assert!(matches!(incoming.write("empty", 0, 0, b"").unwrap(), Arrived::Whole(_)));
        for name in 0..2 * MOST {
            assert_eq!(part(incoming.write(&format!("many {name}"), 9, 0, b"x")), 1);
        }
        assert_eq!((incoming.bytes(), left()), (MOST as u64, MOST + 2), "only so many are kept");
        drop((file, incoming));
        assert_eq!(left(), 1);
    }

    #[test]
    fn a_stored_file_reads_whole_or_in_parts() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("file");
        std::fs::write(&path, b"abcdef").unwrap();
        let read = |offset, limit| read_part(&path, offset, limit).map(|read| (read.data, read.size)).unwrap();
        assert_eq!(read(0, 0), (b"abcdef".to_vec(), 0));
        assert_eq!(read(0, 4), (b"abcd".to_vec(), 6));
        assert_eq!(read(4, 4), (b"ef".to_vec(), 6));
        assert_eq!(read(9, 4), (Vec::new(), 6));
        assert_eq!(read_part(&folder.path().join("none"), 0, 4).unwrap_err().code(), tonic::Code::NotFound);
    }
}
