/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The graph every golden fixture database holds, and the writer that records it the way the app
// does: one edit at a time, each logged with its operations. A released build runs `write` to make
// `tests/fixtures/v<version>.db`; `fixtures.rs` then checks every later build still reads it.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::Path;

// Third Party Imports

// Local Imports
use kastalia_domain::{
    AttachFile, CreatePage, DeleteBlock, Edit, EditBlock, File, FileId, Graph, InsertBlock, NodeId, Property, PropertyKind, SetCollapsed,
    SetProperty,
};
use kastalia_storage::{Cause, Context, Store};

/* === Constants === */

/// The high bits every fixture id shares: a UUIDv7 minted on 2026-12-12, so `created_at` is stable.
const BASE: u128 = 0x019b_1f2e_7c4a_7000_8000_0000_0000_0000;

/// The page "Rust".
pub const RUST: NodeId = id(0x01);
/// Its first block, which is collapsed and holds `BORROWING`.
pub const OWNERSHIP: NodeId = id(0x02);
/// A block nested under `OWNERSHIP`, with an attached file.
pub const BORROWING: NodeId = id(0x03);
/// Rust's second top-level block, with a link and a tag.
pub const LINKS: NodeId = id(0x04);
/// Rust's third top-level block: a fenced code block.
pub const CODE: NodeId = id(0x05);
/// A block that was inserted and then deleted, so it is a tombstone.
pub const DELETED: NodeId = id(0x06);
/// The journal page of 2026-12-12.
pub const JOURNAL: NodeId = id(0x10);
/// The journal's task block.
pub const TASK: NodeId = id(0x11);
/// The page "Typst", referenced from Rust and holding math.
pub const TYPST: NodeId = id(0x20);
/// Typst's block with inline and display math.
pub const MATH: NodeId = id(0x21);
/// The file attached to `BORROWING`.
pub const FILE: FileId = FileId(BASE | 0x30);

/// The text of each block that stays live.
pub const CONTENTS: [(NodeId, &str); 6] = [
    (OWNERSHIP, "ownership *matters*"),
    (BORROWING, "borrowing, see `&mut`"),
    (LINKS, "read about [[Typst]] and #gpui"),
    (CODE, "```rust\nfn main() {}\n```"),
    (TASK, "read the [[Rust]] book"),
    (MATH, "inline $x^2$ and display $ sum_(i=1)^n i $"),
];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Writes the fixture graph to a new database at `path`, one logged edit at a time.
pub fn write(path: &Path) {
    let mut store = Store::open(path).unwrap();
    let mut graph = Graph::default();
    for edit in edits() {
        let ops = edit.ops();
        edit.commit_to(&mut graph).unwrap();
        let context = Context {
            actor: "local",
            cause: Cause::Edit,
            edit: edit.name(),
            ops: &ops,
            remote: None,
            whole: false,
        };
        store.sync(&graph, context).unwrap();
    }
}

/// A property of `kind` holding `value`.
pub fn property(kind: PropertyKind, value: &str) -> Property {
    Property { kind, value: value.into() }
}

/* === Private Functions === */

const fn id(low: u128) -> NodeId {
    NodeId(BASE | low)
}

/// Every edit that builds the fixture, in order. Edits that need an order key read it from a
/// scratch graph that the list is applied to as it grows.
fn edits() -> Vec<Edit> {
    let mut scratch = Graph::default();
    let mut edits: Vec<Edit> = Vec::new();
    let mut push = |scratch: &mut Graph, edit: Edit| {
        edit.commit_to(scratch).unwrap();
        edits.push(edit);
    };
    let set = |node: NodeId, key: &str, value: Property| SetProperty {
        node,
        key: key.into(),
        value: Some(value),
    };

    push(
        &mut scratch,
        CreatePage {
            page: RUST,
            title: "Rust".into(),
            journal: None,
            block: OWNERSHIP,
        }
        .into(),
    );
    push(
        &mut scratch,
        EditBlock {
            block: OWNERSHIP,
            content: CONTENTS[0].1.into(),
        }
        .into(),
    );
    let order = scratch.order_at(OWNERSHIP, 0, None);
    push(
        &mut scratch,
        InsertBlock {
            block: BORROWING,
            parent: OWNERSHIP,
            order,
            content: CONTENTS[1].1.into(),
        }
        .into(),
    );
    for (block, content) in [(LINKS, CONTENTS[2].1), (CODE, CONTENTS[3].1), (DELETED, "a thought, deleted")] {
        let index = scratch.node(RUST).unwrap().children.len();
        let order = scratch.order_at(RUST, index, None);
        push(
            &mut scratch,
            InsertBlock {
                block,
                parent: RUST,
                order,
                content: content.into(),
            }
            .into(),
        );
    }
    push(&mut scratch, DeleteBlock { block: DELETED }.into());
    push(&mut scratch, SetCollapsed { block: OWNERSHIP, collapsed: true }.into());
    let file = File {
        id: FILE,
        hash: "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08".into(),
        name: "notes.txt".into(),
        mime: "text/plain".into(),
        size: 4,
    };
    push(&mut scratch, AttachFile { node: BORROWING, file }.into());

    push(&mut scratch, set(RUST, "favorite", property(PropertyKind::Checkbox, "true")).into());
    push(&mut scratch, set(RUST, "rating", property(PropertyKind::Number, "4.5")).into());
    push(&mut scratch, set(RUST, "related", property(PropertyKind::Node, &TYPST.to_string())).into());
    push(&mut scratch, set(RUST, "tags/learning", property(PropertyKind::Text, "")).into());
    push(&mut scratch, set(RUST, "tags/systems", property(PropertyKind::Text, "")).into());
    push(&mut scratch, set(RUST, "summary", property(PropertyKind::Text, "a language")).into());
    push(&mut scratch, set(RUST, "summary", property(PropertyKind::Text, "a systems language")).into());
    push(
        &mut scratch,
        SetProperty {
            node: RUST,
            key: "tags/systems".into(),
            value: None,
        }
        .into(),
    );

    push(
        &mut scratch,
        CreatePage {
            page: JOURNAL,
            title: "Dec 12th, 2026".into(),
            journal: Some(20_261_212),
            block: TASK,
        }
        .into(),
    );
    push(
        &mut scratch,
        EditBlock {
            block: TASK,
            content: CONTENTS[4].1.into(),
        }
        .into(),
    );
    push(&mut scratch, set(TASK, "status", property(PropertyKind::Text, "doing")).into());
    push(&mut scratch, set(TASK, "priority", property(PropertyKind::Text, "a")).into());
    push(&mut scratch, set(TASK, "scheduled", property(PropertyKind::Date, "2026-12-14")).into());
    let clock = "1797066000000/1797069600000 local";
    push(&mut scratch, set(TASK, &format!("logbook/{}", id(0x12)), property(PropertyKind::Clock, clock)).into());

    push(
        &mut scratch,
        CreatePage {
            page: TYPST,
            title: "Typst".into(),
            journal: None,
            block: MATH,
        }
        .into(),
    );
    push(
        &mut scratch,
        EditBlock {
            block: MATH,
            content: CONTENTS[5].1.into(),
        }
        .into(),
    );
    edits
}
