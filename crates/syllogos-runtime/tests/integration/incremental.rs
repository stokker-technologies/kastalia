/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Incremental edits, undo and redo keep the served graph, the Harmos history and SQLite identical.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use syllogos_domain::{DeleteBlock, EditBlock, InsertBlock, MoveBlock, SetCollapsed};
use syllogos_runtime::Workspace;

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
fn incremental_edits_undo_and_redo_match_history_and_storage() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let mut workspace = Workspace::open(&path).unwrap();
    let page = workspace.page("Outline").unwrap();
    let first = workspace.graph().node(page).unwrap().children[0];
    let second = workspace.allocate();
    let third = workspace.allocate();
    workspace
        .apply(EditBlock {
            block: first,
            content: "one [[Rust]]".into(),
        })
        .unwrap();
    workspace
        .apply(InsertBlock {
            block: second,
            parent: page,
            index: 1,
            content: "two".into(),
        })
        .unwrap();
    workspace
        .apply(InsertBlock {
            block: third,
            parent: page,
            index: 2,
            content: "three".into(),
        })
        .unwrap();
    workspace.apply(MoveBlock { block: third, parent: second, index: 0 }).unwrap();
    workspace.apply(MoveBlock { block: second, parent: first, index: 0 }).unwrap();
    workspace.apply(SetCollapsed { block: first, collapsed: true }).unwrap();
    assert!(workspace.is_consistent().unwrap());

    workspace.apply(DeleteBlock { block: second }).unwrap();
    assert!(workspace.graph().node(third).is_none(), "delete removes the subtree");
    for _ in 0..3 {
        assert!(workspace.undo().unwrap());
        assert!(workspace.is_consistent().unwrap(), "undo keeps the served graph in step");
    }
    assert!(workspace.redo().unwrap());
    assert!(workspace.is_consistent().unwrap(), "redo keeps the served graph in step");
    workspace
        .apply(EditBlock {
            block: third,
            content: "three, edited".into(),
        })
        .unwrap();
    assert!(!workspace.redo().unwrap(), "a new edit clears redo");
    assert!(workspace.is_consistent().unwrap());

    let served = workspace.graph().clone();
    workspace.close().unwrap();
    let reopened = Workspace::open(&path).unwrap();
    assert_eq!(reopened.graph(), &served, "SQLite holds exactly the served graph");
}
