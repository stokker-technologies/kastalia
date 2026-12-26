/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A whole graph as one file, to keep anywhere: a zip of its database and every attached file. Restoring
// one, or a rolling backup of the database alone, makes a new graph and touches no other. All of it
// takes as long as the disk does, so it runs off the UI thread.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::path::Path;

// Third Party Imports
use tempfile::TempDir;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

// Local Imports
use crate::error::Result;
use crate::{BlobStore, Folder, backup, files_folder};
use kastalia_blobs::Error as BlobError;

/* === Constants === */

/// The extension of a graph saved as one file.
pub const EXTENSION: &str = "kastalia-backup";

/// The database's name in the zip, and in a graph's own folder.
const DATABASE: &str = "graph.db";

/// Where the zip holds the attached files, each named by its hash.
const FILES: &str = "files/";

/// What every SQLite database starts with, which tells a backup of the database alone from a zip.
const SQLITE: &[u8] = b"SQLite format 3\0";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A graph read back from a backup, waiting beside the others for its place. Dropped before
/// [`Restored::place`], it leaves nothing.
#[derive(Debug)]
pub struct Restored {
    folder: TempDir,

    /// How many files its pages use that the backup did not bring.
    pub missing: usize,
}

/// Counts the bytes that pass through to `inner`.
struct Counted<'a, T> {
    inner: T,
    done: &'a mut u64,
    total: u64,
    progress: &'a mut dyn FnMut(u64, u64),
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl<T> Counted<'_, T> {
    fn count(&mut self, bytes: usize) -> usize {
        *self.done += bytes as u64;
        (self.progress)(*self.done, self.total);
        bytes
    }
}

impl<T: Read> Read for Counted<'_, T> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buffer)?;
        Ok(self.count(read))
    }
}

impl<T: Write> Write for Counted<'_, T> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(bytes)?;
        Ok(self.count(written))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl Restored {
    /// Moves the graph to `database`, a path in a folder of its own on the same disk that holds no
    /// graph yet.
    pub fn place(self, database: &Path) -> Result<()> {
        if database.exists() {
            return Err(refused(database, "the restore target already exists"));
        }
        let from = self.folder.path().join(DATABASE);
        let (files, placed) = (files_folder(&from), files_folder(database));
        fs::rename(&files, &placed).map_err(failed)?;
        fs::rename(&from, database).map_err(|error| {
            let _ = fs::rename(&placed, &files);
            failed(error)
        })
    }
}

/* === Public Functions === */

/// Saves the graph in `database`, with its files from `blobs`, as the one file `target`, replacing what
/// is there only once all of it is written. The graph can be open: the file holds what was saved when
/// this began. `progress` hears the bytes done and the bytes in all. Returns how many files live pages
/// use that are missing or damaged here and so are not in it.
pub fn save(database: &Path, blobs: &dyn BlobStore, target: &Path, mut progress: impl FnMut(u64, u64)) -> Result<usize> {
    let beside = backup::folder_for(database);
    fs::create_dir_all(&beside).map_err(failed)?;
    let staging = tempfile::Builder::new().prefix(".saving-").tempdir_in(&beside).map_err(failed)?;
    let copy = staging.path().join(DATABASE);
    backup::restore_copy(database, &copy)?;

    let (mut held, mut missing) = (Vec::new(), 0);
    let mut total = fs::metadata(&copy).map_err(failed)?.len();
    for (hash, live) in backup::files(&copy)? {
        match blobs.local_path(&hash) {
            Ok(path) => {
                total += fs::metadata(path).map_err(failed)?.len();
                held.push((hash, live));
            }
            Err(BlobError::Missing(_)) => missing += usize::from(live),
            Err(error) => return Err(error.into()),
        }
    }

    let folder = target.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::Builder::new().prefix(".kastalia-backup-").tempfile_in(folder).map_err(failed)?;
    let mut zip = ZipWriter::new(file.as_file_mut());
    let options = SimpleFileOptions::default().large_file(true);
    let mut done = 0;
    zip.start_file(DATABASE, options.compression_method(CompressionMethod::Deflated)).map_err(failed)?;
    let mut counted = Counted {
        inner: File::open(&copy).map_err(failed)?,
        done: &mut done,
        total,
        progress: &mut progress,
    };
    io::copy(&mut counted, &mut zip).map_err(failed)?;
    for (hash, live) in held {
        // Most Files, Such as Pictures and PDFs, Are Compressed Already.
        zip.start_file(format!("{FILES}{hash}"), options.compression_method(CompressionMethod::Stored)).map_err(failed)?;
        let counted = &mut Counted {
            inner: &mut zip,
            done: &mut done,
            total,
            progress: &mut progress,
        };
        match blobs.copy_to(&hash, counted) {
            Ok(_) => {}
            // One Damaged File Must Not Cost the Backup of All the Others.
            Err(BlobError::Corrupt(_) | BlobError::Missing(_)) => {
                zip.abort_file().map_err(failed)?;
                missing += usize::from(live);
            }
            Err(error) => return Err(error.into()),
        }
    }
    zip.finish().map_err(failed)?;
    file.as_file().sync_all().map_err(failed)?;
    file.persist(target).map_err(|error| failed(error.error))?;
    Ok(missing)
}

/// Reads the backup `source` into a folder in `library`, where [`Restored::place`] makes a graph of it.
/// It is a file [`save`] wrote, or a rolling backup of a database, whose attached files come from the
/// graph it was taken of while that is still there. The database and each file are checked; a damaged
/// file is left out and counted as missing. `progress` hears the bytes done and the bytes in all.
pub fn restore(source: &Path, library: &Path, mut progress: impl FnMut(u64, u64)) -> Result<Restored> {
    fs::create_dir_all(library).map_err(failed)?;
    let folder = tempfile::Builder::new().prefix(".restoring-").tempdir_in(library).map_err(failed)?;
    let database = folder.path().join(DATABASE);
    let blobs = Folder::open(files_folder(&database))?;
    let mut done = 0;
    let mut start = Vec::new();
    File::open(source).map_err(failed)?.take(SQLITE.len() as u64).read_to_end(&mut start).map_err(failed)?;
    if start == SQLITE {
        backup::restore_copy(source, &database)?;
        if let Some(origin) = backup::database_of(source)
            && let Ok(held) = Folder::open_read_only(files_folder(&origin))
        {
            let paths: Vec<_> =
                backup::files(&database)?.into_keys().filter_map(|hash| Some((held.local_path(&hash).ok()?, hash))).collect();
            let total = paths.iter().filter_map(|(path, _)| fs::metadata(path).ok()).map(|meta| meta.len()).sum();
            for (path, hash) in paths {
                let counted = Counted {
                    inner: File::open(path).map_err(failed)?,
                    done: &mut done,
                    total,
                    progress: &mut progress,
                };
                take_in(&blobs, counted, &hash)?;
            }
        }
    } else {
        let not_ours = |_| refused(source, "it is not a Kastalia backup");
        let mut zip = ZipArchive::new(File::open(source).map_err(failed)?).map_err(not_ours)?;
        let total = zip.decompressed_size().and_then(|size| u64::try_from(size).ok()).unwrap_or_default();
        let staged = folder.path().join("backup.db");
        let mut counted = Counted {
            inner: zip.by_name(DATABASE).map_err(not_ours)?,
            done: &mut done,
            total,
            progress: &mut progress,
        };
        io::copy(&mut counted, &mut File::create(&staged).map_err(failed)?).map_err(failed)?;
        drop(counted);
        backup::restore_copy(&staged, &database)?;
        fs::remove_file(&staged).map_err(failed)?;
        for index in 0..zip.len() {
            let entry = zip.by_index(index).map_err(failed)?;
            let name = entry.name().map_err(failed)?.into_owned();
            let Some(hash) = name.strip_prefix(FILES).filter(|hash| kastalia_blobs::check(hash).is_ok()) else { continue };
            let counted = Counted {
                inner: entry,
                done: &mut done,
                total,
                progress: &mut progress,
            };
            take_in(&blobs, counted, hash)?;
        }
    }
    let mut missing = 0;
    for (hash, live) in backup::files(&database)? {
        missing += usize::from(live && !blobs.has(&hash)?);
    }
    Ok(Restored { folder, missing })
}

/* === Private Functions === */

/// Stores what `reader` yields when it is the file `hash`, and leaves a damaged one out.
fn take_in(blobs: &Folder, mut reader: impl Read, hash: &str) -> Result<()> {
    match blobs.put_from(&mut reader, Some(hash)) {
        Ok(_) | Err(BlobError::Corrupt(_)) => Ok(()),
        Err(BlobError::Io(error)) if error.kind() == ErrorKind::InvalidData => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn failed(error: impl Into<io::Error>) -> crate::Error {
    kastalia_storage::Error::Io(error.into()).into()
}

fn refused(path: &Path, reason: &str) -> crate::Error {
    kastalia_storage::Error::Backup {
        path: path.display().to_string(),
        reason: reason.to_owned(),
    }
    .into()
}

/* === Tests === */
