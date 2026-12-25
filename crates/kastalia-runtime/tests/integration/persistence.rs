/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Edits go through the Harmos history, undo and redo, and survive closing and reopening the database.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use kastalia_domain::{EditBlock, InsertBlock, MoveBlock};
use kastalia_runtime::{Error, SYNC, UPKEEP, Workspace};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[test]
fn staged_files() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let mut ws = Workspace::open(&path).unwrap();
    let parents = ["A", "B", "C"].map(|title| {
        let page = ws.page(title).unwrap();
        ws.read(|graph| graph.node(page).unwrap().children[0])
    });
    let mut batch = ws.file_batch();
    for parent in parents {
        batch.stage(parent, "clip.mp3", b"audio").unwrap();
    }
    let counts = |ws: &Workspace| ws.read(|g| parents.map(|id| g.node(id).unwrap().children.len()));
    assert_eq!(counts(&ws), [0, 0, 0]);
    batch.retain(|parent| parent != parents[1]);
    batch.commit(&mut ws).unwrap();
    assert_eq!(counts(&ws), [1, 0, 1]);
    assert!(ws.undo().unwrap());
    assert_eq!(counts(&ws), [0, 0, 0]);
    let mut unsaved = ws.file_batch();
    unsaved.stage(parents[0], "clip.mp3", b"audio").unwrap();
    let revision = ws.revision();
    let disk = rusqlite::Connection::open(&path).unwrap();
    disk.execute_batch("CREATE TRIGGER full BEFORE INSERT ON changes BEGIN SELECT RAISE(ABORT, 'disk full'); END").unwrap();
    assert!(unsaved.commit(&mut ws).is_err());
    assert!(!ws.is_saved());
    assert_ne!(ws.revision(), revision);
    assert_eq!(counts(&ws), [1, 0, 0]);
    disk.execute_batch("DROP TRIGGER full").unwrap();
    ws.save_pending().unwrap();
    let mut stale = ws.file_batch();
    stale.stage(parents[0], "old.mp3", b"old").unwrap();
    ws.close().unwrap();
    let mut reopened = Workspace::open(&path).unwrap();
    assert!(matches!(stale.commit(&mut reopened), Err(Error::StaleSession)));
    assert_eq!(counts(&reopened), [1, 0, 0]);
}

#[test]
fn a_write_that_fails_is_stored_with_the_next_one() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let mut workspace = Workspace::open(&path).unwrap();
    let page = workspace.page("Rust").unwrap();
    let first = workspace.read(|graph| graph.node(page).unwrap().children[0]);

    // The Disk Refuses the Next Write, as When It Is Full; the Edit Stands in the Graph All the Same.
    let disk = rusqlite::Connection::open(&path).unwrap();
    disk.execute_batch("CREATE TRIGGER full BEFORE INSERT ON changes BEGIN SELECT RAISE(ABORT, 'disk full'); END").unwrap();
    let refused = workspace.apply(EditBlock {
        block: first,
        content: "ownership".into(),
    });
    assert!(refused.is_err());
    disk.execute_batch("DROP TRIGGER full").unwrap();

    let second = workspace.allocate();
    let order = workspace.read(|graph| graph.order_at(page, 1, None));
    workspace
        .apply(InsertBlock {
            block: second,
            parent: page,
            order,
            content: "borrowing".into(),
        })
        .unwrap();
    let served = workspace.read(kastalia_domain::Graph::clone);
    let ops: Vec<_> =
        workspace.store().changes_since(0).unwrap().iter().filter_map(|change| kastalia_storage::decode_op(&change.op)).collect();
    assert!(ops.iter().any(|op| matches!(op, kastalia_domain::Op::Text(text) if text.node == first)), "the refused edit is logged");
    assert!(ops.iter().any(|op| matches!(op, kastalia_domain::Op::Create(create) if create.id == second)), "so is the next one");
    workspace.close().unwrap();

    let reopened = Workspace::open(&path).unwrap();
    assert_eq!(reopened.read(kastalia_domain::Graph::clone), served, "the refused edit's rows were written with the next one");
    assert_eq!(reopened.read(|graph| graph.node(first).unwrap().content.clone()), "ownership");
    reopened.close().unwrap();
}

#[test]
fn edits_never_wait_for_a_busy_disk() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let mut workspace = Workspace::open(&path).unwrap();
    let page = workspace.page("Rust").unwrap();
    let first = workspace.read(|graph| graph.node(page).unwrap().children[0]);
    workspace.save_in_background().unwrap();

    // Holding the Write Lock Stands in for a Disk That Does Not Answer.
    let disk = rusqlite::Connection::open(&path).unwrap();
    disk.execute_batch("BEGIN IMMEDIATE").unwrap();
    let started = std::time::Instant::now();
    let mut last = first;
    for turn in 0..50 {
        let content = format!("line {turn}");
        workspace.apply(EditBlock { block: last, content }).unwrap();
        let block = workspace.allocate();
        let order = workspace.read(|graph| graph.order_at(page, turn + 1, None));
        let content = String::new();
        workspace.apply(InsertBlock { block, parent: page, order, content }).unwrap();
        last = block;
    }
    assert!(workspace.undo().unwrap(), "undo works on edits the disk has not seen");
    assert!(workspace.redo().unwrap());
    assert!(started.elapsed() < std::time::Duration::from_secs(4), "an edit waited for the disk");
    assert!(!workspace.is_settled());
    let seen: i64 = disk.query_row("SELECT count(*) FROM blocks", [], |row| row.get(0)).unwrap();
    assert_eq!(seen, 1, "nothing is stored yet");

    disk.execute_batch("COMMIT").unwrap();
    let settling = workspace.settling();
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    assert!(runtime.block_on(settling.wait()));
    workspace.collect_saved();
    let (served, times) = (workspace.read(kastalia_domain::Graph::clone), workspace.stamp(page));
    workspace.close().unwrap();

    let reopened = Workspace::open(&path).unwrap();
    assert_eq!(reopened.read(kastalia_domain::Graph::clone), served);
    assert_eq!(reopened.stamp(page), times);
    reopened.close().unwrap();
}

#[test]
fn a_failed_background_write_keeps_every_edit_until_the_disk_takes_them() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let mut workspace = Workspace::open(&path).unwrap();
    let page = workspace.page("Rust").unwrap();
    let first = workspace.read(|graph| graph.node(page).unwrap().children[0]);
    workspace.save_in_background().unwrap();

    let disk = rusqlite::Connection::open(&path).unwrap();
    disk.execute_batch("CREATE TRIGGER full BEFORE INSERT ON changes BEGIN SELECT RAISE(ABORT, 'disk full'); END").unwrap();
    for content in ["ownership", "borrowing"] {
        workspace.apply(EditBlock { block: first, content: content.into() }).unwrap();
    }
    assert!(workspace.save_pending().is_err());
    assert!(!workspace.is_saved());
    assert!(workspace.save_problem().unwrap().contains("disk full"));
    assert!(workspace.is_settled(), "a call from outside must not wait for a disk that refuses");

    disk.execute_batch("DROP TRIGGER full").unwrap();
    workspace.save_pending().unwrap();
    assert!(workspace.is_saved());
    let written: i64 = disk.query_row("SELECT count(*) FROM changes WHERE op='text'", [], |row| row.get(0)).unwrap();
    assert_eq!(written, 2, "both edits are in the log");
    drop(disk);

    // Closing Writes What Still Waits.
    workspace
        .apply(EditBlock {
            block: first,
            content: "lifetimes".into(),
        })
        .unwrap();
    workspace.close().unwrap();
    let reopened = Workspace::open(&path).unwrap();
    assert_eq!(reopened.read(|graph| graph.node(first).unwrap().content.clone()), "lifetimes");
    reopened.close().unwrap();
}

#[test]
fn a_page_loses_the_time_of_a_block_that_left_it() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let mut workspace = Workspace::open(&path).unwrap();
    let [from, to] = ["From", "To"].map(|title| workspace.page(title).unwrap());
    workspace.save_in_background().unwrap();
    let block = workspace.read(|graph| graph.node(from).unwrap().children[0]);
    workspace.apply(EditBlock { block, content: "moves".into() }).unwrap();
    let order = workspace.read(|graph| graph.order_at(to, 0, None));
    workspace.apply(MoveBlock { block, parent: to, order }).unwrap();
    workspace.save_pending().unwrap();
    let times = [from, to].map(|page| workspace.stamp(page));
    workspace.close().unwrap();
    let reopened = Workspace::open(&path).unwrap();
    assert_eq!([from, to].map(|page| reopened.stamp(page)), times);
    reopened.close().unwrap();
}

#[test]
fn a_failed_write_is_reported_unsaved_and_saved_without_another_edit() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let mut workspace = Workspace::open(&path).unwrap();
    let page = workspace.page("Rust").unwrap();
    let first = workspace.read(|graph| graph.node(page).unwrap().children[0]);
    assert!(workspace.is_saved());

    let disk = rusqlite::Connection::open(&path).unwrap();
    disk.execute_batch("CREATE TRIGGER full BEFORE INSERT ON changes BEGIN SELECT RAISE(ABORT, 'disk full'); END").unwrap();
    assert!(
        workspace
            .apply(EditBlock {
                block: first,
                content: "ownership".into()
            })
            .is_err()
    );
    assert!(!workspace.is_saved(), "the edit is only in memory");
    assert!(workspace.save_pending().is_err(), "the disk still refuses");
    assert!(!workspace.is_saved());

    disk.execute_batch("DROP TRIGGER full").unwrap();
    workspace.save_pending().unwrap();
    assert!(workspace.is_saved());
    workspace.save_pending().unwrap();
    workspace.close().unwrap();

    let reopened = Workspace::open(&path).unwrap();
    assert_eq!(reopened.read(|graph| graph.node(first).unwrap().content.clone()), "ownership");
    reopened.close().unwrap();
}

#[test]
fn skipped_moves_persist() {
    for principal in [SYNC, UPKEEP] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("graph.db");
        let mut workspace = Workspace::open(&path).unwrap();
        let page = workspace.page("Notes").unwrap();
        let parent = workspace.read(|graph| graph.nodes[&page].children[0]);
        let block = workspace.allocate();
        workspace
            .apply(InsertBlock {
                block,
                parent: page,
                order: workspace.read(|graph| graph.order_at(page, 1, None)),
                content: "child".into(),
            })
            .unwrap();
        let order = workspace.read(|graph| graph.order_at(parent, 0, Some(block)));
        workspace.apply_as(principal, MoveBlock { block, parent, order }).unwrap();
        assert!(!workspace.undo_as(principal).unwrap());
        let live = workspace.read(kastalia_domain::Graph::clone);
        workspace.close().unwrap();

        let reopened = Workspace::open(&path).unwrap();
        assert_eq!(reopened.read(kastalia_domain::Graph::clone), live, "{principal}");
        assert_eq!(live.nodes[&page].children, [parent]);
        assert_eq!(live.nodes[&parent].children, [block]);
        reopened.close().unwrap();
    }
}

#[test]
fn edits_undo_redo_and_persist_across_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");

    let mut workspace = Workspace::open(&path).unwrap();
    let page = workspace.page("Rust").unwrap();
    let first = workspace.read(|graph| graph.node(page).unwrap().children[0]);
    workspace
        .apply(EditBlock {
            block: first,
            content: "ownership".into(),
        })
        .unwrap();
    let second = workspace.allocate();
    workspace
        .apply(InsertBlock {
            block: second,
            parent: page,
            order: workspace.read(|graph| graph.order_at(page, 1, None)),
            content: "borrowing".into(),
        })
        .unwrap();

    // Indent, Then Undo and Redo It
    workspace
        .apply(MoveBlock {
            block: second,
            parent: first,
            order: workspace.read(|graph| graph.order_at(first, 0, Some(second))),
        })
        .unwrap();
    assert_eq!(workspace.read(|graph| graph.visible(page)), vec![(first, 0), (second, 1)]);
    assert!(workspace.undo().unwrap());
    assert_eq!(workspace.read(|graph| graph.visible(page)), vec![(first, 0), (second, 0)]);
    assert!(workspace.redo().unwrap());
    assert_eq!(workspace.read(|graph| graph.visible(page)), vec![(first, 0), (second, 1)]);

    // Refusals Leave the Graph Untouched
    let refused = workspace.apply(MoveBlock {
        block: first,
        parent: second,
        order: workspace.read(|graph| graph.order_at(second, 0, Some(first))),
    });
    assert!(matches!(refused, Err(Error::Refused(_))));

    // Every Commit, Undo and Redo Lands in the Change Log
    let log = workspace.store().changes_since(0).unwrap();
    let causes: Vec<&str> = log.iter().map(|record| record.cause.as_str()).collect();
    assert_eq!(causes, ["edit", "edit", "edit", "edit", "edit", "undo", "redo"]);
    assert_eq!(log[3].edit, "insert_block");
    assert_eq!(log[0].batch, log[1].batch, "a page and its first block are one commit");
    assert!(format!("{:?}", log[5].op).contains("Place"), "undo logs a forward place");

    // Reopen: the Graph Persists, the Undo History Belongs to the Closed Session
    let expected = workspace.read(kastalia_domain::Graph::clone);
    workspace.close().unwrap();
    let reopened = Workspace::open(&path).unwrap();
    assert!(reopened.read(|graph| *graph == expected));
    assert!(!reopened.reversals().unwrap().undoable);
    reopened.close().unwrap();
}

#[test]
fn storage_status_reports_the_database_and_its_files() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let workspace = Workspace::open(&path).unwrap();
    let status = workspace.storage_status().unwrap();
    let formats: Vec<_> = status.iter().map(|layout| layout.format.id.to_string()).collect();
    assert_eq!(formats, ["kastalia.graph", "kastalia.blobs"]);
    assert!(status.iter().all(|layout| layout.outcome == harmos_runtime::storage::OpenOutcome::Current));
    assert!(status[0].to_string().starts_with("kastalia.graph layout 7 (upgrades from 3), current, sha256:"), "{}", status[0]);
}

#[test]
fn graph_task_statuses_persist_across_reopen_and_undo() {
    use kastalia_domain::task::{Workflow, set_workflow};
    // A Page Already Titled Task Statuses Keeps Its Title; the Statuses Page Takes the Next One.
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");

    let mut workspace = Workspace::open(&path).unwrap();
    workspace.page("Task Statuses").unwrap();
    let edit = workspace.read(|graph| set_workflow(graph, &Workflow::parse("Todo, Waiting, Doing, Done")));
    workspace.apply(edit).unwrap();
    assert_eq!(workspace.read(|graph| graph.workflow().states[1].key.clone()), "waiting");
    assert!(workspace.read(|graph| graph.find_titled("Task Statuses 2")).is_some());
    workspace.save_pending().unwrap();
    workspace.close().unwrap();

    let mut reopened = Workspace::open(&path).unwrap();
    assert_eq!(reopened.read(|graph| graph.workflow().states[1].key.clone()), "waiting");
    let edit = reopened.read(|graph| set_workflow(graph, &Workflow::default()));
    reopened.apply(edit).unwrap();
    assert_eq!(reopened.read(|graph| graph.workflow()), Workflow::default());
    assert!(reopened.undo().unwrap());
    assert_eq!(reopened.read(|graph| graph.workflow().states.len()), 4);
    assert_eq!(reopened.read(|graph| graph.workflow().states[1].key.clone()), "waiting");
    reopened.close().unwrap();
}
