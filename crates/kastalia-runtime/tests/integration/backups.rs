/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Rolling backups snapshot an open graph, thin themselves out, and restore as a graph of their own.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use kastalia_domain::{EditBlock, InsertBlock};
use kastalia_runtime::Workspace;
use kastalia_storage::backup;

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
fn an_open_graph_is_backed_up_and_restores_as_a_graph_of_its_own() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("default").join("graph.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut workspace = Workspace::open(&path).unwrap();
    let page = workspace.page("Rust").unwrap();
    let first = workspace.read(|graph| graph.node(page).unwrap().children[0]);
    workspace
        .apply(EditBlock {
            block: first,
            content: "ownership".into(),
        })
        .unwrap();

    // The Snapshot Is Taken While the Graph Stays Open and Sees the Committed Edit.
    let folder = backup::folder_for(&path);
    assert_eq!(folder, directory.path().join("default").join("backups"));
    let taken = backup::take(&path, &folder).unwrap();
    backup::verify(&taken.path).unwrap();
    assert_eq!(backup::take_if_due(&path, &folder).unwrap(), None, "the next one waits for the interval");
    assert_eq!(backup::list(&folder).unwrap(), vec![taken.clone()]);

    // A Later Edit Is Not in the Backup; the Restored Copy Holds the Graph as It Was.
    workspace
        .apply(EditBlock {
            block: first,
            content: "borrowing".into(),
        })
        .unwrap();
    let device = workspace.store().device_id();
    let restored_path = directory.path().join("restored").join("graph.db");
    backup::restore_copy(&taken.path, &restored_path).unwrap();
    assert!(backup::restore_copy(&taken.path, &restored_path).is_err(), "a restore never writes over a file");
    let restored = Workspace::open(&restored_path).unwrap();
    assert_eq!(restored.read(|graph| graph.node(first).unwrap().content.clone()), "ownership");
    assert_ne!(restored.store().device_id(), device, "the copy writes its own operation ids");
    assert_eq!(restored.store().graph_id(), workspace.store().graph_id());
    restored.close().unwrap();
    workspace.close().unwrap();
}

#[test]
fn pruning_keeps_the_recent_backups_and_one_per_day() {
    let directory = tempfile::tempdir().unwrap();
    let folder = directory.path();
    // Three Days of Hourly Backups, Named as Taken.
    for day in 16..=18 {
        for hour in 0..6 {
            std::fs::write(folder.join(format!("graph-202612{day}T{hour:02}0000Z.db")), b"").unwrap();
        }
    }
    std::fs::write(folder.join("notes.txt"), b"not a backup").unwrap();
    let removed = backup::prune(folder, 4, 3).unwrap();
    let left: Vec<String> =
        backup::list(folder).unwrap().iter().map(|backup| backup.path.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(
        left,
        [
            "graph-20261218T050000Z.db",
            "graph-20261218T040000Z.db",
            "graph-20261218T030000Z.db",
            "graph-20261218T020000Z.db",
            "graph-20261217T050000Z.db",
            "graph-20261216T050000Z.db",
        ]
    );
    assert_eq!(removed, 12);
    assert!(folder.join("notes.txt").exists(), "other files stay");
}

#[test]
fn a_graph_from_before_typst_markup_is_converted_once_after_a_backup() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("default").join("graph.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let block = {
        let mut workspace = Workspace::open(&path).unwrap();
        let page = workspace.page("Notes").unwrap();
        let block = workspace.read(|graph| graph.node(page).unwrap().children[0]);
        workspace
            .apply(EditBlock {
                block,
                content: "plan #[[Big Plan]] on <% today %>".into(),
            })
            .unwrap();
        workspace.close().unwrap();
        block
    };
    // As a Graph From Before Holds It: No Mark That Its Text Is Typst Markup.
    rusqlite::Connection::open(&path).unwrap().execute("DELETE FROM meta WHERE key = 'markup'", []).unwrap();

    let workspace = Workspace::open(&path).unwrap();
    let content = workspace.read(|graph| graph.node(block).unwrap().content.clone());
    assert_eq!(content, "plan #tag(\"Big Plan\") on #today");
    assert!(!workspace.reversals().unwrap().undoable, "no undo takes the conversion back");
    assert_eq!(backup::list(&backup::folder_for(&path)).unwrap().len(), 1, "a backup is taken first");
    workspace.close().unwrap();

    // Converted Once: Text Written the Old Way Afterwards Is Left as Written.
    let mut workspace = Workspace::open(&path).unwrap();
    workspace.apply(EditBlock { block, content: "#[[kept]]".into() }).unwrap();
    workspace.close().unwrap();
    let workspace = Workspace::open(&path).unwrap();
    assert_eq!(workspace.read(|graph| graph.node(block).unwrap().content.clone()), "#[[kept]]");
}

#[test]
fn files_kept_beside_the_text_move_into_it_once_after_a_backup() {
    use kastalia_domain::file_block;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("default").join("graph.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let block = {
        let mut workspace = Workspace::open(&path).unwrap();
        let page = workspace.page("Notes").unwrap();
        let block = workspace.read(|graph| graph.node(page).unwrap().children[0]);
        workspace.apply(EditBlock { block, content: "Two papers".into() }).unwrap();
        workspace.attach(block, "a.pdf", b"first").unwrap();
        workspace.attach(block, "b.pdf", b"second").unwrap();
        workspace.close().unwrap();
        block
    };
    // As a Graph From Before Holds It: No Mark That Its Files Are Inline.
    rusqlite::Connection::open(&path).unwrap().execute("DELETE FROM meta WHERE key = 'files'", []).unwrap();

    let workspace = Workspace::open(&path).unwrap();
    let node = workspace.read(|graph| graph.node(block).unwrap().clone());
    assert!(node.files.is_empty() && node.content.starts_with("Two papers\n#file("), "{}", node.content);
    assert!(!workspace.reversals().unwrap().undoable, "no undo takes the conversion back");
    assert_eq!(backup::list(&backup::folder_for(&path)).unwrap().len(), 1, "a backup is taken first");
    // Collecting Unused Bytes Keeps the Files the Text Names.
    assert_eq!(workspace.collect_blobs().unwrap(), 0);
    let mut held: Vec<_> =
        file_block::files(&node).iter().map(|file| (file.name.clone(), workspace.blobs().get(&file.hash).unwrap())).collect();
    held.sort();
    assert_eq!(held, [("a.pdf".to_owned(), b"first".to_vec()), ("b.pdf".to_owned(), b"second".to_vec())]);
    workspace.close().unwrap();

    // Rows the Graph Service Attaches Later Move Into the Text When It Is Edited, Outside the Undo History.
    let mut workspace = Workspace::open(&path).unwrap();
    workspace.attach_as("agent", block, "c.pdf", b"third").unwrap();
    workspace.inline_files(block).unwrap();
    let node = workspace.read(|graph| graph.node(block).unwrap().clone());
    assert_eq!((node.files.len(), file_block::spans(&node.content).len()), (0, 3));
    assert!(!workspace.reversals().unwrap().undoable);
    assert_eq!(backup::list(&backup::folder_for(&path)).unwrap().len(), 1, "converted once, so backed up once");
}

#[test]
fn a_graph_from_before_labels_references_blocks_by_label_after_a_backup() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("default").join("graph.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let (target, referrer) = {
        let mut workspace = Workspace::open(&path).unwrap();
        let page = workspace.page("Notes").unwrap();
        let target = workspace.read(|graph| graph.node(page).unwrap().children[0]);
        workspace
            .apply(EditBlock {
                block: target,
                content: "Use SQLite".into(),
            })
            .unwrap();
        let referrer = workspace.allocate();
        let order = workspace.read(|graph| graph.order_at(page, 1, None));
        let content = format!("see (({target})), ask @riccardo");
        workspace
            .apply(InsertBlock {
                block: referrer,
                parent: page,
                order,
                content,
            })
            .unwrap();
        workspace.close().unwrap();
        (target, referrer)
    };
    // As a Graph From Before Holds It: No Mark That Blocks Are Referenced by Label.
    rusqlite::Connection::open(&path).unwrap().execute("DELETE FROM meta WHERE key = 'block_refs'", []).unwrap();

    let mut workspace = Workspace::open(&path).unwrap();
    assert_eq!(workspace.read(|graph| graph.node(referrer).unwrap().content.clone()), "see @use-sqlite, ask \\@riccardo");
    assert_eq!(workspace.index().labelled("use-sqlite"), Some(target));
    assert_eq!(workspace.index().block_reference_count(target), 1);
    assert!(!workspace.reversals().unwrap().undoable, "no undo takes the conversion back");
    assert_eq!(backup::list(&backup::folder_for(&path)).unwrap().len(), 1, "a backup is taken first");
    assert_eq!(workspace.ensure_label(target).unwrap(), "use-sqlite", "a labelled block keeps its label");
    workspace.rename_label(target, "sqlite").unwrap();
    assert_eq!(workspace.read(|graph| graph.node(referrer).unwrap().content.clone()), "see @sqlite, ask \\@riccardo");
    workspace.close().unwrap();
}
