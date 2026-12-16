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
use kastalia_domain::{EditBlock, Graph, NodeId, PropertyKind};
use kastalia_storage::schema::VERSION;
use kastalia_storage::{Cause, Context, Store};

/* === Constants === */

/// Schema versions that only development builds before v0.1.0 wrote, so no build exists to record
/// them. The version 1 fixture migrates through both.
const UNRECORDED: [i64; 2] = [2, 3];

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

/// The live page titled `title`.
fn page(graph: &Graph, title: &str) -> NodeId {
    graph.nodes.iter().find(|(_, node)| node.title == title).map(|(id, _)| *id).unwrap_or_else(|| panic!("no page {title:?}"))
}

fn contents(graph: &Graph, parent: NodeId) -> Vec<&str> {
    graph.node(parent).unwrap().children.iter().map(|child| graph.node(*child).unwrap().content.as_str()).collect()
}

/// Asserts the store holds the graph `fixture_graph` records, by its fixed ids.
fn assert_recorded(store: &Store) {
    let graph = store.graph();
    assert_eq!(graph.node(RUST).unwrap().title, "Rust");
    assert_eq!(graph.node(JOURNAL).unwrap().journal, Some(20_261_212));
    assert_eq!(graph.node(TYPST).unwrap().title, "Typst");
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
    for version in 1..=VERSION {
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
fn the_version_one_fixture_migrates_to_this_version() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute_batch(&std::fs::read_to_string(fixtures().join("v1.sql")).unwrap()).unwrap();
    drop(connection);

    let store = Store::open(&path).unwrap();
    assert_eq!(user_version(&path), VERSION);
    assert_backed_up(directory.path(), 1);
    let graph = store.graph();
    let rust = page(graph, "Rust");
    assert_eq!(contents(graph, rust), vec!["ownership *matters*", "read about [[Typst]] and #gpui"]);
    let ownership = graph.node(rust).unwrap().children[0];
    assert!(graph.node(ownership).unwrap().collapsed);
    assert_eq!(contents(graph, ownership), vec!["borrowing, see `&mut`"]);
    let journal = page(graph, "Dec 12th, 2026");
    assert_eq!(graph.node(journal).unwrap().journal, Some(20_261_212));
    let task = graph.node(journal).unwrap().children[0];
    assert_eq!(graph.node(task).unwrap().properties["scheduled"], property(PropertyKind::Date, "2026-12-14"));
    let properties = &graph.node(rust).unwrap().properties;
    assert_eq!(properties["favorite"], property(PropertyKind::Checkbox, "true"));
    assert_eq!(properties["rating"], property(PropertyKind::Number, "4.5"));
    assert_eq!(properties["summary"], property(PropertyKind::Text, "a systems language"));
    assert_eq!(store.referencing("rust").unwrap(), vec![task]);
    assert_eq!(store.referencing("gpui").unwrap().len(), 1);
    drop(store);
    assert_writable(&path, task);
}

#[test]
fn recorded_fixtures_open_migrate_and_stay_writable() {
    let mut opened = 0;
    for version in 1..=VERSION {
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
