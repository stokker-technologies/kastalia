/* ***
 *
 * syllogos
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
use syllogos_domain::{CreatePage, Edit, EditBlock, Graph, InsertBlock, MoveBlock, NodeId, Property, PropertyKind, SetProperty};
use syllogos_storage::{Cause, Context, Store};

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
    graph
}

/* === Tests === */

#[test]
fn reopened_database_equals_the_synced_graph() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let graph = outline();

    let mut store = Store::open(&path).unwrap();
    store
        .sync(
            &graph,
            Context {
                actor: "test",
                cause: Cause::Edit,
                edit: "outline",
                ops: &[],
            },
        )
        .unwrap();
    drop(store);

    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.graph(), &graph);
    assert_eq!(reopened.referencing("rust").unwrap(), vec![NodeId(5)]);
    assert_eq!(reopened.referencing("GPUI").unwrap(), vec![NodeId(5)]);
}
