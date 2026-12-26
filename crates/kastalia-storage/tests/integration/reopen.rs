/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A graph written to a database file reads back identically after the store is reopened.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use kastalia_domain::{
    AttachFile, CreatePage, DetachFile, Edit, EditBlock, File, FileId, Graph, InsertBlock, MoveBlock, NodeId, Property, PropertyKind,
    SetProperty,
};
use kastalia_storage::{Cause, Context, Store};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn apply(graph: &mut Graph, edit: impl Into<Edit>) {
    edit.into().commit_to(graph).unwrap();
}

fn outline() -> Graph {
    let mut graph = Graph::default();
    apply(
        &mut graph,
        CreatePage {
            page: NodeId(1),
            title: "Rust".into(),
            journal: None,
            block: NodeId(2),
        },
    );
    apply(
        &mut graph,
        EditBlock {
            block: NodeId(2),
            content: "ownership".into(),
        },
    );
    let order = graph.order_at(NodeId(1), 1, None);
    apply(
        &mut graph,
        InsertBlock {
            block: NodeId(3),
            parent: NodeId(1),
            order,
            content: "borrowing".into(),
        },
    );
    let order = graph.order_at(NodeId(2), 0, None);
    apply(
        &mut graph,
        MoveBlock {
            block: NodeId(3),
            parent: NodeId(2),
            order,
        },
    );
    apply(
        &mut graph,
        CreatePage {
            page: NodeId(4),
            title: "Dec 12th, 2026".into(),
            journal: Some(20_261_212),
            block: NodeId(5),
        },
    );
    apply(
        &mut graph,
        EditBlock {
            block: NodeId(5),
            content: "read about [[Rust]] and #gpui".into(),
        },
    );
    let property = Property {
        kind: PropertyKind::Number,
        value: "3".into(),
    };
    apply(
        &mut graph,
        SetProperty {
            node: NodeId(1),
            key: "rating".into(),
            value: Some(property),
        },
    );
    for (id, name) in [(10, "diagram.png"), (11, "notes.pdf")] {
        let file = File {
            id: FileId(id),
            hash: format!("{id:064x}"),
            name: name.into(),
            mime: "application/octet-stream".into(),
            size: 7,
        };
        apply(&mut graph, AttachFile { node: NodeId(3), file });
    }
    graph
}

/// Writes `graph` to the store with no operations.
fn sync(store: &mut Store, graph: &Graph) {
    let context = Context {
        actor: "test",
        cause: Cause::Edit,
        edit: "outline",
        ops: &[],
        remote: None,
        whole: false,
    };
    store.sync(graph, context).unwrap();
}

/* === Tests === */

#[test]
fn reopened_database_equals_the_synced_graph() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let graph = outline();

    let mut store = Store::open(&path).unwrap();
    sync(&mut store, &graph);
    drop(store);

    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.graph(), &graph);
    assert_eq!(reopened.referencing("rust").unwrap(), vec![NodeId(5)]);
    assert_eq!(reopened.referencing("GPUI").unwrap(), vec![NodeId(5)]);
}

#[test]
fn detached_files_stay_as_tombstoned_rows() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let mut graph = outline();
    let mut store = Store::open(&path).unwrap();
    sync(&mut store, &graph);
    apply(&mut graph, DetachFile { node: NodeId(3), file: FileId(10) });
    sync(&mut store, &graph);
    drop(store);

    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.graph(), &graph, "the detached file does not come back");
    assert_eq!(reopened.graph().node(NodeId(3)).unwrap().files.len(), 1);
    drop(reopened);
    let connection = rusqlite::Connection::open(&path).unwrap();
    let tombstoned: i64 = connection.query_row("SELECT count(*) FROM files WHERE deleted_at IS NOT NULL", [], |row| row.get(0)).unwrap();
    assert_eq!(tombstoned, 1, "the row stays for sync to resolve against");
}

#[test]
fn migrating_keeps_a_backup_of_the_older_version() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let mut store = Store::open(&path).unwrap();
    sync(&mut store, &outline());
    drop(store);
    // Pretend a Version 3 Build Wrote It.
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute_batch(
            "DROP TABLE files; DROP TABLE contributions; DROP TABLE movements; DROP TABLE ledger;
        DROP TABLE sync_acks; DROP TABLE sync_refusals; DROP TABLE deferred; DROP TABLE sync_links; DROP TABLE host_receipts;
        DELETE FROM changes; DROP INDEX changes_version; ALTER TABLE changes DROP COLUMN provisional;
        ALTER TABLE changes ADD COLUMN server_seq INTEGER;
        CREATE INDEX changes_unsent ON changes(seq) WHERE server_seq IS NULL; PRAGMA user_version = 3;",
        )
        .unwrap();
    drop(connection);

    let reopened = Store::open(&path).unwrap();
    assert!(reopened.graph().node(NodeId(3)).unwrap().files.is_empty(), "a version 3 graph has no files");
    let backup = directory.path().join("graph.v3-backup.db.bak");
    let connection = rusqlite::Connection::open(&backup).unwrap();
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
    assert_eq!(version, 3, "the backup is the graph as the older build left it");
}

#[test]
fn a_copied_database_gets_a_device_id_of_its_own() {
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("graph.db");
    let device = Store::open(&original).unwrap().device_id();
    assert_eq!(Store::open(&original).unwrap().device_id(), device, "reopening the same file keeps its device id");

    let copy = directory.path().join("copy.db");
    std::fs::copy(&original, &copy).unwrap();
    let copied = Store::open(&copy).unwrap();
    assert_ne!(copied.device_id(), device, "a copy writes operation ids of its own");
    assert_eq!(copied.graph_id(), Store::open(&original).unwrap().graph_id(), "it is still the same graph");
    let again = copied.device_id();
    drop(copied);
    assert_eq!(Store::open(&copy).unwrap().device_id(), again, "and keeps its new id from then on");
    assert_eq!(Store::open(&original).unwrap().device_id(), device, "the original keeps its own");
}
