/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Golden fixture databases, one per schema version a build ever wrote, checked into
// `tests/fixtures`. Each one must open in this build, migrate when it is older, and read back the
// same graph. The files are never edited once recorded: `SHA256SUMS` pins their bytes.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

// Third Party Imports
use sha2::{Digest, Sha256};

// Local Imports
use super::fixture_graph::{BORROWING, CODE, CONTENTS, DELETED, FILE, JOURNAL, LINKS, MATH, OWNERSHIP, RUST, TASK, TYPST, property, write};
use kastalia_domain::merge::{Field, Hlc};
use kastalia_domain::{EditBlock, NodeId, Op, PropertyKind, SetText};
use kastalia_storage::schema::{MINIMUM, VERSION};
use kastalia_storage::{Cause, Context, Store};

/* === Constants === */

/// Schema versions this build upgrades that only development builds before v0.1.0 wrote, so no
/// build exists to record them. Version 3 is the released version 4 fixture without its file rows.
const UNRECORDED: [i64; 1] = [3];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// The recorded database of `version`, if there is one.
fn database(version: i64) -> Option<PathBuf> {
    Some(fixtures().join(format!("v{version}.db"))).filter(|path| path.exists())
}

/// Copies a fixture into a fresh folder, so opening it never touches the checked-in file.
fn copy(fixture: &Path) -> (tempfile::TempDir, PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    std::fs::copy(fixture, &path).unwrap();
    (directory, path)
}

fn user_version(path: &Path) -> i64 {
    let connection = rusqlite::Connection::open(path).unwrap();
    connection.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap()
}

fn graph_id(path: &Path) -> String {
    let connection = rusqlite::Connection::open(path).unwrap();
    connection.query_row("SELECT value FROM meta WHERE key = 'graph_id'", [], |row| row.get(0)).unwrap()
}

/// Asserts a migration from `found` left the graph as the older build wrote it beside the database.
fn assert_backed_up(directory: &Path, found: i64) {
    let backup = directory.join(format!("graph.v{found}-backup.db.bak"));
    assert_eq!(user_version(&backup), found, "the backup is the graph as the version {found} build left it");
}

/// Asserts the store holds the graph `fixture_graph` records, by its fixed ids.
fn assert_recorded(store: &Store) {
    let graph = store.graph();
    assert_eq!(graph.node(RUST).unwrap().name, "Rust");
    assert_eq!(graph.node(JOURNAL).unwrap().journal, Some(20_261_212));
    assert_eq!(graph.node(TYPST).unwrap().name, "Typst");
    for (id, content) in CONTENTS {
        assert_eq!(graph.node(id).unwrap().content, content);
    }
    assert_eq!(graph.node(RUST).unwrap().children, vec![OWNERSHIP, LINKS, CODE], "siblings keep their order");
    assert_eq!(graph.node(OWNERSHIP).unwrap().children, vec![BORROWING]);
    assert!(graph.node(OWNERSHIP).unwrap().collapsed);
    assert_eq!(graph.node(TYPST).unwrap().children, vec![MATH]);
    assert!(graph.node(DELETED).is_none() && graph.tombstones.contains_key(&DELETED), "a deleted block stays a tombstone");

    let files = &graph.node(BORROWING).unwrap().files;
    assert_eq!(files.len(), 1);
    assert_eq!((files[0].id, files[0].name.as_str(), files[0].size), (FILE, "notes.txt", 4));

    let properties = |id: NodeId| -> BTreeMap<&str, _> {
        graph.node(id).unwrap().properties.iter().map(|(key, value)| (key.as_str(), value.clone())).collect()
    };
    let related = TYPST.to_string();
    let expected = BTreeMap::from([
        ("favorite", property(PropertyKind::Checkbox, "true")),
        ("rating", property(PropertyKind::Number, "4.5")),
        ("related", property(PropertyKind::Node, &related)),
        ("summary", property(PropertyKind::Text, "a systems language")),
        ("tags/learning", property(PropertyKind::Text, "")),
    ]);
    assert_eq!(properties(RUST), expected, "a removed member is gone and a replaced value is the latest");
    let task = properties(TASK);
    assert_eq!(task["status"], property(PropertyKind::Text, "doing"));
    assert_eq!(task["priority"], property(PropertyKind::Text, "a"));
    assert_eq!(task["scheduled"], property(PropertyKind::Date, "2026-12-14"));
    let clocks: Vec<_> = task.iter().filter(|(key, _)| key.starts_with("logbook/")).map(|(_, value)| value.clone()).collect();
    assert_eq!(clocks, vec![property(PropertyKind::Clock, "1797066000000/1797069600000 local")]);

    assert_eq!(store.referencing("typst").unwrap(), vec![LINKS]);
    assert_eq!(store.referencing("gpui").unwrap(), vec![LINKS]);
    assert_eq!(store.referencing("rust").unwrap(), vec![TASK]);
    assert!(store.last_change().unwrap() > 0, "the change log survives");
    assert!(!store.changes_since(0).unwrap().is_empty());
}

/// Writes one more edit, then checks it, and everything before it, survives a reopen.
fn assert_writable(path: &Path, block: NodeId) {
    let mut store = Store::open(path).unwrap();
    let mut graph = store.graph().clone();
    let edit: kastalia_domain::Edit = EditBlock {
        block,
        content: "edited by this build".into(),
    }
    .into();
    edit.commit_to(&mut graph).unwrap();
    let ops = edit.ops();
    let context = Context {
        actor: "local",
        cause: Cause::Edit,
        edit: edit.name(),
        ops: &ops,
        remote: None,
        whole: false,
    };
    store.sync(&graph, context).unwrap();
    drop(store);
    let reopened = Store::open(path).unwrap();
    assert_eq!(reopened.graph(), &graph);
    drop(reopened);
    Store::open_read_only(path).unwrap();
}

fn sha256(path: &Path) -> String {
    let digest = Sha256::digest(std::fs::read(path).unwrap());
    digest.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

/* === Tests === */

#[test]
fn every_schema_version_has_a_fixture() {
    for version in MINIMUM..=VERSION {
        if UNRECORDED.contains(&version) {
            continue;
        }
        let sql = fixtures().join(format!("v{version}.sql"));
        assert!(
            database(version).is_some() || sql.exists(),
            "schema version {version} has no fixture: record one with a released build (see tests/fixtures/README.md)"
        );
    }
}

#[test]
fn fixtures_match_their_recorded_checksums() {
    let sums = std::fs::read_to_string(fixtures().join("SHA256SUMS")).unwrap();
    let pinned: BTreeMap<&str, &str> = sums.lines().filter_map(|line| line.split_once("  ").map(|(hash, name)| (name, hash))).collect();
    let mut found = Vec::new();
    for entry in std::fs::read_dir(fixtures()).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        if name == "SHA256SUMS" || name == "README.md" {
            continue;
        }
        let hash = pinned.get(name.as_str()).unwrap_or_else(|| panic!("{name} is not pinned in SHA256SUMS"));
        assert_eq!(&sha256(&path), hash, "{name} changed; recorded fixtures are never edited");
        found.push(name);
    }
    assert_eq!(found.len(), pinned.len(), "SHA256SUMS names a fixture that is gone");
}

#[test]
fn recorded_fixtures_open_migrate_and_stay_writable() {
    let mut opened = 0;
    for version in MINIMUM..=VERSION {
        let Some(fixture) = database(version) else { continue };
        let (directory, path) = copy(&fixture);
        let graph = graph_id(&path);
        let store = Store::open(&path).unwrap();
        assert_recorded(&store);
        drop(store);
        assert_eq!(user_version(&path), VERSION, "version {version} migrates to {VERSION}");
        assert_eq!(graph_id(&path), graph, "the graph keeps its id");
        if version < VERSION {
            assert_backed_up(directory.path(), version);
        }
        assert_writable(&path, TASK);
        opened += 1;
    }
    assert!(opened > 0, "no recorded fixture");
}

/// Records the fixture of this build's schema version. Run it from a released build only:
/// `KASTALIA_RECORD_FIXTURE=1 cargo test -p kastalia-storage --test integration record_fixture -- --ignored`.
#[test]
#[ignore = "records a new fixture"]
fn record_fixture() {
    if std::env::var_os("KASTALIA_RECORD_FIXTURE").is_none() {
        return;
    }
    let path = fixtures().join(format!("v{VERSION}.db"));
    assert!(!path.exists(), "{} is recorded already; fixtures are never edited", path.display());
    write(&path);
}

#[test]
fn migration_recovers_unlogged_rows_and_missing_log_entries() {
    for erase in ["DELETE FROM changes", "DELETE FROM changes WHERE op IN ('create','file','value')"] {
        let (_dir, path) = copy(&database(6).unwrap());
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(erase).unwrap();
        drop(db);
        let store = Store::open(&path).unwrap();
        assert_recorded(&store);
        assert_eq!(store.graph(), &store.merge().projection().graph);
        assert!(!store.unsent(1, 100).unwrap().is_empty());
        drop(store);
        assert_writable(&path, TASK);
    }
}

#[test]
fn pre_log_dates_and_surviving_writes() {
    let (_dir, path) = copy(&database(6).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    let created = 1_500_000_000_000_i64;
    let updated = created + 200;
    for id in [OWNERSHIP, BORROWING, CODE, TYPST] {
        assert_eq!(db.execute("DELETE FROM changes WHERE node=?1 AND op='create'", [id.to_string()]).unwrap(), 1);
        db.execute("UPDATE nodes SET created_at=?2,updated_at=?3 WHERE id=?1", rusqlite::params![id.to_string(), created, updated])
            .unwrap();
    }
    // A surviving logged edit is newer than the stale materialized text.
    db.execute("UPDATE blocks SET content='old text' WHERE id=?1", [OWNERSHIP.to_string()]).unwrap();
    // The attachment predates logging. The other block still has its actual text and fold.
    db.execute("DELETE FROM changes WHERE op='file'", []).unwrap();
    let fold: i64 = db.query_row("SELECT hlc FROM changes WHERE node=?1 AND op='fold'", [OWNERSHIP.to_string()], |r| r.get(0)).unwrap();
    let logged: i64 =
        db.query_row("SELECT hlc >> 16 FROM changes WHERE node=?1 AND op='create'", [LINKS.to_string()], |r| r.get(0)).unwrap();
    db.execute("UPDATE nodes SET created_at=?1 WHERE id=?2", rusqlite::params![logged - 2, LINKS.to_string()]).unwrap();
    drop(db);

    for _ in 0..2 {
        let store = Store::open(&path).unwrap();
        assert_recorded(&store);
        let view = store.merge().projection();
        assert_eq!(&view.graph, store.graph());
        for id in [OWNERSHIP, BORROWING, CODE, TYPST] {
            assert_eq!(store.stamp(id).created_at, created);
            assert_eq!(store.stamp(id), view.stamps[&id]);
        }
        assert_eq!(store.stamp(BORROWING).updated_at, updated);
        assert_eq!(store.stamp(CODE).updated_at, updated);
        assert_eq!(store.stamp(OWNERSHIP).updated_at, fold >> 16);
        assert_eq!(store.merge().ledger()[&Field::Fold(OWNERSHIP)].hlc.packed(), fold);
        assert_eq!(store.stamp(TYPST).updated_at, store.stamp(MATH).updated_at);
        assert_eq!(store.stamp(LINKS).created_at, logged);
    }
}

#[test]
fn pre_log_birth_yields_to_an_offline_write_across_independent_upgrades() {
    let (_dir, path) = copy(&database(6).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("DELETE FROM changes WHERE node=?1", [BORROWING.to_string()]).unwrap();
    db.execute("UPDATE nodes SET created_at=1000,updated_at=3000 WHERE id=?1", [BORROWING.to_string()]).unwrap();
    drop(db);
    let (_other, other) = copy(&path);
    let mut a = Store::open(&path).unwrap();
    let mut b = Store::open(&other).unwrap();
    let birth = Field::Birth(BORROWING);
    assert_ne!(a.merge().ledger()[&birth].device, b.merge().ledger()[&birth].device);
    // This predates the attachment and both upgrades, but postdates the original birth.
    let offline = kastalia_storage::Envelope {
        device: NodeId::generate(),
        counter: 1,
        hlc: Hlc::pack(2000, 0).unwrap().packed(),
        at: 2000,
        actor: "local".into(),
        cause: "edit".into(),
        edit: "edit_block".into(),
        batch: 1,
        op: kastalia_storage::store::encode_op(&Op::Text(SetText { node: BORROWING, text: "offline".into() })),
        server_seq: None,
    };
    let receive = |store: &mut Store, rows: &[kastalia_storage::Envelope]| {
        let batch = store.prepare_remote(None, rows, kastalia_storage::store::now()).unwrap();
        let graph = store.merge().projection().graph;
        store.persist(&graph, &batch).unwrap();
    };
    receive(&mut a, &[offline]);
    assert_eq!(a.merge().row(BORROWING).unwrap().0.content, "offline");
    receive(&mut b, &a.unsent(1, 1000).unwrap());
    receive(&mut a, &b.unsent(1, 1000).unwrap());
    drop((a, b));
    let a = Store::open(&path).unwrap();
    let b = Store::open(&other).unwrap();
    assert_eq!(a.graph(), b.graph());
    assert_eq!(a.merge().ledger(), b.merge().ledger());
    assert_eq!(a.graph().node(BORROWING).unwrap().content, "offline");
    assert_eq!(a.graph().node(BORROWING).unwrap().files[0].id, FILE);
    assert_eq!(a.stamp(BORROWING), b.stamp(BORROWING));
    assert_eq!(a.stamp(BORROWING).created_at, 1000);
    assert_eq!(a.stamp(BORROWING).updated_at, 3000);
}

#[test]
fn invalid_legacy_dates_do_not_exhaust_or_reuse_clocks() {
    for date in [i64::MIN, 0, i64::MAX] {
        let (_dir, path) = copy(&database(6).unwrap());
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute("DELETE FROM changes", []).unwrap();
        db.execute("UPDATE nodes SET created_at=?1,updated_at=?1", [date]).unwrap();
        drop(db);
        let store = Store::open(&path).unwrap();
        assert_recorded(&store);
        let mut stamps = std::collections::BTreeSet::new();
        for row in store.changes_since(0).unwrap() {
            assert!(stamps.insert((row.device, row.hlc)));
            let clock = Hlc::from_packed(row.hlc).unwrap();
            assert_eq!(clock.physical_ms(), 0);
        }
        drop(store);
        assert_writable(&path, TASK);
    }
}

#[test]
fn migration_preserves_legacy_redo() {
    let (_dir, path) = copy(&database(6).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    let device = NodeId::generate();
    // The old create replaced a tombstone. Its parent and text must remain live.
    let delete = kastalia_domain::Op::Delete(kastalia_domain::DeleteNode { node: OWNERSHIP });
    let mut payload = Vec::new();
    prost::Message::encode(&kastalia_storage::store::encode_op(&delete), &mut payload).unwrap();
    db.execute(
        "INSERT INTO changes(device,counter,hlc,at,actor,cause,edit,batch,node,op,payload)
        SELECT ?1,1,max(hlc)+1,0,'local','undo','',1,?2,'delete',?3 FROM changes",
        rusqlite::params![device.to_string(), OWNERSHIP.to_string(), payload],
    )
    .unwrap();
    db.execute(
        "INSERT INTO changes(device,counter,hlc,at,actor,cause,edit,batch,node,op,payload)
        SELECT ?1,2,(SELECT max(hlc)+1 FROM changes),0,'local','redo','',2,node,op,payload FROM changes
        WHERE node=?2 AND op='create' LIMIT 1",
        rusqlite::params![device.to_string(), OWNERSHIP.to_string()],
    )
    .unwrap();
    // Require a correction after the delete, even though the old dates predate it.
    let created: i64 =
        db.query_row("SELECT min(hlc) >> 16 FROM changes WHERE node=?1 AND op='create'", [OWNERSHIP.to_string()], |r| r.get(0)).unwrap();
    db.execute("UPDATE nodes SET created_at=?2, updated_at=?2 WHERE id=?1", rusqlite::params![OWNERSHIP.to_string(), created]).unwrap();
    drop(db);
    let store = Store::open(&path).unwrap();
    assert_eq!(store.stamp(OWNERSHIP).created_at, created);
    assert!(store.merge().ledger()[&Field::Deleted(OWNERSHIP)].hlc.physical_ms() > created);
    assert_recorded(&store);
    assert_eq!(store.graph(), &store.merge().projection().graph);
    let changes = store.changes_since(0).unwrap();
    assert!(
        changes.iter().any(|r| matches!(kastalia_storage::decode_op(&r.op),Some(kastalia_domain::Op::Undelete(op)) if op.node==OWNERSHIP))
    );
}

#[test]
fn snapshot_repairs_are_unique_and_stay_private_when_copied() {
    let (_dir, path) = copy(&database(6).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "DELETE FROM changes WHERE op='file';
        UPDATE changes SET hlc=0,server_seq=0,edit='snapshot';
        INSERT OR REPLACE INTO sync_state VALUES('remote_server','example'),('cursor','1');",
    )
    .unwrap();
    drop(db);
    let (_other, other) = copy(&path);
    let private = |path: &Path| {
        let store = Store::open(path).unwrap();
        assert_recorded(&store);
        assert!(store.unsent(1, 100).unwrap().is_empty());
        let repair = store.changes_since(0).unwrap().into_iter().find(|r| r.edit == "migration").unwrap();
        assert_ne!(repair.device, store.device_id());
        repair.device
    };
    let id = private(&path);
    assert_ne!(id, private(&other));
    let (_copy, copied) = copy(&path);
    assert_eq!(id, private(&copied));
    let mut host = Store::open(&copied).unwrap();
    assert_eq!(host.start_hosting().unwrap(), 0);
}

#[test]
fn migration_keeps_snapshot_private_until_originals_replace_it() {
    let (_host_dir, host_path) = copy(&database(6).unwrap());
    let (_client_dir, client_path) = copy(&database(6).unwrap());
    let db = rusqlite::Connection::open(&client_path).unwrap();
    db.execute("UPDATE changes SET device=?1,hlc=0,server_seq=0,edit='snapshot'", [NodeId::generate().to_string()]).unwrap();
    db.execute_batch("INSERT OR REPLACE INTO sync_state VALUES('remote_server','example'),('cursor',(SELECT max(seq) FROM changes));")
        .unwrap();
    drop(db);
    let mut client = Store::open(&client_path).unwrap();
    assert_recorded(&client);
    assert!(client.unsent(1, 100).unwrap().is_empty());
    assert_eq!(client.cursor(1).unwrap(), 0);
    let mut host = Store::open(&host_path).unwrap();
    host.start_hosting().unwrap();
    let originals = host.sequenced_after(None, 0, 1000).unwrap();
    // Reset a partly received snapshot without exposing provisional rows or
    // forgetting the cut at which the server originals must replace them.
    client.connected(1, "old", host.head(), "editor", "old").unwrap();
    let partial = client.prepare_remote(Some(1), &originals[..1], kastalia_storage::store::now()).unwrap();
    client.persist(&client.merge().projection().graph, &partial).unwrap();
    assert_eq!(client.cursor(1).unwrap(), 1);
    assert!(client.connected(1, "new", host.head(), "editor", "new").unwrap());
    assert_eq!(client.cursor(1).unwrap(), 0);
    assert_eq!(client.unsent(1, 100).unwrap().len(), 1);
    let batch = client.prepare_remote(Some(1), &originals, kastalia_storage::store::now()).unwrap();
    let graph = client.merge().projection().graph;
    client.persist(&graph, &batch).unwrap();
    drop(client);
    let client = Store::open(&client_path).unwrap();
    assert_eq!(client.graph(), host.graph());
    assert_eq!(client.merge().ledger(), host.merge().ledger());
    assert_eq!(client.cursor(1).unwrap(), host.head());
    assert!(client.unsent(1, 100).unwrap().is_empty());
}

#[test]
fn legacy_subtree_boundaries_and_receipts_survive_migration() {
    for host in [true, false] {
        let (_dir, path) = copy(&database(6).unwrap());
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute(
            "UPDATE nodes SET deleted_at=1,deleted_with=?1 WHERE id IN (?1,?2)",
            rusqlite::params![OWNERSHIP.to_string(), BORROWING.to_string()],
        )
        .unwrap();
        db.execute_batch("UPDATE changes SET server_seq=seq WHERE seq<=2;").unwrap();
        if host {
            db.execute_batch("INSERT OR REPLACE INTO sync_state VALUES('role','host');").unwrap();
        } else {
            db.execute_batch(
                "INSERT OR REPLACE INTO sync_state VALUES('remote_server','example'),('cursor','2'),('remote_role','editor');",
            )
            .unwrap();
        }
        drop(db);
        let mut store = Store::open(&path).unwrap();
        let view = store.merge().projection();
        assert_eq!(&view.graph, store.graph());
        assert_eq!(view.deleted_with[&BORROWING], OWNERSHIP, "a hidden child is not independently deleted");
        assert_eq!(view.deleted_with[&DELETED], DELETED);
        assert_eq!(store.sequenced_after((!store.is_hosting()).then_some(1), 0, 2).unwrap().len(), 2);
        if host {
            let head = store.start_hosting().unwrap();
            assert_eq!(head, store.last_change().unwrap());
            assert_eq!(head, store.start_hosting().unwrap());
        } else {
            assert_eq!(store.cursor(1).unwrap(), 2);
            assert_eq!(store.link_role(1).unwrap(), "editor");
            let links = store.reconcile_links(&[("other", "a"), ("example", "b")]).unwrap();
            assert_eq!(links[1], 1);
            assert_eq!(store.cursor(links[0]).unwrap(), 0);
            let order = store.reconcile_links(&[("example", "c"), ("example", "b"), ("other", "a")]).unwrap();
            assert_eq!(order[1..], [1, links[0]]);
            assert_eq!(store.cursor(order[0]).unwrap(), 0);
            assert_eq!(store.cursor(order[1]).unwrap(), 2);
            assert_eq!(store.unsent(1, 1000).unwrap().len() as i64, store.last_change().unwrap() - 2);
        }
        drop(store);
        assert_eq!(Store::open(&path).unwrap().graph(), &view.graph);
    }
}

#[test]
fn restored_host_numbers_its_own_receipts_from_one() {
    let (dir, path) = copy(&database(7).unwrap());
    let mut host = Store::open(&path).unwrap();
    let count = host.start_hosting().unwrap();
    assert!(count > 0);
    drop(host);

    let target = dir.path().join("restored.db");
    kastalia_storage::backup::restore_copy(&path, &target).unwrap();
    let mut restored = Store::open(&target).unwrap();
    assert!(!restored.is_hosting());
    assert_eq!(restored.start_hosting().unwrap(), count);
    assert_eq!(restored.sequenced_after(None, 0, 1).unwrap()[0].server_seq, Some(1));
}

#[test]
fn missing_materialized_nodes_are_recovered_from_originals() {
    let (_dir, path) = copy(&database(6).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    db.execute("DELETE FROM nodes WHERE id=?1", [BORROWING.to_string()]).unwrap();
    drop(db);
    let store = Store::open(&path).unwrap();
    assert_recorded(&store);
    assert_eq!(store.graph(), &store.merge().projection().graph);
}
