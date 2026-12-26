/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Rolling backups of a graph database: consistent snapshots taken beside the graph while it is open,
// each checked before it counts, thinned to recent and daily ones, and restored as a new graph. One
// is also taken of every graph before an update of the app, and those are thinned on their own.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

// Third Party Imports
use rusqlite::{Connection, OpenFlags};
use time::OffsetDateTime;
use time::macros::format_description;

// Local Imports
use crate::error::{Error, Result};
use crate::schema::{self, APPLICATION_ID};
use kastalia_domain::markup;

/* === Constants === */

/// How many of the newest backups are always kept.
pub const KEEP_RECENT: usize = 24;

/// How many days keep their newest backup beyond the recent ones.
pub const KEEP_DAILY: usize = 14;

/// How many of the newest backups taken before an update are always kept, beside the others.
pub const KEEP_UPDATES: usize = 3;

/// How long after a backup the next one is due while the graph changes.
pub const INTERVAL: Duration = Duration::from_secs(60 * 60);

/// Every backup is `graph-<UTC time>.db`, such as `graph-20261218T153000Z.db`.
const PREFIX: &str = "graph-";

/// One taken before an update is `before-update-<UTC time>.db`.
const UPDATE_PREFIX: &str = "before-update-";
const SUFFIX: &str = ".db";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// One backup of a graph database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backup {
    pub path: PathBuf,
    /// When it was taken, in Unix seconds (UTC).
    pub taken_at: i64,
    /// Whether it was taken before an update of the app.
    pub before_update: bool,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// The folder a graph's backups go to: `backups/` in a graph's own folder (`graph.db`), or
/// `<name>.backups` beside a loose database such as `notes.db`.
pub fn folder_for(database: &Path) -> PathBuf {
    let parent = database.parent().unwrap_or_else(|| Path::new("."));
    match database.file_name().and_then(|name| name.to_str()) {
        Some("graph.db") => parent.join("backups"),
        _ => parent.join(format!("{}.backups", database.file_stem().and_then(|stem| stem.to_str()).unwrap_or("graph"))),
    }
}

/// The database whose backups `backup` lies among, the reverse of [`folder_for`], when there is one.
pub fn database_of(backup: &Path) -> Option<PathBuf> {
    let folder = backup.parent()?;
    let database = match folder.file_name()?.to_str()? {
        "backups" => folder.with_file_name("graph.db"),
        name => folder.with_file_name(format!("{}.db", name.strip_suffix(".backups")?)),
    };
    database.is_file().then_some(database)
}

/// Takes a consistent snapshot of `database` into `folder` and checks it before it counts. The
/// snapshot reads through its own read-only connection, so it can run beside the writer, off the UI
/// thread, and sees only whole committed transactions.
pub fn take(database: &Path, folder: &Path) -> Result<Backup> {
    take_at(database, folder, PREFIX, OffsetDateTime::now_utc())
}

/// Takes a backup before the app is updated, unless the last one taken for an update already holds
/// everything in the graph. So it can run once an update is downloaded and again right before it goes
/// in, and the second run costs only the graphs that changed meanwhile.
pub fn take_before_update(database: &Path, folder: &Path) -> Result<Option<Backup>> {
    if let Some(last) = list(folder)?.into_iter().find(|backup| backup.before_update)
        && let (Ok(last), Ok(now)) = (state(&last.path), state(database))
        && last == now
    {
        return Ok(None);
    }
    take_at(database, folder, UPDATE_PREFIX, OffsetDateTime::now_utc()).map(Some)
}

/// Takes a backup when the newest one in `folder` is at least [`INTERVAL`] old, or there is none.
pub fn take_if_due(database: &Path, folder: &Path) -> Result<Option<Backup>> {
    let now = OffsetDateTime::now_utc();
    let due = list(folder)?.first().is_none_or(|newest| now.unix_timestamp() - newest.taken_at >= INTERVAL.as_secs().cast_signed());
    if !due {
        return Ok(None);
    }
    take_at(database, folder, PREFIX, now).map(Some)
}

/// The backups in `folder`, newest first. Files not named like a backup are ignored.
pub fn list(folder: &Path) -> Result<Vec<Backup>> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut backups = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some((taken_at, copy, before_update)) = parse(&name) {
            let path = entry.path();
            backups.push((copy, Backup { path, taken_at, before_update }));
        }
    }
    backups.sort_by_key(|(copy, backup)| std::cmp::Reverse((backup.taken_at, *copy)));
    Ok(backups.into_iter().map(|(_, backup)| backup).collect())
}

/// Deletes the backups beyond the newest `recent` and the newest of each of the last `daily` days
/// that have one, and those taken before an update beyond the newest [`KEEP_UPDATES`]. Returns how
/// many went.
pub fn prune(folder: &Path, recent: usize, daily: usize) -> Result<usize> {
    let (updates, backups): (Vec<_>, Vec<_>) = list(folder)?.into_iter().partition(|backup| backup.before_update);
    let mut days = BTreeSet::new();
    let mut removed = 0;
    for backup in updates.iter().skip(KEEP_UPDATES) {
        std::fs::remove_file(&backup.path)?;
        removed += 1;
    }
    for (index, backup) in backups.iter().enumerate() {
        let day = backup.taken_at.div_euclid(24 * 60 * 60);
        let keep_daily = days.len() < daily && !days.contains(&day);
        if index < recent || keep_daily {
            days.insert(day);
            continue;
        }
        std::fs::remove_file(&backup.path)?;
        removed += 1;
    }
    Ok(removed)
}

/// The hashes of the files the graph in `database` holds, each with whether a live page or block does;
/// the others belong to deleted ones, which can still be restored.
pub fn files(database: &Path) -> Result<BTreeMap<String, bool>> {
    let connection = read_only(database)?;
    let mut files = BTreeMap::new();
    let mut add = |hash: &str, live: bool| *files.entry(hash.to_owned()).or_default() |= live;
    let mut rows =
        connection.prepare("SELECT f.hash, n.deleted_at IS NULL FROM files f JOIN nodes n ON n.id = f.node WHERE f.deleted_at IS NULL")?;
    let mut rows = rows.query([])?;
    while let Some(row) = rows.next()? {
        add(&row.get::<_, String>(0)?, row.get(1)?);
    }
    let mut texts = connection
        .prepare("SELECT b.content, n.deleted_at IS NULL FROM blocks b JOIN nodes n ON n.id = b.id WHERE instr(b.content, 'blob:') > 0")?;
    let mut texts = texts.query([])?;
    while let Some(row) = texts.next()? {
        let live = row.get(1)?;
        markup::blob_refs(&row.get::<_, String>(0)?).for_each(|hash| add(hash, live));
    }
    Ok(files)
}

/// Checks that `path` is a whole Kastalia graph database: SQLite's quick check passes and the file
/// carries the graph's application id.
pub fn verify(path: &Path) -> Result<()> {
    let connection = read_only(path)?;
    let fail = |reason: String| Error::Backup { path: path.display().to_string(), reason };
    let check: String = connection.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
    if check != "ok" {
        return Err(fail(check));
    }
    let application_id: i32 = connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
    if application_id != APPLICATION_ID {
        return Err(fail(format!("application id {application_id:#x} is not a Kastalia graph")));
    }
    Ok(())
}

/// Copies `backup` to `target`, a new database file, as a graph of its own: it is checked first, refused
/// when a newer build wrote it, and forgets that graph's sync state, the keys to it on servers
/// included. Being a new file, it gets a device id of its own when it first opens, so its edits never
/// share operation ids with the graph it was taken from. The original graph and the backup stay as they
/// are.
pub fn restore_copy(backup: &Path, target: &Path) -> Result<()> {
    verify(backup)?;
    if target.exists() {
        return Err(Error::Backup {
            path: target.display().to_string(),
            reason: "the restore target already exists".to_owned(),
        });
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let source = read_only(backup)?;
    schema::classify(&source)?;
    source.execute("VACUUM INTO ?1", [target.to_string_lossy()])?;
    drop(source);
    let mut copy = Connection::open(target)?;
    // The Copy May Be Handed On, So What It Forgets Is Overwritten Too.
    copy.pragma_update(None, "secure_delete", true)?;
    let transaction = copy.transaction()?;
    transaction.execute("DELETE FROM sync_state", [])?;
    if transaction.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? >= 7 {
        transaction.execute_batch(
            "DELETE FROM sync_acks; DELETE FROM host_receipts; DELETE FROM sync_refusals;
            DELETE FROM sqlite_sequence WHERE name='host_receipts';
            DELETE FROM sync_links; INSERT INTO sync_links(link,graph) SELECT 1,value FROM meta WHERE key='graph_id';",
        )?;
    }
    transaction.commit()?;
    Ok(())
}

/* === Private Functions === */

/// Reads a database beside whoever writes it, waiting out a short lock.
fn read_only(path: &Path) -> Result<Connection> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    Ok(connection)
}

/// What tells two copies of a graph apart: its schema version and the last operation it logged, a
/// number that never goes back. Every change to pages, blocks, properties and files is logged.
fn state(database: &Path) -> Result<(i64, i64)> {
    let connection = read_only(database)?;
    let version = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let logged = connection.query_row("SELECT coalesce(max(seq), 0) FROM sqlite_sequence WHERE name = 'changes'", [], |row| row.get(0))?;
    Ok((version, logged))
}

fn take_at(database: &Path, folder: &Path, prefix: &str, now: OffsetDateTime) -> Result<Backup> {
    std::fs::create_dir_all(folder)?;
    let stamp =
        now.to_offset(time::UtcOffset::UTC).format(format_description!("[year][month][day]T[hour][minute][second]Z")).map_err(|error| {
            Error::Backup {
                path: folder.display().to_string(),
                reason: error.to_string(),
            }
        })?;
    let mut path = folder.join(format!("{prefix}{stamp}{SUFFIX}"));
    let mut copy = 1;
    while path.exists() {
        copy += 1;
        path = folder.join(format!("{prefix}{stamp}-{copy}{SUFFIX}"));
    }
    // A Snapshot Is Written Under a Name No Listing Matches, Checked, Then Renamed Into Place.
    let partial = path.with_extension("db.partial");
    let _ = std::fs::remove_file(&partial);
    let source = read_only(database)?;
    let written = source.execute("VACUUM INTO ?1", [partial.to_string_lossy()]).map_err(Error::from).and_then(|_| verify(&partial));
    drop(source);
    if let Err(error) = written {
        let _ = std::fs::remove_file(&partial);
        return Err(error);
    }
    std::fs::rename(&partial, &path)?;
    Ok(Backup {
        path,
        taken_at: now.unix_timestamp(),
        before_update: prefix == UPDATE_PREFIX,
    })
}

/// The time a backup's file name records, which one of that second it is, and whether it was taken before
/// an update, or `None` for any other file.
fn parse(name: &str) -> Option<(i64, u32, bool)> {
    let (stamp, before_update) = match name.strip_prefix(UPDATE_PREFIX) {
        Some(stamp) => (stamp, true),
        None => (name.strip_prefix(PREFIX)?, false),
    };
    let stamp = stamp.strip_suffix(SUFFIX)?;
    let (stamp, copy) = match stamp.split_once('-') {
        Some((stamp, copy)) => (stamp, copy.parse().ok()?),
        None => (stamp, 1),
    };
    let format = format_description!("[year][month][day]T[hour][minute][second]Z");
    let parsed = time::PrimitiveDateTime::parse(stamp, format).ok()?;
    Some((parsed.assume_utc().unix_timestamp(), copy, before_update))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn names_carry_their_time_and_copies() {
        assert_eq!(parse("graph-20261218T153000Z.db"), Some((1_797_607_800, 1, false)));
        assert_eq!(parse("graph-20261218T153000Z-2.db"), Some((1_797_607_800, 2, false)));
        assert_eq!(parse("before-update-20261218T153000Z.db"), Some((1_797_607_800, 1, true)));
        assert_eq!(parse("graph-20261218T153000Z.db.partial"), None);
        assert_eq!(parse("graph.v3-backup.db.bak"), None);
        assert_eq!(parse("graph-20261218T153000Z-x.db"), None);
    }

    #[::core::prelude::v1::test]
    fn graph_folders_and_loose_databases_have_their_own_backup_folder() {
        assert_eq!(folder_for(Path::new("/g/default/graph.db")), Path::new("/g/default/backups"));
        assert_eq!(folder_for(Path::new("/notes/notes.db")), Path::new("/notes/notes.backups"));
    }
}
