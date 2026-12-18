/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Rolling backups of a graph database: consistent snapshots taken beside the graph while it is open,
// each checked before it counts, thinned to recent and daily ones, and restored as a new graph.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

// Third Party Imports
use rusqlite::{Connection, OpenFlags, params};
use time::OffsetDateTime;
use time::macros::format_description;

// Local Imports
use crate::error::{Error, Result};
use crate::schema::APPLICATION_ID;
use kastalia_domain::NodeId;

/* === Constants === */

/// How many of the newest backups are always kept.
pub const KEEP_RECENT: usize = 24;

/// How many days keep their newest backup beyond the recent ones.
pub const KEEP_DAILY: usize = 14;

/// How long after a backup the next one is due while the graph changes.
pub const INTERVAL: Duration = Duration::from_secs(60 * 60);

/// Every backup is `graph-<UTC time>.db`, such as `graph-20261218T153000Z.db`.
const PREFIX: &str = "graph-";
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

/// Takes a consistent snapshot of `database` into `folder` and checks it before it counts. The
/// snapshot reads through its own read-only connection, so it can run beside the writer, off the UI
/// thread, and sees only whole committed transactions.
pub fn take(database: &Path, folder: &Path) -> Result<Backup> {
    take_at(database, folder, OffsetDateTime::now_utc())
}

/// Takes a backup when the newest one in `folder` is at least [`INTERVAL`] old, or there is none.
pub fn take_if_due(database: &Path, folder: &Path) -> Result<Option<Backup>> {
    let now = OffsetDateTime::now_utc();
    let due = list(folder)?.first().is_none_or(|newest| now.unix_timestamp() - newest.taken_at >= INTERVAL.as_secs().cast_signed());
    if !due {
        return Ok(None);
    }
    take_at(database, folder, now).map(Some)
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
        if let Some(taken_at) = parse(&name) {
            backups.push(Backup { path: entry.path(), taken_at });
        }
    }
    backups.sort_by(|a, b| b.taken_at.cmp(&a.taken_at).then_with(|| b.path.cmp(&a.path)));
    Ok(backups)
}

/// Deletes the backups beyond the newest `recent` and the newest of each of the last `daily` days
/// that have one. Returns how many went.
pub fn prune(folder: &Path, recent: usize, daily: usize) -> Result<usize> {
    let backups = list(folder)?;
    let mut days = BTreeSet::new();
    let mut removed = 0;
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

/// Checks that `path` is a whole Kastalia graph database: SQLite's quick check passes and the file
/// carries the graph's application id.
pub fn verify(path: &Path) -> Result<()> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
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

/// Copies `backup` to `target`, a new database file, as a graph of its own: it is checked first,
/// gets a fresh device id so its edits never share operation ids with the graph it was taken from,
/// and forgets that graph's sharing and sync state. The original graph and the backup stay as they are.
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
    let source = Connection::open_with_flags(backup, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    source.execute("VACUUM INTO ?1", [target.to_string_lossy()])?;
    drop(source);
    let mut copy = Connection::open(target)?;
    let transaction = copy.transaction()?;
    transaction.execute("UPDATE meta SET value = ?1 WHERE key = 'device_id'", params![NodeId::generate().to_string()])?;
    transaction.execute("UPDATE meta SET value = '0' WHERE key = 'counter'", [])?;
    transaction.execute("DELETE FROM sync_state", [])?;
    for table in ["peers", "invites"] {
        let exists: bool =
            transaction
                .query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)", [table], |row| row.get(0))?;
        if exists {
            transaction.execute(&format!("DELETE FROM {table}"), [])?;
        }
    }
    transaction.commit()?;
    Ok(())
}

/* === Private Functions === */

fn take_at(database: &Path, folder: &Path, now: OffsetDateTime) -> Result<Backup> {
    std::fs::create_dir_all(folder)?;
    let stamp =
        now.to_offset(time::UtcOffset::UTC).format(format_description!("[year][month][day]T[hour][minute][second]Z")).map_err(|error| {
            Error::Backup {
                path: folder.display().to_string(),
                reason: error.to_string(),
            }
        })?;
    let mut path = folder.join(format!("{PREFIX}{stamp}{SUFFIX}"));
    let mut copy = 1;
    while path.exists() {
        copy += 1;
        path = folder.join(format!("{PREFIX}{stamp}-{copy}{SUFFIX}"));
    }
    // A Snapshot Is Written Under a Name No Listing Matches, Checked, Then Renamed Into Place.
    let partial = path.with_extension("db.partial");
    let _ = std::fs::remove_file(&partial);
    let source = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    source.busy_timeout(Duration::from_secs(5))?;
    let written = source.execute("VACUUM INTO ?1", [partial.to_string_lossy()]).map_err(Error::from).and_then(|_| verify(&partial));
    drop(source);
    if let Err(error) = written {
        let _ = std::fs::remove_file(&partial);
        return Err(error);
    }
    std::fs::rename(&partial, &path)?;
    Ok(Backup { path, taken_at: now.unix_timestamp() })
}

/// The time a backup's file name records, or `None` for any other file.
fn parse(name: &str) -> Option<i64> {
    let stamp = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    let stamp = stamp.split_once('-').map_or(stamp, |(stamp, copy)| match copy.parse::<u32>() {
        Ok(_) => stamp,
        Err(_) => "",
    });
    let format = format_description!("[year][month][day]T[hour][minute][second]Z");
    let parsed = time::PrimitiveDateTime::parse(stamp, format).ok()?;
    Some(parsed.assume_utc().unix_timestamp())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn names_carry_their_time_and_copies() {
        assert_eq!(parse("graph-20261218T153000Z.db"), Some(1_797_607_800));
        assert_eq!(parse("graph-20261218T153000Z-2.db"), Some(1_797_607_800));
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
