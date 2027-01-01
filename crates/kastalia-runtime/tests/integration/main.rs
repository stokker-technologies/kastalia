/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Integration tests for the workspace: edits, history and persistence together.

/* === Modules === */

mod backups;
mod incremental;
mod metadata;
mod namespaces;
mod persistence;
mod sync;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports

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
fn library_setup() {
    use kastalia_runtime::{Workspace, project::AddedLibrary};
    use kastalia_typst::{LIB, OWNER, folder_for};
    use std::fs;

    const SOURCE: &str = "#let word(front, back) = [#front #back]\n";
    let temp = tempfile::tempdir().unwrap();
    let user = temp.path().join("user");
    let db = temp.path().join("graph.db");
    let root = folder_for(&db);
    let mut ws = Workspace::open(&db).unwrap();
    let setup = |ws: &Workspace| ws.prepare_project(&user, false).unwrap().add_library("cards.typ", SOURCE);
    assert!(ws.prepare_project(&user, true).unwrap().add_library("cards.typ", SOURCE).is_err());
    assert!(!root.exists());
    fs::create_dir(&root).unwrap();
    fs::write(root.join(OWNER), "another graph").unwrap();
    assert!(setup(&ws).unwrap_err().to_string().contains("another graph"));
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    fs::remove_file(root.join(OWNER)).unwrap();
    assert_eq!(setup(&ws).unwrap(), AddedLibrary { created: true, imported: true });
    assert_eq!(fs::read_to_string(root.join("cards.typ")).unwrap(), SOURCE);
    assert!(fs::read_to_string(root.join(LIB)).unwrap().ends_with("#import \"cards.typ\": *\n"));
    assert_eq!(ws.sync_project(&user, false).unwrap().published.len(), 3);
    assert_eq!(setup(&ws).unwrap(), AddedLibrary::default());
    ws.blobs().remove(&kastalia_blobs::hash(SOURCE.as_bytes())).unwrap();
    fs::rename(&root, temp.path().join("old")).unwrap();
    assert!(setup(&ws).unwrap_err().to_string().contains("downloads"));
    assert!(!root.exists());
}
