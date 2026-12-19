/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Fixed examples and row persistence contracts for the domain merge planner.

/* === Modules === */

mod convergence;
mod reference;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;

// Third Party Imports
use kastalia_domain::merge::{ClockError, Delta, Field, Hlc, Merge, MergeError, Tree, Version, WINDOW};
use kastalia_domain::namespace::parent_property;
use kastalia_domain::{
    CreateNode, DeleteNode, File, FileId, Kind, NodeId, Op, PlaceNode, Property, SetFile, SetFold, SetText, SetTitle, SetValue,
    UndeleteNode,
};

// Local Imports

/* === Constants === */

const PAGE: NodeId = NodeId(1);
const X: NodeId = NodeId(2);
const Y: NodeId = NodeId(3);
const Z: NodeId = NodeId(4);

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn version(counter: i64) -> Version {
    Version {
        device: NodeId(100),
        counter,
        hlc: Hlc::pack(counter, 0).unwrap(),
    }
}

fn create(id: NodeId, parent: Option<NodeId>) -> Op {
    Op::Create(CreateNode {
        id,
        kind: if parent.is_some() { Kind::Block } else { Kind::Page },
        parent,
        order: if parent.is_some() { "V".into() } else { String::new() },
        title: format!("Page {}", id.0),
        content: String::new(),
        journal: None,
    })
}

fn siblings() -> [(Version, Op); 3] {
    [(version(1), create(PAGE, None)), (version(2), create(X, Some(PAGE))), (version(3), create(Y, Some(PAGE)))]
}

fn place(node: NodeId, parent: NodeId, key: &str) -> Op {
    Op::Place(PlaceNode { node, parent, order: key.into() })
}

fn link(node: NodeId, parent: Option<NodeId>) -> Op {
    Op::Value(SetValue {
        node,
        key: "parent".into(),
        value: parent.map(parent_property),
    })
}

fn text(node: NodeId, value: &str) -> Op {
    Op::Text(SetText { node, text: value.into() })
}

fn file(node: NodeId, name: Option<&str>) -> Op {
    let file = FileId(9);
    Op::File(SetFile {
        node,
        file,
        entry: name.map(|name| File {
            id: file,
            name: name.into(),
            hash: "a".repeat(64),
            size: name.len() as u64,
            mime: "text/plain".into(),
        }),
    })
}

/* === Tests === */

#[test]
fn opposing_moves() {
    let mut merge = Merge::default();
    merge.merge(siblings(), 12).unwrap();
    merge.merge([(version(12), place(Y, X, "C"))], 12).unwrap();
    assert_eq!(merge.projection().graph.nodes[&Y].parent, Some(X));
    let late = merge.merge([(version(10), place(X, Y, "A"))], 12).unwrap();
    assert_eq!(late.replay[&Tree::Outline].visited, 2);
    let view = merge.projection();
    assert_eq!(view.graph.nodes[&X].parent, Some(Y));
    assert_eq!(view.graph.nodes[&Y].parent, Some(PAGE));
    assert_eq!(view.graph.nodes[&Y].order, "V");
    assert_eq!(merge.ledger()[&Field::Place(Y)], version(3));

    let redo = merge.merge([(version(11), place(X, PAGE, "B"))], 12).unwrap();
    assert_eq!(redo.replay[&Tree::Outline].visited, 2);
    assert!(!redo.replay[&Tree::Outline].rebuilt);
    let view = merge.projection();
    assert_eq!(view.graph.nodes[&X].parent, Some(PAGE));
    assert_eq!(view.graph.nodes[&Y].parent, Some(X));
    assert_eq!(view.graph.nodes[&Y].order, "C");
    assert_eq!(merge.ledger()[&Field::Place(Y)], version(12));
}

#[test]
fn namespace_replay() {
    let mut merge = Merge::default();
    merge.merge([(version(12), link(Y, Some(X))), (version(10), link(X, Some(Y)))], 20).unwrap();
    merge.merge([(version(1), create(X, None)), (version(2), create(Y, None))], 20).unwrap();
    let view = merge.projection();
    assert_eq!(view.graph.page_parent(X), Some(Y));
    assert_eq!(view.graph.page_parent(Y), None);
    let mut journal = create(PAGE, None);
    if let Op::Create(c) = &mut journal {
        c.journal = Some(20261219);
    }
    let delta = merge
        .merge(
            [
                (version(11), link(X, None)),
                (version(3), journal),
                (version(13), link(Y, Some(PAGE))),
                (version(14), link(PAGE, Some(X))),
                (version(15), link(Y, Some(Y))),
            ],
            20,
        )
        .unwrap();
    assert!(!delta.replay.contains_key(&Tree::Outline));
    let view = merge.projection();
    assert_eq!(view.graph.page_parent(X), None);
    assert_eq!(view.graph.page_parent(Y), Some(X));
    assert_eq!(view.graph.page_parent(PAGE), None);
    assert_eq!(merge.ledger()[&Field::Value(X, "parent".into(), String::new())], version(11));
    merge.merge([(version(16), Op::Delete(DeleteNode { node: X }))], 20).unwrap();
    assert_eq!(merge.projection().graph.page_parent(Y), None);
    merge.merge([(version(17), Op::Undelete(UndeleteNode { node: X }))], 20).unwrap();
    assert_eq!(merge.projection().graph.page_parent(Y), Some(X));
}

#[test]
fn hidden_descendants() {
    let mut merge = Merge::default();
    merge.merge(siblings(), 20).unwrap();
    merge.merge([(version(5), Op::Delete(DeleteNode { node: X }))], 20).unwrap();
    merge
        .merge(
            [
                (version(6), create(Z, Some(X))),
                (version(7), text(Z, "hidden")),
                (version(8), file(Z, Some("keep"))),
                (version(9), place(Y, X, "V")),
                (version(10), Op::Delete(DeleteNode { node: PAGE })),
                (version(11), create(X, Some(PAGE))),
            ],
            20,
        )
        .unwrap();
    let view = merge.projection();
    assert_eq!(view.deleted_with[&Z], X);
    assert_eq!(view.deleted_with[&Y], X);
    assert_eq!(view.graph.tombstones[&X].children, [Y, Z]);
    assert!(view.graph.nodes.is_empty());
    merge.merge([(version(12), Op::Undelete(UndeleteNode { node: PAGE })), (version(13), place(Y, PAGE, "A"))], 20).unwrap();
    let view = merge.projection();
    assert_eq!(view.graph.nodes[&PAGE].children, [Y]);
    assert_eq!(view.deleted_with[&Z], X);
    merge.merge([(version(14), Op::Undelete(UndeleteNode { node: X })), (version(4), Op::Delete(DeleteNode { node: X }))], 20).unwrap();
    let view = merge.projection();
    assert_eq!(view.graph.nodes[&Z].content, "hidden");
    assert_eq!(view.graph.nodes[&Z].files[0].name, "keep");
    assert_eq!(view.stamps[&PAGE].updated_at, 14);
    assert!(view.deleted_with.is_empty());
}

#[test]
fn earlier_birth() {
    let mut merge = Merge::default();
    merge
        .merge(
            [
                (version(10), create(X, None)),
                (version(12), Op::Title(SetTitle { node: X, title: "renamed".into() })),
                (version(9), text(X, "old")),
                (version(8), Op::Fold(SetFold { node: X, collapsed: true })),
                (version(13), link(X, Some(Y))),
                (version(2), create(Y, None)),
                (version(11), place(X, Z, "C")),
            ],
            20,
        )
        .unwrap();
    assert_eq!(merge.projection().graph.nodes[&X].name, "renamed");
    let delta = merge.merge([(version(6), create(X, Some(PAGE)))], 20).unwrap();
    assert!(delta.conflicting_births.contains(&X));
    assert_eq!(delta.fields[&Field::Title(X)], None);
    assert_eq!(delta.fields[&Field::Value(X, "parent".into(), String::new())], None);
    assert_eq!(merge.projection().waiting[&X].content, "old");
    merge.merge([(version(16), create(Z, None))], 20).unwrap();
    assert_eq!(merge.projection().graph.nodes[&X].parent, Some(Z));
    let delta = merge.merge([(version(5), create(X, Some(Y)))], 20).unwrap();
    assert_eq!(delta.history[&(Tree::Outline, version(6))], None);
    let view = merge.projection();
    assert!(view.graph.nodes[&X].collapsed);
    assert_eq!(view.graph.nodes[&X].parent, Some(Z));
    assert_eq!(view.stamps[&X].created_at, 5);
}

#[test]
fn whole_file() {
    let mut merge = Merge::default();
    merge.merge([(version(22), file(X, None)), (version(25), file(Y, Some("wrong")))], 30).unwrap();
    merge.merge(siblings(), 30).unwrap();
    assert_eq!(merge.projection().graph.nodes[&Y].files[0].name, "wrong");
    merge.merge([(version(10), file(X, Some("original"))), (version(30), file(Y, None))], 30).unwrap();
    assert_eq!(merge.ledger()[&Field::File(FileId(9))], version(22));
    assert_eq!(merge.projection().graph.file_owner(FileId(9)), None);
    merge.merge([(version(23), file(X, Some("new")))], 30).unwrap();
    let view = merge.projection();
    assert_eq!(view.graph.file_owner(FileId(9)), Some(X));
    assert_eq!(view.graph.nodes[&X].files[0].size, 3);
}

#[test]
fn member_tombstones() {
    let mut merge = Merge::default();
    let member = |key: &str, value: Option<&str>| {
        Op::Value(SetValue {
            node: X,
            key: key.into(),
            value: value.map(|v| Property { value: v.into(), ..Property::default() }),
        })
    };
    merge
        .merge(
            [
                (version(10), member("tags/a/b", None)),
                (version(9), member("tags/a/b", Some("before"))),
                (version(11), member("tags/c", Some("c"))),
                (version(12), member("tags/d", Some("d"))),
                (version(13), member("scalar", Some("same"))),
            ],
            20,
        )
        .unwrap();
    merge.merge(siblings(), 20).unwrap();
    let delta = merge.merge([(version(14), member("scalar/", Some("same")))], 20).unwrap();
    assert_eq!(delta.fields[&Field::Value(X, "scalar".into(), String::new())], Some(version(14)));
    assert_eq!(merge.ledger()[&Field::Value(X, "tags".into(), "a/b".into())], version(10));
    let view = merge.projection();
    assert_eq!(view.graph.nodes[&X].properties.keys().map(String::as_str).collect::<Vec<_>>(), ["scalar", "tags/c", "tags/d"]);
}

#[test]
fn clock_admission() {
    let mut merge = Merge::default();
    let future = Version {
        hlc: Hlc::pack(300_001, u16::MAX).unwrap(),
        ..version(2)
    };
    let batch = [(version(1), create(PAGE, None)), (future, text(PAGE, "inapplicable"))];
    assert_eq!(
        merge.merge(batch.clone(), 0),
        Err(MergeError::Clock {
            version: future,
            source: ClockError::Future { offset_ms: 300_001 }
        })
    );
    assert!(merge.ledger().is_empty());
    assert_eq!(merge.clock(), Hlc::default());
    merge.merge(batch.clone(), 1).unwrap();
    assert_eq!(merge.clock(), future.hlc);
    assert_eq!(merge.merge(batch, 0).unwrap(), Delta::default());
    let reused = Version { counter: 3, ..future };
    let delta = merge.merge([(reused, text(PAGE, "also inapplicable"))], 1).unwrap();
    assert!(delta.reused_stamps.contains(&(future.device, future.hlc)));
    assert_eq!(merge.merge([(reused, create(PAGE, None))], 1), Err(MergeError::Conflict(reused)));
    let restored = Merge::restore(future.hlc, 0, [], [], []).unwrap();
    assert_eq!(restored.clock(), future.hlc);
    assert!(matches!(restored.clock().check(0), Err(ClockError::Future { .. })));
}

#[test]
fn beyond_window() {
    let mut merge = Merge::default();
    let mut log = BTreeMap::from(siblings());
    log.insert(version(12), place(Y, X, "B"));
    for n in 13..=13 + WINDOW as i64 {
        log.insert(version(n), place(X, X, "C"));
    }
    merge.merge(log.clone(), 5000).unwrap();
    assert_eq!(merge.window_len(Tree::Outline), WINDOW);
    let old = (version(10), place(X, Y, "A"));
    let delta = merge.merge([old.clone()], 5000).unwrap();
    log.insert(old.0, old.1);
    assert!(delta.replay[&Tree::Outline].rebuilt);
    assert_eq!(delta.replay[&Tree::Outline].visited, merge.history(Tree::Outline).len());
    assert_eq!(merge.window_len(Tree::Outline), WINDOW);
    let (fields, view) = reference::fold(&log);
    assert_eq!(merge.ledger(), &fields);
    assert_eq!(merge.projection(), view);
    assert_eq!(view.graph.nodes[&Y].parent, Some(PAGE));
}

#[test]
fn row_roundtrip() {
    let mut merge = Merge::default();
    let mut fields = BTreeMap::new();
    let mut history = BTreeMap::new();
    let mut ops = BTreeMap::new();
    for batch in [
        vec![(version(5), create(X, Some(PAGE))), (version(12), place(Y, X, "B")), (version(20), text(Z, "waiting"))],
        siblings().to_vec(),
        vec![(version(6), create(NodeId(9), None)), (version(7), link(PAGE, Some(NodeId(9)))), (version(15), file(Y, None))],
    ] {
        let delta = merge.merge(batch, 30).unwrap();
        for v in delta.accepted {
            ops.insert(v, merge.operation(v).unwrap().clone());
        }
        for (key, row) in delta.fields {
            if let Some(v) = row {
                fields.insert(key, v);
            } else {
                fields.remove(&key);
            }
        }
        for (key, row) in delta.history {
            if let Some(movement) = row {
                history.insert(key, movement);
            } else {
                history.remove(&key);
            }
        }
        assert_eq!(merge.ledger(), &fields);
    }
    let mut restored = Merge::restore(merge.clock(), 30, ops.clone(), fields, history).unwrap();
    assert_eq!(merge.projection(), restored.projection());
    assert_eq!(restored.merge(ops.clone(), 30).unwrap(), Delta::default());
    for batch in [
        vec![(version(21), create(Z, Some(X))), (version(22), place(Y, Z, "V"))],
        vec![(version(10), place(X, Y, "A")), (version(13), file(Y, Some("late"))), (version(4), link(NodeId(9), Some(PAGE)))],
    ] {
        ops.extend(batch.clone());
        restored.merge(batch, 30).unwrap();
        let (expected, view) = reference::fold(&ops);
        assert_eq!(restored.ledger(), &expected);
        assert_eq!(restored.projection(), view);
    }
}

#[test]
fn ambiguous_pages() {
    let mut merge = Merge::default();
    let named = |id, title: &str, journal| {
        Op::Create(CreateNode {
            id,
            kind: Kind::Page,
            journal,
            title: title.into(),
            parent: None,
            order: String::new(),
            content: String::new(),
        })
    };
    merge
        .merge(
            [
                (version(1), named(Y, "Title", None)),
                (version(2), named(X, "title", None)),
                (version(3), named(Z, "day", Some(20261219))),
                (version(4), named(PAGE, "day", Some(20261219))),
            ],
            20,
        )
        .unwrap();
    let view = merge.projection();
    assert_eq!(view.graph.pages().len(), 4);
    assert_eq!(view.index().find_page("TITLE"), Some(X));
    assert_eq!(view.journal(20261219), Some(PAGE));
    merge.merge([(version(5), Op::Delete(DeleteNode { node: X })), (version(6), Op::Delete(DeleteNode { node: PAGE }))], 20).unwrap();
    let view = merge.projection();
    assert_eq!(view.index().find_page("TITLE"), Some(Y));
    assert_eq!(view.journal(20261219), Some(Z));
}
