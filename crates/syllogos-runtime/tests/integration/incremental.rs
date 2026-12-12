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
use syllogos_domain::{DeleteBlock, EditBlock, InsertBlock, MergeBlock, MoveBlock, NodeId, SetCollapsed, SplitBlock};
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

/// A deterministic xorshift sequence, so a failing history replays exactly.
fn next(state: &mut u64) -> usize {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    (*state % 1_000_003) as usize
}

/* === Tests === */

#[test]
fn incremental_edits_undo_and_redo_match_history_and_storage() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let mut workspace = Workspace::open(&path).unwrap();
    let page = workspace.page("Outline").unwrap();
    let first = workspace.read(|graph| graph.node(page).unwrap().children[0]);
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
            order: workspace.read(|graph| graph.order_at(page, 1, None)),
            content: "two".into(),
        })
        .unwrap();
    workspace
        .apply(InsertBlock {
            block: third,
            parent: page,
            order: workspace.read(|graph| graph.order_at(page, 2, None)),
            content: "three".into(),
        })
        .unwrap();
    workspace
        .apply(MoveBlock {
            block: third,
            parent: second,
            order: workspace.read(|graph| graph.order_at(second, 0, Some(third))),
        })
        .unwrap();
    workspace
        .apply(MoveBlock {
            block: second,
            parent: first,
            order: workspace.read(|graph| graph.order_at(first, 0, Some(second))),
        })
        .unwrap();
    workspace.apply(SetCollapsed { block: first, collapsed: true }).unwrap();
    assert!(workspace.is_consistent().unwrap());

    workspace.apply(DeleteBlock { block: second }).unwrap();
    assert!(workspace.read(|graph| graph.node(third).is_none()), "delete removes the subtree");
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

    let served = workspace.read(syllogos_domain::Graph::clone);
    workspace.close().unwrap();
    let reopened = Workspace::open(&path).unwrap();
    assert!(reopened.read(|graph| *graph == served), "SQLite holds exactly the served graph");
}

#[test]
fn a_long_random_history_of_edits_undos_and_redos_stays_consistent() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let mut workspace = Workspace::open(&path).unwrap();
    let page = workspace.page("Random").unwrap();
    let mut state = 0x5EED_u64;
    for step in 0..400_u32 {
        let blocks: Vec<NodeId> = workspace.read(|graph| graph.subtree(page).into_iter().skip(1).collect());
        let pick = |state: &mut u64, from: &[NodeId]| from[next(state) % from.len()];
        let result = match next(&mut state) % 10 {
            0 | 1 => {
                let parent = if blocks.is_empty() { page } else { pick(&mut state, &blocks) };
                let len = workspace.read(|graph| graph.node(parent).unwrap().children.len());
                let block = workspace.allocate();
                let order = workspace.read(|graph| graph.order_at(parent, next(&mut state) % (len + 1), None));
                workspace
                    .apply(InsertBlock {
                        block,
                        parent,
                        order,
                        content: format!("block {step}"),
                    })
                    .map(|()| true)
            }
            2 if !blocks.is_empty() => {
                let block = pick(&mut state, &blocks);
                workspace.apply(EditBlock { block, content: format!("edit {step}") }).map(|()| true)
            }
            3 if !blocks.is_empty() => {
                let block = pick(&mut state, &blocks);
                let mut parents: Vec<NodeId> =
                    blocks.iter().copied().filter(|other| !workspace.read(|graph| graph.is_within(*other, block))).collect();
                parents.push(page);
                let parent = pick(&mut state, &parents);
                let len = workspace.read(|graph| graph.node(parent).unwrap().children.len());
                let order = workspace.read(|graph| graph.order_at(parent, next(&mut state) % (len + 1), Some(block)));
                workspace.apply(MoveBlock { block, parent, order }).map(|()| true)
            }
            4 if blocks.len() > 2 => workspace.apply(DeleteBlock { block: pick(&mut state, &blocks) }).map(|()| true),
            5 if !blocks.is_empty() => {
                let block = pick(&mut state, &blocks);
                workspace
                    .apply(SetCollapsed {
                        block,
                        collapsed: next(&mut state).is_multiple_of(2),
                    })
                    .map(|()| true)
            }
            6 if !blocks.is_empty() => {
                let block = pick(&mut state, &blocks);
                let (parent, index) = workspace.read(|graph| graph.position(block).unwrap());
                let next = workspace.allocate();
                let order = workspace.read(|graph| graph.order_at(parent, index + 1, None));
                let split = SplitBlock {
                    block,
                    head: format!("head {step}"),
                    next,
                    parent,
                    order,
                    tail: format!("tail {step}"),
                };
                workspace.apply(split).map(|()| true)
            }
            7 if blocks.len() > 1 => {
                let block = pick(&mut state, &blocks);
                let into = pick(&mut state, &blocks);
                let refused = into == block || !workspace.read(|graph| graph.node(block).unwrap().children.is_empty());
                match workspace.apply(MergeBlock {
                    block,
                    into,
                    content: format!("merged {step}"),
                }) {
                    Err(syllogos_runtime::Error::Refused(_)) if refused => Ok(false),
                    other => other.map(|()| true),
                }
            }
            8 => workspace.undo(),
            _ => workspace.redo(),
        };
        result.unwrap();
        if step.is_multiple_of(25) {
            assert!(workspace.is_consistent().unwrap(), "step {step}: the served graph matches the history");
        }
    }
    assert!(workspace.is_consistent().unwrap());
    let served = workspace.read(syllogos_domain::Graph::clone);
    workspace.close().unwrap();
    let reopened = Workspace::open(&path).unwrap();
    assert!(reopened.read(|graph| *graph == served), "SQLite holds exactly the served graph");
}
