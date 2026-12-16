/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Metadata through the workspace: description and tags are undoable edits, timestamps come from
// SQLite and survive a reopen, and a page counts its blocks' changes as its own.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::time::Duration;

// Third Party Imports

// Local Imports
use kastalia_domain::metadata::{set_description, set_tags};
use kastalia_domain::{EditBlock, Kind, Query, Sort};
use kastalia_runtime::Workspace;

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
fn metadata_edits_undo_and_timestamps_persist() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");

    let mut workspace = Workspace::open(&path).unwrap();
    let older = workspace.page("Older").unwrap();
    std::thread::sleep(Duration::from_millis(5));
    let newer = workspace.page("Newer").unwrap();
    workspace.apply(set_description(older, "The first page")).unwrap();
    let tags = workspace.read(|graph| set_tags(graph, older, &["Archive".into()])).unwrap();
    workspace.apply(tags).unwrap();

    let metadata = workspace.metadata(older).unwrap();
    assert_eq!(metadata.description.as_deref(), Some("The first page"));
    assert_eq!(metadata.tags, ["Archive"]);
    assert!(metadata.created_at > 0 && metadata.updated_at >= metadata.created_at);
    assert!(workspace.undo().unwrap());
    assert!(workspace.metadata(older).unwrap().tags.is_empty());
    assert!(workspace.redo().unwrap());

    let by_created = Query {
        kind: Some(Kind::Page),
        sort: Sort::CreatedAt,
        ..Query::default()
    };
    assert_eq!(workspace.query(&by_created), [older, newer]);

    // Editing a Block Makes Its Page the Most Recently Updated.
    std::thread::sleep(Duration::from_millis(5));
    let block = workspace.read(|graph| graph.node(newer).unwrap().children[0]);
    let before = workspace.stamp(newer).updated_at;
    workspace.apply(EditBlock { block, content: "fresh".into() }).unwrap();
    assert!(workspace.stamp(newer).updated_at > before);
    let by_updated = Query {
        kind: Some(Kind::Page),
        sort: Sort::UpdatedAt,
        descending: true,
        ..Query::default()
    };
    assert_eq!(workspace.query(&by_updated), [newer, older]);
    let stamps = (workspace.stamp(older), workspace.stamp(newer));
    workspace.close().unwrap();

    let reopened = Workspace::open(&path).unwrap();
    assert_eq!((reopened.stamp(older), reopened.stamp(newer)), stamps);
    assert_eq!(reopened.query(&by_updated), [newer, older]);
    assert_eq!(reopened.metadata(older).unwrap().tags, ["Archive"]);
}
