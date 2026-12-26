/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The graph database as a Harmos storage layout. `storage.lock` beside the crate pins the schema
// fingerprint of every released version, so a schema change without a version bump and a migration
// fails here, and a fixture upgraded from an older version must match a fresh database.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};
use std::sync::Arc;

// Third Party Imports
use harmos_storage::conformance::formats::{self, LayoutConformance, StorageConformance};
use harmos_storage::{IncompatibleReason, OpenOutcome, StorageLayout};

// Local Imports
use kastalia_storage::schema::{APPLICATION_ID, VERSION};
use kastalia_storage::{Error, Store};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn crate_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_owned()
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(future)
}

/// A version 3 database, the released version 4 fixture without its file rows, in a folder that
/// lives as long as it does.
fn version_three() -> (tempfile::TempDir, PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    std::fs::copy(crate_root().join("tests/fixtures/v4.db"), &path).unwrap();
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute_batch("DROP TABLE files; PRAGMA user_version = 3;").unwrap();
    (directory, path)
}

fn refusal(error: Error) -> IncompatibleReason {
    match error {
        Error::Incompatible(refusal) => refusal.reason,
        error => panic!("expected an incompatible layout, got {error}"),
    }
}

/* === Tests === */

#[test]
fn released_layouts_match_the_storage_lock() {
    let fresh = Store::open_in_memory().unwrap().layout().unwrap();
    let (_directory, path) = version_three();
    let upgraded = Store::open(&path).unwrap().layout().unwrap();
    let conformance = StorageConformance {
        lock: crate_root().join("storage.lock"),
        layouts: vec![LayoutConformance {
            fresh: Arc::new(fresh),
            upgraded: vec![Arc::new(upgraded)],
        }],
        histories: Vec::new(),
        objects: None,
    };
    let report = block_on(formats::check(conformance)).unwrap();
    assert!(report.is_clean(), "{report}");
}

#[test]
fn opening_reports_current_and_upgraded_roots() {
    let fresh = Store::open_in_memory().unwrap().layout().unwrap();
    assert_eq!(fresh.open_outcome(), OpenOutcome::Current);
    let (_directory, path) = version_three();
    let upgraded = Store::open(&path).unwrap().layout().unwrap();
    let to = u32::try_from(VERSION).unwrap();
    assert!(matches!(upgraded.open_outcome(), OpenOutcome::Upgraded { from, to: reached } if from.get() == 3 && reached.get() == to));
    let reopened = Store::open(&path).unwrap().layout().unwrap();
    assert_eq!(reopened.open_outcome(), OpenOutcome::Current, "an upgraded root opens as current");
    assert_eq!(reopened.fingerprint(), fresh.fingerprint());
}

#[test]
fn the_released_version_four_fixture_upgrades_to_a_fresh_root() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    std::fs::copy(crate_root().join("tests/fixtures/v4.db"), &path).unwrap();
    let upgraded = Store::open(&path).unwrap().layout().unwrap();
    assert!(matches!(upgraded.open_outcome(), OpenOutcome::Upgraded { from, .. } if from.get() == 4));
    assert_eq!(upgraded.fingerprint(), Store::open_in_memory().unwrap().layout().unwrap().fingerprint());
    let connection = rusqlite::Connection::open(&path).unwrap();
    let tables: i64 =
        connection.query_row("SELECT count(*) FROM sqlite_master WHERE name IN ('peers', 'invites')", [], |row| row.get(0)).unwrap();
    assert_eq!(tables, 0, "version 5 drops the peer sharing tables");
}

#[test]
fn newer_and_foreign_databases_are_refused_untouched() {
    let directory = tempfile::tempdir().unwrap();
    let newer = directory.path().join("newer.db");
    let connection = rusqlite::Connection::open(&newer).unwrap();
    connection.execute_batch("CREATE TABLE later (id TEXT)").unwrap();
    connection.pragma_update(None, "user_version", VERSION + 1).unwrap();
    connection.pragma_update(None, "application_id", APPLICATION_ID).unwrap();
    drop(connection);
    let before = std::fs::read(&newer).unwrap();
    assert_eq!(refusal(Store::open(&newer).err().unwrap()), IncompatibleReason::Newer);
    assert_eq!(refusal(Store::open_read_only(&newer).err().unwrap()), IncompatibleReason::Newer);
    assert_eq!(std::fs::read(&newer).unwrap(), before, "a refused root is left as it was");

    let foreign = directory.path().join("foreign.db");
    let connection = rusqlite::Connection::open(&foreign).unwrap();
    connection.execute_batch("CREATE TABLE notes (body TEXT)").unwrap();
    drop(connection);
    assert_eq!(refusal(Store::open(&foreign).err().unwrap()), IncompatibleReason::Unrecognized);

    let other = directory.path().join("other.db");
    let connection = rusqlite::Connection::open(&other).unwrap();
    connection.pragma_update(None, "application_id", 0x1234).unwrap();
    connection.pragma_update(None, "user_version", 4).unwrap();
    connection.execute_batch("CREATE TABLE notes (body TEXT)").unwrap();
    drop(connection);
    assert_eq!(refusal(Store::open(&other).err().unwrap()), IncompatibleReason::Unrecognized);
}
