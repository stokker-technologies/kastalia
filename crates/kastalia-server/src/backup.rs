/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Built-in backups: consistent snapshots of the account database and every graph, sealed to the
//! operator's backup keys, sent to a folder or an S3-compatible bucket, thinned on a schedule and
//! restored with one command.
//!
//! A run writes, in this order, so a listed archive always has what it needs:
//!
//! - `blobs/<sha256>`: each stored file once, sealed again on its own; later runs skip what is there.
//! - `archives/kastalia-<UTC time>.blobs`: the blob hashes the archive refers to, so thinning can
//!   drop blobs no kept archive needs without opening archives.
//! - `archives/kastalia-<UTC time>.kbk`: a gzipped tar of `control.db`, each `graphs/<folder>/relay.db`
//!   and a trailing `manifest.json` with every file's size and SHA-256, sealed as a whole.
//!
//! The server holds only public recipients, so it cannot read its own backups. A restore needs one
//! of the operator's secrets.

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

// Third Party Imports
use kastalia_crypto::backup::{self as seal, BackupRecipient, BackupSecret};
use object_store::aws::{AmazonS3, AmazonS3Builder};
use object_store::{ObjectStore, ObjectStoreExt, PutPayload};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use time::macros::format_description;

/* === Constants === */

/// Where a run stages its snapshots, inside the data folder, emptied before and after.
const STAGING: &str = "backup-staging";

/// When the last run finished, in the data folder.
const STATE: &str = "backup-state.json";

const ARCHIVES: &str = "archives/";
const BLOBS: &str = "blobs/";
const PREFIX: &str = "kastalia-";
const ARCHIVE: &str = ".kbk";
const LIST: &str = ".blobs";
const MANIFEST: &str = "manifest.json";

/// The databases a graph folder may hold: a relayed graph's sealed log, or a graph from before
/// end-to-end encryption.
const DATABASES: [&str; 2] = ["relay.db", "graph.db"];

/// The folders of a graph's files: sealed files of a relayed graph, or plaintext attachments.
const FILE_FOLDERS: [&str; 2] = ["sealed", "files"];

/// Files in a graph's `files` folder that are not attachments.
const SKIPPED: [&str; 4] = [".trash", ".damaged", ".unconfirmed", "kastalia-blobs.format"];

/* === Structs === */

/// The backup settings; see [`crate::Config`].
#[derive(Clone, Debug)]
pub struct Settings {
    pub target: Target,

    /// How often a backup runs.
    pub interval: Duration,

    pub keep: Keep,

    /// Who can open the backups. At least one.
    pub recipients: Vec<BackupRecipient>,
}

/// How many archives survive thinning: the newest of each of the last `daily` days, `weekly`
/// weeks and `monthly` months. The newest archive always survives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keep {
    pub daily: usize,
    pub weekly: usize,
    pub monthly: usize,
}

/// What a run did.
#[derive(Debug, Default)]
pub struct Report {
    pub archive: String,
    pub graphs: usize,
    pub blobs_uploaded: usize,
    pub blobs_kept: usize,
    pub archives_removed: usize,
    pub blobs_removed: usize,
}

/// One archive in the target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Archive {
    pub name: String,

    /// When it was taken, in Unix seconds.
    pub taken_at: i64,
}

/// What `backup-state.json` holds.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct State {
    /// The last successful run, in Unix seconds.
    pub last_success: Option<i64>,

    /// The archive it wrote.
    pub last_archive: Option<String>,

    /// The last failure, if it came after the last success.
    pub last_error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Manifest {
    format: u32,
    server_version: String,
    taken_at: i64,
    /// Files in the archive by path, with their size and SHA-256.
    files: BTreeMap<String, Entry>,
    /// Attached files by path under the data folder (`graphs/<folder>/files/...`).
    blobs: BTreeMap<String, Entry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    size: u64,
    sha256: String,
}

/// An S3 bucket with the runtime that drives it from blocking code.
struct Bucket {
    store: AmazonS3,
    prefix: String,
    runtime: tokio::runtime::Runtime,
}

/* === Enums === */

/// Where backups go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A folder, such as a second volume. A folder on the same disk only guards against mistakes.
    Folder(PathBuf),

    /// `s3://bucket/prefix`, with credentials, region and endpoint from the standard `AWS_*`
    /// variables, so any S3-compatible store works.
    S3 { bucket: String, prefix: String },
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("database snapshot failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("backup store: {0}")]
    Store(#[from] object_store::Error),
    #[error("{0}")]
    Crypto(#[from] kastalia_crypto::Error),
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// The opened target.
enum Store {
    Folder(PathBuf),
    S3(Box<Bucket>),
}

/* === Implementations === */

impl Default for Keep {
    fn default() -> Self {
        Self { daily: 7, weekly: 4, monthly: 12 }
    }
}

impl Keep {
    /// `daily,weekly,monthly`, such as `7,4,12`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let numbers: Vec<usize> =
            text.split(',').map(|part| part.trim().parse::<usize>()).collect::<Result<_, _>>().map_err(|error| error.to_string())?;
        match numbers.as_slice() {
            [daily, weekly, monthly] => Ok(Self {
                daily: *daily,
                weekly: *weekly,
                monthly: *monthly,
            }),
            _ => Err("expected daily,weekly,monthly, such as 7,4,12".to_owned()),
        }
    }
}

impl Target {
    /// `s3://bucket/prefix` or a folder path.
    pub fn parse(text: &str) -> Result<Self, String> {
        match text.strip_prefix("s3://") {
            Some(rest) => {
                let (bucket, prefix) = rest.split_once('/').unwrap_or((rest, ""));
                if bucket.is_empty() {
                    return Err("an s3:// target needs a bucket".to_owned());
                }
                Ok(Self::S3 {
                    bucket: bucket.to_owned(),
                    prefix: prefix.trim_matches('/').to_owned(),
                })
            }
            None => Ok(Self::Folder(PathBuf::from(text))),
        }
    }

    fn open(&self) -> Result<Store> {
        Ok(match self {
            Self::Folder(path) => {
                fs::create_dir_all(path.join(ARCHIVES))?;
                fs::create_dir_all(path.join(BLOBS))?;
                Store::Folder(path.clone())
            }
            Self::S3 { bucket, prefix } => Store::S3(Box::new(Bucket {
                store: AmazonS3Builder::from_env().with_bucket_name(bucket).build()?,
                prefix: prefix.clone(),
                runtime: tokio::runtime::Builder::new_current_thread().enable_all().build()?,
            })),
        })
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Folder(path) => write!(f, "{}", path.display()),
            Self::S3 { bucket, prefix } => write!(f, "s3://{bucket}/{prefix}"),
        }
    }
}

impl Bucket {
    fn key(&self, name: &str) -> object_store::path::Path {
        object_store::path::Path::from(format!("{}/{name}", self.prefix).trim_start_matches('/'))
    }
}

impl Store {
    fn put(&self, name: &str, bytes: Vec<u8>) -> Result<()> {
        match self {
            Self::Folder(root) => {
                let path = root.join(name);
                let partial = path.with_extension("partial");
                // Synced through the handle that wrote it: Windows refuses to flush a file
                // opened only for reading.
                let mut file = File::create(&partial)?;
                file.write_all(&bytes)?;
                file.sync_all()?;
                drop(file);
                fs::rename(partial, path)?;
            }
            Self::S3(bucket) => {
                bucket.runtime.block_on(bucket.store.put(&bucket.key(name), PutPayload::from(bytes)))?;
            }
        }
        Ok(())
    }

    fn get(&self, name: &str) -> Result<Vec<u8>> {
        Ok(match self {
            Self::Folder(root) => fs::read(root.join(name))?,
            Self::S3(bucket) => bucket.runtime.block_on(async { bucket.store.get(&bucket.key(name)).await?.bytes().await })?.to_vec(),
        })
    }

    /// Names under `folder` (`archives/` or `blobs/`), without the folder.
    fn list(&self, folder: &str) -> Result<Vec<String>> {
        match self {
            Self::Folder(root) => {
                let mut names = Vec::new();
                for entry in fs::read_dir(root.join(folder))? {
                    let name = entry?.file_name().to_string_lossy().into_owned();
                    if !name.ends_with(".partial") {
                        names.push(name);
                    }
                }
                Ok(names)
            }
            Self::S3(bucket) => {
                let prefix = bucket.key(folder);
                let listing = bucket.runtime.block_on(bucket.store.list_with_delimiter(Some(&prefix)))?;
                Ok(listing.objects.into_iter().filter_map(|object| object.location.filename().map(str::to_owned)).collect())
            }
        }
    }

    fn delete(&self, name: &str) -> Result<()> {
        match self {
            Self::Folder(root) => match fs::remove_file(root.join(name)) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
                _ => Ok(()),
            },
            Self::S3(bucket) => Ok(bucket.runtime.block_on(bucket.store.delete(&bucket.key(name)))?),
        }
    }
}

/* === Public Functions === */

/// Takes one backup of the server in `data` (with its graphs in `library`) now.
pub fn run(settings: &Settings, data: &Path, library: &Path) -> Result<Report> {
    if settings.recipients.is_empty() {
        return Err(Error::Invalid("backups need at least one recipient".to_owned()));
    }
    let store = settings.target.open()?;
    let staging = data.join(STAGING);
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging)?;
    let result = run_in(settings, &store, data, library, &staging);
    let _ = fs::remove_dir_all(&staging);
    let mut state = read_state(data);
    match &result {
        Ok(report) => {
            state.last_success = Some(OffsetDateTime::now_utc().unix_timestamp());
            state.last_archive = Some(report.archive.clone());
            state.last_error = None;
        }
        Err(error) => state.last_error = Some(error.to_string()),
    }
    write_state(data, &state)?;
    result
}

/// The archives in the target, newest first.
pub fn list(target: &Target) -> Result<Vec<Archive>> {
    list_in(&target.open()?)
}

/// Restores the archive `name` (the newest when `None`) into `data`, which must not hold a server
/// yet, and its graphs into `library`. Every file is checked against the manifest before it lands.
pub fn restore(target: &Target, secret: &BackupSecret, name: Option<&str>, data: &Path, library: &Path) -> Result<Archive> {
    if data.join("control.db").exists() {
        return Err(Error::Invalid(format!("{} already holds a server; restore into an empty data folder", data.display())));
    }
    let archives = list(target)?;
    let archive = match name {
        Some(name) => archives.into_iter().find(|archive| archive.name == name || archive.name == format!("{name}{ARCHIVE}")),
        None => archives.into_iter().next(),
    }
    .ok_or_else(|| Error::Invalid(format!("no backup archive in {target}")))?;
    let store = target.open()?;
    let staging = data.join(STAGING);
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging)?;
    let sealed = store.get(&format!("{ARCHIVES}{}", archive.name))?;
    let mut tarball = Vec::new();
    seal::open_stream(secret, sealed.as_slice(), &mut tarball)?;
    tar::Archive::new(flate2::read::GzDecoder::new(tarball.as_slice())).unpack(&staging)?;
    let manifest: Manifest =
        serde_json::from_slice(&fs::read(staging.join(MANIFEST))?).map_err(|error| Error::Invalid(format!("manifest: {error}")))?;
    for (path, entry) in &manifest.files {
        check(&staging.join(path), entry, path)?;
    }
    for (path, entry) in &manifest.blobs {
        let mut plain = Vec::new();
        seal::open_stream(secret, store.get(&format!("{BLOBS}{}", entry.sha256))?.as_slice(), &mut plain)?;
        let destination = staging.join(path);
        fs::create_dir_all(destination.parent().expect("blob paths have a folder"))?;
        fs::write(&destination, plain)?;
        check(&destination, entry, path)?;
    }
    fs::create_dir_all(data)?;
    fs::create_dir_all(library)?;
    for path in manifest.files.keys().chain(manifest.blobs.keys()) {
        let destination = match path.strip_prefix("graphs/") {
            Some(rest) => library.join(rest),
            None => data.join(path),
        };
        fs::create_dir_all(destination.parent().expect("restored paths have a folder"))?;
        fs::rename(staging.join(path), destination)?;
    }
    let _ = fs::remove_dir_all(&staging);
    Ok(archive)
}

/// The last run's outcome, from the data folder.
pub fn read_state(data: &Path) -> State {
    fs::read(data.join(STATE)).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// How long until the next backup is due: now when none ran yet.
pub fn due_in(settings: &Settings, data: &Path) -> Duration {
    let Some(last) = read_state(data).last_success else { return Duration::ZERO };
    let elapsed = OffsetDateTime::now_utc().unix_timestamp().saturating_sub(last).max(0) as u64;
    settings.interval.saturating_sub(Duration::from_secs(elapsed))
}

/// The archives to remove so the ones `keep` names remain, from archives newest first.
pub fn thin(archives: &[Archive], keep: Keep) -> Vec<Archive> {
    let mut kept = BTreeSet::new();
    if let Some(newest) = archives.first() {
        kept.insert(newest.name.clone());
    }
    for (period, count) in [(86_400, keep.daily), (7 * 86_400, keep.weekly), (30 * 86_400, keep.monthly)] {
        let mut seen = BTreeSet::new();
        for archive in archives {
            let bucket = archive.taken_at.div_euclid(period);
            if seen.len() < count && seen.insert(bucket) {
                kept.insert(archive.name.clone());
            }
        }
    }
    archives.iter().filter(|archive| !kept.contains(&archive.name)).cloned().collect()
}

/// Runs backups on schedule on a thread of their own until `stop` is cancelled. A failed run is
/// retried after an hour, or after the interval when that is shorter.
pub fn schedule(settings: Settings, data: PathBuf, library: PathBuf, stop: tokio_util::sync::CancellationToken) -> std::io::Result<()> {
    tracing::info!(target = %settings.target, interval = ?settings.interval, "backups on");
    std::thread::Builder::new().name("kastalia-backup".into()).spawn(move || {
        let mut wait = due_in(&settings, &data);
        loop {
            let deadline = std::time::Instant::now() + wait;
            while std::time::Instant::now() < deadline {
                if stop.is_cancelled() {
                    return;
                }
                std::thread::sleep(Duration::from_secs(1).min(deadline.saturating_duration_since(std::time::Instant::now())));
            }
            if stop.is_cancelled() {
                return;
            }
            wait = match run(&settings, &data, &library) {
                Ok(report) => {
                    tracing::info!(
                        archive = %report.archive,
                        graphs = report.graphs,
                        blobs_uploaded = report.blobs_uploaded,
                        archives_removed = report.archives_removed,
                        blobs_removed = report.blobs_removed,
                        "backup done"
                    );
                    settings.interval
                }
                Err(error) => {
                    tracing::error!(%error, "backup failed; retrying later");
                    settings.interval.min(Duration::from_secs(60 * 60))
                }
            };
        }
    })?;
    Ok(())
}

/// What `/backupz` reports: the last success, the last error after it, and whether the next run
/// is overdue by more than one interval.
pub fn status(settings: Option<&Settings>, data: &Path) -> serde_json::Value {
    let Some(settings) = settings else { return serde_json::json!({ "enabled": false }) };
    let state = read_state(data);
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let limit = 2 * settings.interval.as_secs() as i64;
    let overdue = state.last_success.is_none_or(|last| now - last > limit);
    serde_json::json!({
        "enabled": true,
        "target": settings.target.to_string(),
        "last_success": state.last_success,
        "last_archive": state.last_archive,
        "last_error": state.last_error,
        "overdue": overdue,
    })
}

/* === Private Functions === */

fn run_in(settings: &Settings, store: &Store, data: &Path, library: &Path, staging: &Path) -> Result<Report> {
    let taken = OffsetDateTime::now_utc();
    let stamp = taken.format(format_description!("[year][month][day]T[hour][minute][second]Z")).expect("UTC time formats");
    let name = format!("{PREFIX}{stamp}");
    let mut report = Report {
        archive: format!("{name}{ARCHIVE}"),
        ..Report::default()
    };
    let mut manifest = Manifest {
        format: 1,
        server_version: env!("CARGO_PKG_VERSION").to_owned(),
        taken_at: taken.unix_timestamp(),
        files: BTreeMap::new(),
        blobs: BTreeMap::new(),
    };

    // Snapshots First, So the Archive Holds One Consistent Moment of Each Database.
    snapshot(&data.join("control.db"), &staging.join("control.db"))?;
    manifest.files.insert("control.db".to_owned(), entry(&staging.join("control.db"))?);
    let mut blob_paths = Vec::new();
    if library.is_dir() {
        for folder in fs::read_dir(library)? {
            let folder = folder?.path();
            let Some(folder_name) = folder.file_name().and_then(|name| name.to_str()).map(str::to_owned) else { continue };
            // A Relayed Graph Is Its Sealed Log; a Folder From Before Encryption Keeps Its graph.db.
            let databases: Vec<_> = DATABASES.iter().filter(|name| folder.join(name).is_file()).collect();
            if databases.is_empty() || folder_name.starts_with('.') {
                continue;
            }
            for name in databases {
                let relative = format!("graphs/{folder_name}/{name}");
                snapshot(&folder.join(name), &staging.join(&relative))?;
                manifest.files.insert(relative.clone(), entry(&staging.join(&relative))?);
            }
            report.graphs += 1;
            for files in FILE_FOLDERS {
                collect_blobs(&folder.join(files), &format!("graphs/{folder_name}/{files}"), &mut blob_paths)?;
            }
        }
    }

    // Blobs Next, Each Once, So a Listed Archive Never Points at a Missing One.
    let present: BTreeSet<String> = store.list(BLOBS)?.into_iter().collect();
    for (relative, path) in blob_paths {
        let entry = entry(&path)?;
        if !present.contains(&entry.sha256) && !manifest.blobs.values().any(|known| known.sha256 == entry.sha256) {
            let mut sealed = Vec::new();
            seal::seal_stream(&settings.recipients, BufReader::new(File::open(&path)?), &mut sealed)?;
            store.put(&format!("{BLOBS}{}", entry.sha256), sealed)?;
            report.blobs_uploaded += 1;
        }
        manifest.blobs.insert(relative, entry);
    }
    let hashes: BTreeSet<&str> = manifest.blobs.values().map(|entry| entry.sha256.as_str()).collect();
    report.blobs_kept = hashes.len();
    let list = hashes.iter().copied().collect::<Vec<_>>().join("\n");
    store.put(&format!("{ARCHIVES}{name}{LIST}"), list.into_bytes())?;

    // The Archive Last: Tar and Gzip, Manifest at the End, Then Sealed as a Whole.
    let tarball = staging.join("archive.tar.gz");
    {
        let mut builder =
            tar::Builder::new(flate2::write::GzEncoder::new(BufWriter::new(File::create(&tarball)?), flate2::Compression::default()));
        for path in manifest.files.keys() {
            builder.append_path_with_name(staging.join(path), path)?;
        }
        let bytes = serde_json::to_vec_pretty(&manifest).map_err(|error| Error::Invalid(error.to_string()))?;
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o600);
        header.set_cksum();
        builder.append_data(&mut header, MANIFEST, bytes.as_slice())?;
        builder.into_inner()?.finish()?.flush()?;
    }
    let mut sealed = Vec::new();
    seal::seal_stream(&settings.recipients, BufReader::new(File::open(&tarball)?), &mut sealed)?;
    store.put(&format!("{ARCHIVES}{}", report.archive), sealed)?;

    // Thinning: Old Archives, Then Blobs No Kept Archive Lists.
    let archives = list_in(store)?;
    for archive in thin(&archives, settings.keep) {
        store.delete(&format!("{ARCHIVES}{}", archive.name))?;
        store.delete(&format!("{ARCHIVES}{}", archive.name.replace(ARCHIVE, LIST)))?;
        report.archives_removed += 1;
    }
    let mut needed = BTreeSet::new();
    for archive in list_in(store)? {
        let listed = store.get(&format!("{ARCHIVES}{}", archive.name.replace(ARCHIVE, LIST)))?;
        needed.extend(String::from_utf8_lossy(&listed).lines().map(str::to_owned));
    }
    for blob in store.list(BLOBS)? {
        if !needed.contains(&blob) {
            store.delete(&format!("{BLOBS}{blob}"))?;
            report.blobs_removed += 1;
        }
    }
    Ok(report)
}

fn list_in(store: &Store) -> Result<Vec<Archive>> {
    let mut archives: Vec<Archive> =
        store.list(ARCHIVES)?.into_iter().filter_map(|name| Some(Archive { taken_at: parse_name(&name)?, name })).collect();
    archives.sort_by_key(|archive| std::cmp::Reverse(archive.taken_at));
    Ok(archives)
}

/// A consistent copy of a live SQLite database.
fn snapshot(database: &Path, target: &Path) -> Result<()> {
    fs::create_dir_all(target.parent().expect("snapshot targets have a folder"))?;
    let connection = rusqlite::Connection::open_with_flags(database, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.execute("VACUUM INTO ?1", [target.to_string_lossy()])?;
    Ok(())
}

fn collect_blobs(folder: &Path, relative: &str, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
    if !folder.is_dir() {
        return Ok(());
    }
    for item in fs::read_dir(folder)? {
        let item = item?;
        let name = item.file_name().to_string_lossy().into_owned();
        if SKIPPED.contains(&name.as_str()) || name.starts_with(".new-") || name.starts_with(".upload-") {
            continue;
        }
        let path = item.path();
        let child = format!("{relative}/{name}");
        if item.file_type()?.is_dir() {
            collect_blobs(&path, &child, out)?;
        } else {
            out.push((child, path));
        }
    }
    Ok(())
}

fn entry(path: &Path) -> Result<Entry> {
    let mut hash = Sha256::new();
    let mut file = BufReader::new(File::open(path)?);
    let mut buffer = vec![0; 1 << 16];
    let mut size = 0u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        size += read as u64;
        hash.update(&buffer[..read]);
    }
    Ok(Entry {
        size,
        sha256: hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect(),
    })
}

fn check(path: &Path, expected: &Entry, name: &str) -> Result<()> {
    let found = entry(path)?;
    if found.size != expected.size || found.sha256 != expected.sha256 {
        return Err(Error::Invalid(format!("{name} does not match the backup's manifest")));
    }
    Ok(())
}

fn parse_name(name: &str) -> Option<i64> {
    let stamp = name.strip_prefix(PREFIX)?.strip_suffix(ARCHIVE)?;
    let format = format_description!("[year][month][day]T[hour][minute][second]Z");
    Some(time::PrimitiveDateTime::parse(stamp, format).ok()?.assume_utc().unix_timestamp())
}

fn write_state(data: &Path, state: &State) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(state).map_err(|error| Error::Invalid(error.to_string()))?;
    let partial = data.join(format!("{STATE}.partial"));
    fs::write(&partial, bytes)?;
    fs::rename(partial, data.join(STATE))?;
    Ok(())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn database(path: &Path, value: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let connection = rusqlite::Connection::open(path).unwrap();
        connection.execute_batch("CREATE TABLE t (v TEXT)").unwrap();
        connection.execute("INSERT INTO t VALUES (?1)", [value]).unwrap();
    }

    fn value(path: &Path) -> String {
        rusqlite::Connection::open(path).unwrap().query_row("SELECT v FROM t", [], |row| row.get(0)).unwrap()
    }

    fn server(root: &Path) -> (PathBuf, PathBuf) {
        let data = root.join("data");
        let library = data.join("graphs");
        database(&data.join("control.db"), "accounts");
        database(&library.join("notes/graph.db"), "notes");
        fs::create_dir_all(library.join("notes/files/ab")).unwrap();
        fs::write(library.join("notes/files/ab/abcd"), b"picture").unwrap();
        fs::write(library.join("notes/files/kastalia-blobs.format"), b"1").unwrap();
        database(&library.join("diary/relay.db"), "diary");
        fs::create_dir_all(library.join("diary/sealed")).unwrap();
        fs::write(library.join("diary/sealed/ef01"), b"sealed picture").unwrap();
        fs::write(library.join("diary/sealed/.upload-1"), b"half").unwrap();
        (data, library)
    }

    #[test]
    fn a_backup_restores_into_an_empty_folder_and_only_with_a_secret() {
        let root = tempfile::tempdir().unwrap();
        let (data, library) = server(root.path());
        let secret = BackupSecret::generate().unwrap();
        let settings = Settings {
            target: Target::Folder(root.path().join("target")),
            interval: Duration::from_secs(3600),
            keep: Keep::default(),
            recipients: vec![secret.recipient()],
        };
        let first = run(&settings, &data, &library).unwrap();
        assert_eq!((first.graphs, first.blobs_uploaded), (2, 2));
        assert!(read_state(&data).last_success.is_some());
        assert!(due_in(&settings, &data) > Duration::from_secs(3500));
        // The Target Holds Only Sealed Bytes.
        let sealed = fs::read(root.path().join("target").join(ARCHIVES).join(&first.archive)).unwrap();
        assert!(!sealed.windows(8).any(|window| window == b"accounts"));

        let restored_data = root.path().join("restored");
        let restored_library = restored_data.join("graphs");
        let stranger = BackupSecret::generate().unwrap();
        assert!(restore(&settings.target, &stranger, None, &restored_data, &restored_library).is_err());
        let archive = restore(&settings.target, &secret, None, &restored_data, &restored_library).unwrap();
        assert_eq!(archive.name, first.archive);
        assert_eq!(value(&restored_data.join("control.db")), "accounts");
        assert_eq!(value(&restored_library.join("notes/graph.db")), "notes");
        assert_eq!(fs::read(restored_library.join("notes/files/ab/abcd")).unwrap(), b"picture");
        assert_eq!(value(&restored_library.join("diary/relay.db")), "diary");
        assert_eq!(fs::read(restored_library.join("diary/sealed/ef01")).unwrap(), b"sealed picture");
        assert!(!restored_library.join("diary/sealed/.upload-1").exists());
        assert!(restore(&settings.target, &secret, None, &restored_data, &restored_library).is_err(), "never over a server");
    }

    #[test]
    fn later_runs_skip_blobs_already_backed_up() {
        let root = tempfile::tempdir().unwrap();
        let (data, library) = server(root.path());
        let secret = BackupSecret::generate().unwrap();
        let settings = Settings {
            target: Target::Folder(root.path().join("target")),
            interval: Duration::from_secs(3600),
            keep: Keep::default(),
            recipients: vec![secret.recipient()],
        };
        run(&settings, &data, &library).unwrap();
        std::thread::sleep(Duration::from_millis(1100));
        let second = run(&settings, &data, &library).unwrap();
        assert_eq!((second.blobs_uploaded, second.blobs_kept), (0, 2));
    }

    #[test]
    fn thinning_keeps_the_newest_of_each_day_week_and_month() {
        let day = 86_400;
        let archives: Vec<Archive> = (0..60)
            .map(|age| Archive {
                name: format!("a{age}"),
                taken_at: 100 * day - age * day / 2,
            })
            .collect();
        let removed = thin(&archives, Keep { daily: 3, weekly: 0, monthly: 0 });
        let kept: Vec<&str> = archives.iter().filter(|archive| !removed.contains(archive)).map(|archive| archive.name.as_str()).collect();
        assert_eq!(kept, ["a0", "a1", "a3"]);
        assert_eq!(thin(&archives[..1], Keep { daily: 0, weekly: 0, monthly: 0 }), Vec::new(), "the newest always stays");
    }

    #[test]
    fn targets_and_retention_parse() {
        assert_eq!(
            Target::parse("s3://bucket/a/b/").unwrap(),
            Target::S3 {
                bucket: "bucket".into(),
                prefix: "a/b".into()
            }
        );
        assert_eq!(Target::parse("/mnt/backups").unwrap(), Target::Folder("/mnt/backups".into()));
        assert!(Target::parse("s3://").is_err());
        assert_eq!(Keep::parse("1, 2,3").unwrap(), Keep { daily: 1, weekly: 2, monthly: 3 });
        assert!(Keep::parse("1,2").is_err());
    }
}
