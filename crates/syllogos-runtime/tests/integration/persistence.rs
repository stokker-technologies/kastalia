/* ***
 *
 * syllogos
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
use syllogos_domain::{EditBlock, InsertBlock, MoveBlock};
use syllogos_runtime::{Error, Workspace};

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
fn edits_undo_redo_and_persist_across_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");

    let mut workspace = Workspace::open(&path).unwrap();
    let page = workspace.page("Rust").unwrap();
    let first = workspace.graph().node(page).unwrap().children[0];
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
            index: 1,
            content: "borrowing".into(),
        })
        .unwrap();

    // Indent, Then Undo and Redo It
    workspace.apply(MoveBlock { block: second, parent: first, index: 0 }).unwrap();
    assert_eq!(workspace.graph().visible(page), vec![(first, 0), (second, 1)]);
    assert!(workspace.undo().unwrap());
    assert_eq!(workspace.graph().visible(page), vec![(first, 0), (second, 0)]);
    assert!(workspace.redo().unwrap());
    assert_eq!(workspace.graph().visible(page), vec![(first, 0), (second, 1)]);

    // Refusals Leave the Graph Untouched
    let refused = workspace.apply(MoveBlock { block: first, parent: second, index: 0 });
    assert!(matches!(refused, Err(Error::Refused(_))));

    // Every Commit, Undo and Redo Lands in the Change Log
    let log = workspace.store().changes_since(0).unwrap();
    let causes: Vec<i32> = log.iter().map(|record| record.change.cause).collect();
    assert_eq!(causes.len(), 6);
    assert_eq!(log[2].change.edit, "insert_block");

    // Reopen: the Graph Persists, the Undo History Belongs to the Closed Session
    let expected = workspace.graph().clone();
    workspace.close().unwrap();
    let reopened = Workspace::open(&path).unwrap();
    assert_eq!(reopened.graph(), &expected);
    assert!(!reopened.reversals().unwrap().undoable);
    reopened.close().unwrap();
}
