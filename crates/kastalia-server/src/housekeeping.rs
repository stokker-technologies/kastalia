/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// What the server keeps for a while after nobody needs it, so an operator can bring it back: the
// folders of removed graphs in `deleted`, and the data of older versions in `old`. Each folder's name
// ends with the moment it was put there, and it is deleted `KEPT` later. Anything else in there, such as
// a folder an operator renamed to keep it, stays.

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};
use std::time::Duration;

// Local Imports
use crate::backup::Target;
use crate::config::Config;
use kastalia_domain::NodeId;

/* === Constants === */

/// Where removed graphs go.
const DELETED: &str = "deleted";

/// Where a server puts the data of a version it cannot carry over.
const OLD: &str = "old";

/// How long both stay.
const KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/* === Type Aliases === */

/// Reads from a folder's name when it was put there; `None` for a name the server did not give.
type PutAt = fn(&str) -> Option<i64>;

/* === Structs === */

/// The bytes in the data folder, by what they are for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Usage {
    pub graphs: u64,
    pub removed: u64,
    pub old: u64,
    pub backups: u64,

    /// Everything else, such as the account database.
    pub other: u64,
}

/* === Public Functions === */

/// Where the folder of the graph `id` goes when it is removed at `now`.
pub(crate) fn removed_folder(data: &Path, id: &str, now: i64) -> PathBuf {
    data.join(DELETED).join(format!("{id}-{now}"))
}

/// Where the data of the older version `version` goes when it is set aside at `now`.
pub(crate) fn old_folder(data: &Path, version: i64, now: i64) -> PathBuf {
    data.join(OLD).join(format!("version-{version}-{now}"))
}

/// Deletes the removed graphs and the older versions' data in `data` that were put there [`KEPT`]
/// before `now`. What cannot be deleted waits for the next time.
pub(crate) fn sweep(data: &Path, now: i64) {
    let kept = i64::try_from(KEPT.as_millis()).unwrap_or(i64::MAX);
    let places: [(&str, PutAt); 2] = [(DELETED, removed_at), (OLD, set_aside_at)];
    for (place, put_at) in places {
        let Ok(entries) = std::fs::read_dir(data.join(place)) else { continue };
        for entry in entries.flatten() {
            // Not a Link: What It Points at Is Not the Server's.
            let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
            let due = entry.file_name().to_str().and_then(put_at).is_some_and(|at| now.saturating_sub(at) >= kept);
            if !is_folder || !due {
                continue;
            }
            let folder = entry.path();
            match std::fs::remove_dir_all(&folder) {
                Ok(()) => tracing::info!(folder = %folder.display(), "deleted what was kept for 30 days"),
                Err(error) => {
                    tracing::warn!(folder = %folder.display(), %error, "cannot delete a folder that ran out of time; trying again later")
                }
            }
        }
    }
}

/// What takes up space in the data folder. `whole` also counts what is not known by name; the app's
/// own server leaves it out, because it shares the folder with the app.
pub(crate) fn usage(config: &Config, whole: bool) -> Usage {
    let backups = match config.backup.as_ref().map(|settings| &settings.target) {
        Some(Target::Folder(folder)) if folder.starts_with(&config.data) => size(folder),
        _ => 0,
    };
    let mut usage = Usage {
        graphs: size(&config.library),
        removed: size(&config.data.join(DELETED)),
        old: size(&config.data.join(OLD)),
        backups,
        other: 0,
    };
    if whole {
        let named = usage.graphs + usage.removed + usage.old + usage.backups;
        usage.other = size(&config.data).saturating_sub(named);
    }
    usage
}

/* === Private Functions === */

/// When the folder `name` of a removed graph was put there.
fn removed_at(name: &str) -> Option<i64> {
    let (id, at) = name.rsplit_once('-')?;
    NodeId::parse(id)?;
    moment(at)
}

/// When the folder `name` of an older version was put there.
fn set_aside_at(name: &str) -> Option<i64> {
    let (version, at) = name.strip_prefix("version-")?.split_once('-')?;
    version.parse::<u32>().ok()?;
    moment(at)
}

/// Unix milliseconds, written as nothing but digits.
fn moment(text: &str) -> Option<i64> {
    text.bytes().all(|byte| byte.is_ascii_digit()).then(|| text.parse().ok()).flatten()
}

/// The bytes of the files in `folder` and below. What cannot be read, or is gone meanwhile, counts
/// nothing, and links are not followed.
fn size(folder: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(folder) else { return 0 };
    let sizes = entries.flatten().map(|entry| match entry.file_type() {
        Ok(kind) if kind.is_dir() => size(&entry.path()),
        Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |file| file.len()),
        _ => 0,
    });
    sizes.sum()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_names_the_server_gave_say_when_they_were_put_there() {
        let id = NodeId::generate().to_string();
        let name = |folder: PathBuf| folder.file_name().unwrap().to_str().unwrap().to_owned();
        assert_eq!(removed_at(&name(removed_folder(Path::new(""), &id, 1_700))), Some(1_700));
        assert_eq!(set_aside_at(&name(old_folder(Path::new(""), 6, 1_700))), Some(1_700));
        for kept in [id.as_str(), "notes-1700", "keep", &format!("{id}-1700-keep"), &format!("{id}-"), &format!("{id}-+17")] {
            assert_eq!(removed_at(kept), None, "{kept}");
        }
        for kept in ["version-6", "version-6-", "version-6-1700-keep", "keep-version-6-1700", "version-six-1700"] {
            assert_eq!(set_aside_at(kept), None, "{kept}");
        }
    }
}
