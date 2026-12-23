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
use kastalia_import::{import_markdown, import_outline};
use kastalia_runtime::Workspace;

/* === Private Functions === */

fn write(root: &Path, path: &str, bytes: &[u8]) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/* === Tests === */

#[test]
fn refuses_plugin_properties() {
    for text in ["plugin:: bad\n- text", "- parent\n  - nested\n    plugin/org.example:: bad"] {
        let source = tempfile::tempdir().unwrap();
        write(source.path(), "pages/Cards.md", text.as_bytes());
        let mut workspace = Workspace::open_in_memory().unwrap();
        let report = import_markdown(&mut workspace, source.path()).unwrap();
        assert_eq!(report.skipped.values().sum::<usize>(), 1);
        assert_eq!(report.created, 0);
        assert!(workspace.read(|graph| graph.find_page("Cards").is_none()));
    }
}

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
    // The Embedded Image Becomes a File Block After the Block's Own Children.
    let image = graph.node(*first.children.last().unwrap()).unwrap();
    assert_eq!(kastalia_domain::file_block::file_of(image).unwrap().name, "own.png");
    assert!(first.files.is_empty());
    assert_eq!(graph.node(rust.children[1]).unwrap().properties["status"].value, "done");
    let ideas = graph.node(graph.find_page("Ideas").unwrap()).unwrap();
    let big = graph.node(ideas.children[0]).unwrap();
    assert_eq!((big.content.as_str(), graph.node(big.children[0]).unwrap().content.as_str()), ("= Big", "See [[Rust]]."));

    let again = import_markdown(&mut workspace, source.path()).unwrap();
    assert_eq!((again.created, again.blocks, again.files, again.unchanged), (0, 0, 0, 5), "importing again adds nothing");
}

#[test]
fn a_folder_without_markdown_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let mut workspace = Workspace::open(directory.path().join("graph.db")).unwrap();
    assert!(matches!(import_markdown(&mut workspace, directory.path()), Err(kastalia_import::Error::NotMarkdown(_))));
}

#[test]
fn block_references_and_embeds_point_at_the_imported_blocks() {
    let source = tempfile::tempdir().unwrap();
    let logseq = "6571a2b0-1c2d-4e5f-8a9b-0c1d2e3f4a5b";
    write(source.path(), "pages/Decisions.md", format!("- Use SQLite\n  id:: {logseq}\n  - because it is fast\n").as_bytes());
    write(
        source.path(),
        "pages/Project.md",
        format!("- As decided: (({logseq}))\n- {{{{embed (({logseq}))}}}}\n- gone ((00000000-0000-4000-8000-000000000000))\n").as_bytes(),
    );
    let target = tempfile::tempdir().unwrap();
    let mut workspace = Workspace::open(target.path().join("graph.db")).unwrap();
    import_markdown(&mut workspace, source.path()).unwrap();

    let graph = workspace.read(kastalia_domain::Graph::clone);
    let decision = graph.node(graph.find_page("Decisions").unwrap()).unwrap().children[0];
    assert!(!graph.node(decision).unwrap().properties.contains_key("id"), "Logseq's id is bookkeeping");
    let project = graph.node(graph.find_page("Project").unwrap()).unwrap();
    let content = |index: usize| graph.node(project.children[index]).unwrap().content.clone();
    assert_eq!(content(0), "As decided: @use-sqlite", "a reference names the imported block by its label");
    assert_eq!(workspace.index().labelled("use-sqlite"), Some(decision));
    assert_eq!(kastalia_domain::markup::embed(&content(1)), Some(kastalia_domain::markup::Embed::Label("use-sqlite".into())));
    assert_eq!(content(2), "gone ((00000000-0000-4000-8000-000000000000))", "a reference to a block not imported stays");
    assert_eq!(graph.ref_text(decision).as_deref(), Some("Use SQLite"));
    assert_eq!(workspace.index().block_reference_count(decision), 2);
}

#[test]
fn an_outline_folder_keeps_kastalia_markup_as_written() {
    let source = tempfile::tempdir().unwrap();
    write(
        source.path(),
        "pages/Notes.md",
        b"- *strong* and _emph_ with #highlight[marks]\n- TODO [#A] Ship it\n  SCHEDULED: <2026-12-17 Thu>\n",
    );
    let target = tempfile::tempdir().unwrap();
    let mut workspace = Workspace::open(target.path().join("graph.db")).unwrap();

    let report = import_outline(&mut workspace, source.path()).unwrap();
    assert_eq!((report.created, report.blocks), (1, 2), "{report:?}");

    let graph = workspace.read(kastalia_domain::Graph::clone);
    let notes = graph.node(graph.find_page("Notes").unwrap()).unwrap();
    assert_eq!(graph.node(notes.children[0]).unwrap().content, "*strong* and _emph_ with #highlight[marks]");
    let task = graph.node(notes.children[1]).unwrap();
    assert_eq!(task.content, "Ship it");
    assert_eq!((task.properties["status"].value.as_str(), task.properties["scheduled"].value.as_str()), ("todo", "2026-12-17"));
}

#[test]
fn numbered_items_keep_their_mark_in_an_outline_folder_only() {
    let source = tempfile::tempdir().unwrap();
    let list = b"- Steps\n  + Unpack\n    + Check the seal\n      and the label\n  - + Mount\n  + TODO Align\n";
    write(source.path(), "pages/Nested.md", list);
    write(source.path(), "pages/Plain.md", b"+ First\n+ Second\n");
    let read = |import: fn(&mut Workspace, &Path) -> kastalia_import::Result<kastalia_import::Report>, page: &str| {
        let target = tempfile::tempdir().unwrap();
        let mut workspace = Workspace::open(target.path().join("graph.db")).unwrap();
        import(&mut workspace, source.path()).unwrap();
        let graph = workspace.read(kastalia_domain::Graph::clone);
        let blocks = kastalia_domain::outline::of_blocks(&graph, &graph.node(graph.find_page(page).unwrap()).unwrap().children);
        kastalia_domain::outline::write(&blocks)
    };
    assert_eq!(
        read(import_outline, "Nested"),
        "- Steps\n  - + Unpack\n    - + Check the seal\n      and the label\n  - + Mount\n  - + Align\n"
    );
    assert_eq!(read(import_outline, "Plain"), "- + First\n- + Second\n");
    assert_eq!(read(import_markdown, "Plain"), "- First\n- Second\n", "Markdown's `+` is a plain bullet");
}

#[test]
fn the_showcase_graph_imports_whole() {
    let showcase = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/showcase");
    let target = tempfile::tempdir().unwrap();
    let mut workspace = Workspace::open(target.path().join("graph.db")).unwrap();

    let report = import_outline(&mut workspace, &showcase).unwrap();
    assert!(report.skipped.is_empty(), "{report:?}");
    let graph = workspace.read(kastalia_domain::Graph::clone);
    let telemetry = graph.node(graph.find_page("Projects/Parnassus Stations/Telemetry").unwrap()).unwrap();
    let first = graph.node(telemetry.children[0]).unwrap();
    let (label, _) = kastalia_domain::markup::label_refs(&first.content).into_iter().next().expect("a reference by label");
    let decision = workspace.index().labelled(&label).unwrap();
    assert!(!first.content.contains("6a2f8c10-"), "references point at the imported blocks: {}", first.content);
    assert!(graph.ref_text(decision).is_some_and(|text| text.contains("24-byte frames")));
}
