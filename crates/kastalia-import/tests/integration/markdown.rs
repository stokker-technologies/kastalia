/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Imports a small Logseq file graph and an Obsidian-style note into a workspace.

/* === Imports === */

// Standard Library Imports
use std::path::Path;

// Third Party Imports

// Local Imports
use kastalia_import::import_markdown;
use kastalia_runtime::Workspace;

/* === Private Functions === */

fn write(root: &Path, path: &str, bytes: &[u8]) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/* === Tests === */

#[test]
fn imports_a_markdown_folder_with_its_files_once() {
    let source = tempfile::tempdir().unwrap();
    write(source.path(), "pages/Rust.md", b"- Ownership ![diagram](../assets/own.png)\n  - borrowing\n- DONE read the book\n");
    write(source.path(), "assets/own.png", b"\x89PNG");
    write(source.path(), "Notes/Ideas.md", b"# Big\nSee [[Rust]].\n");
    let target = tempfile::tempdir().unwrap();
    let mut workspace = Workspace::open(target.path().join("graph.db")).unwrap();

    let report = import_markdown(&mut workspace, source.path()).unwrap();
    assert_eq!((report.created, report.blocks, report.files), (2, 5, 1), "{report:?}");

    let graph = workspace.read(kastalia_domain::Graph::clone);
    let rust = graph.node(graph.find_page("Rust").unwrap()).unwrap();
    let first = graph.node(rust.children[0]).unwrap();
    assert_eq!(first.content, "Ownership");
    assert_eq!(first.files[0].name, "own.png");
    assert_eq!(graph.node(rust.children[1]).unwrap().properties["status"].value, "done");
    let ideas = graph.node(graph.find_page("Ideas").unwrap()).unwrap();
    let big = graph.node(ideas.children[0]).unwrap();
    assert_eq!((big.content.as_str(), graph.node(big.children[0]).unwrap().content.as_str()), ("*Big*", "See [[Rust]]."));

    let again = import_markdown(&mut workspace, source.path()).unwrap();
    assert_eq!((again.created, again.blocks, again.files, again.unchanged), (0, 0, 0, 5), "importing again adds nothing");
}

#[test]
fn a_folder_without_markdown_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let mut workspace = Workspace::open(directory.path().join("graph.db")).unwrap();
    assert!(matches!(import_markdown(&mut workspace, directory.path()), Err(kastalia_import::Error::NotMarkdown(_))));
}
