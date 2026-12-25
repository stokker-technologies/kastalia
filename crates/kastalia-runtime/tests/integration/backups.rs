/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Rolling backups snapshot an open graph, thin themselves out, and restore as a graph of their own; a
// whole graph saves to one file and back.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use kastalia_domain::{EditBlock, InsertBlock};
use kastalia_runtime::{Workspace, archive};
use kastalia_storage::backup;
use std::path::{Path, PathBuf};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/// A graph at `<directory>/work/graph.db` with a block that holds the files `one` and `two`.
fn graph_with_files(directory: &Path) -> (PathBuf, Workspace, [String; 2]) {
    let path = directory.join("work").join("graph.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut workspace = Workspace::open(&path).unwrap();
    let page = workspace.page("Papers").unwrap();
    let block = workspace.read(|graph| graph.node(page).unwrap().children[0]);
    let files = [("one.pdf", &b"first"[..]), ("two.pdf", b"second")]
        .map(|(name, bytes)| kastalia_runtime::store_bytes(workspace.blobs(), name, bytes).unwrap());
    let hashes = files.clone().map(|file| file.hash);
    workspace.place_stored(block, None, files.into()).unwrap();
    (path, workspace, hashes)
}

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

#[test]
fn a_graph_saves_to_one_file_with_its_attachments_and_restores_anywhere() {
    let directory = tempfile::tempdir().unwrap();
    let (path, workspace, [one, two]) = graph_with_files(directory.path());
    let target = directory.path().join("Work.kastalia-backup");
    std::fs::write(&target, b"an older backup").unwrap();
    let mut seen = Vec::new();
    let missing = archive::save(&path, workspace.blobs(), &target, |done, total| seen.push((done, total))).unwrap();
    assert_eq!(missing, 0);
    assert!(seen.is_sorted() && seen.last().is_some_and(|(done, total)| done == total), "{seen:?}");
    let left = std::fs::read_dir(directory.path()).unwrap().count();
    assert_eq!(left, 2, "nothing half-written stays beside the backup");
    assert_eq!(std::fs::read_dir(backup::folder_for(&path)).unwrap().count(), 0, "nor beside the graph");

    // The Graph and Its Files Can Be Gone, as on Another Computer.
    let pages = workspace.read(|graph| graph.nodes.clone());
    workspace.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    let library = directory.path().join("library");
    let restored = archive::restore(&target, &library, |_, _| {}).unwrap();
    assert_eq!(restored.missing, 0);
    let database = library.join("Work").join("graph.db");
    std::fs::create_dir(database.parent().unwrap()).unwrap();
    restored.place(&database).unwrap();
    assert_eq!(std::fs::read_dir(&library).unwrap().count(), 1, "the folder it was read into is gone");
    let workspace = Workspace::open(&database).unwrap();
    assert_eq!(workspace.read(|graph| graph.nodes.clone()), pages);
    assert_eq!(workspace.blobs().get(&one).unwrap(), b"first");
    assert_eq!(workspace.blobs().get(&two).unwrap(), b"second");
    workspace.close().unwrap();

    // Dropped Before It Has a Place, a Restore Leaves Nothing, and Never Writes Over a Graph.
    drop(archive::restore(&target, &library, |_, _| {}).unwrap());
    assert!(archive::restore(&target, &library, |_, _| {}).unwrap().place(&database).is_err());
    assert_eq!(std::fs::read_dir(&library).unwrap().count(), 1);
}

#[test]
fn a_saved_graph_carries_no_keys_to_its_servers() {
    let directory = tempfile::tempdir().unwrap();
    let (path, workspace, _) = graph_with_files(directory.path());
    let secret = "a-secret-that-opens-the-graph-on-a-server";
    rusqlite::Connection::open(&path).unwrap().execute("INSERT INTO sync_state (key, value) VALUES ('graph_key:1', ?1)", [secret]).unwrap();
    let target = directory.path().join("Work.kastalia-backup");
    archive::save(&path, workspace.blobs(), &target, |_, _| {}).unwrap();
    let restored = directory.path().join("restored").join("graph.db");
    std::fs::create_dir(restored.parent().unwrap()).unwrap();
    archive::restore(&target, directory.path(), |_, _| {}).unwrap().place(&restored).unwrap();
    let bytes = std::fs::read(&restored).unwrap();
    assert!(!bytes.windows(secret.len()).any(|window| window == secret.as_bytes()));
}

#[test]
fn a_damaged_or_missing_file_costs_only_itself() {
    let directory = tempfile::tempdir().unwrap();
    let (path, workspace, hashes) = graph_with_files(directory.path());
    let target = directory.path().join("Work.kastalia-backup");
    for (damaged, whole) in [(0, 1), (1, 0)] {
        let held = workspace.blobs().local_path(&hashes[damaged]).unwrap();
        let bytes = std::fs::read(&held).unwrap();
        std::fs::write(&held, b"damaged").unwrap();
        assert_eq!(archive::save(&path, workspace.blobs(), &target, |_, _| {}).unwrap(), 1);
        let restored = archive::restore(&target, directory.path(), |_, _| {}).unwrap();
        assert_eq!(restored.missing, 1);
        let place = directory.path().join(format!("restored-{damaged}")).join("graph.db");
        std::fs::create_dir(place.parent().unwrap()).unwrap();
        restored.place(&place).unwrap();
        let graph = Workspace::open(&place).unwrap();
        assert!(graph.blobs().get(&hashes[whole]).is_ok() && graph.blobs().get(&hashes[damaged]).is_err());
        std::fs::write(&held, bytes).unwrap();
    }
    std::fs::remove_file(workspace.blobs().local_path(&hashes[0]).unwrap()).unwrap();
    assert_eq!(archive::save(&path, workspace.blobs(), &target, |_, _| {}).unwrap(), 1);

    let other = directory.path().join("photo.jpg");
    std::fs::write(&other, b"not a backup at all").unwrap();
    let refused = archive::restore(&other, directory.path(), |_, _| {}).unwrap_err().to_string();
    assert!(refused.contains("not a Kastalia backup"), "{refused}");
}

#[test]
fn a_rolling_backup_restores_with_the_files_its_graph_still_has() {
    let directory = tempfile::tempdir().unwrap();
    let (path, workspace, [one, two]) = graph_with_files(directory.path());
    let taken = backup::take(&path, &backup::folder_for(&path)).unwrap();
    assert_eq!(backup::database_of(&taken.path), Some(path));
    // One Waits in the Trash, Where a Restore Still Finds It.
    workspace.blobs().remove(&one).unwrap();
    let restored = archive::restore(&taken.path, directory.path(), |_, _| {}).unwrap();
    assert_eq!(restored.missing, 0);
    let place = directory.path().join("restored").join("graph.db");
    std::fs::create_dir(place.parent().unwrap()).unwrap();
    restored.place(&place).unwrap();
    let graph = Workspace::open(&place).unwrap();
    assert_eq!(graph.blobs().get(&one).unwrap(), b"first");
    assert_eq!(graph.blobs().get(&two).unwrap(), b"second");

    // Moved Away From Its Graph, the Backup Still Restores the Text.
    let alone = directory.path().join("alone.db");
    std::fs::copy(&taken.path, &alone).unwrap();
    assert_eq!(archive::restore(&alone, directory.path(), |_, _| {}).unwrap().missing, 2);
}

#[test]
fn an_update_backs_a_graph_up_again_only_when_it_changed() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let folder = backup::folder_for(&path);
    let mut workspace = Workspace::open(&path).unwrap();
    let page = workspace.page("Rust").unwrap();
    let block = workspace.read(|graph| graph.node(page).unwrap().children[0]);
    backup::take(&path, &folder).unwrap();
    let first = backup::take_before_update(&path, &folder).unwrap().expect("an hourly backup is not the one before the update");
    assert!(first.before_update);
    assert_eq!(backup::take_before_update(&path, &folder).unwrap(), None);
    for content in ["one", "two", "three", "four"] {
        workspace.apply(EditBlock { block, content: content.into() }).unwrap();
        assert!(backup::take_before_update(&path, &folder).unwrap().is_some());
    }
    workspace.close().unwrap();
    assert_eq!(backup::take_before_update(&path, &folder).unwrap(), None, "closing it changes nothing");
    let newest: Vec<_> = backup::list(&folder).unwrap().into_iter().filter(|backup| backup.before_update).take(3).collect();
    backup::prune(&folder, 1, 0).unwrap();
    let left = backup::list(&folder).unwrap();
    assert!(newest.iter().all(|backup| left.contains(backup)), "the newest ones stay, also of one second");
    assert_eq!(left.iter().filter(|backup| backup.before_update).count(), backup::KEEP_UPDATES);
    assert_eq!(left.len(), backup::KEEP_UPDATES + 1, "they do not take the place of the hourly ones");
}
