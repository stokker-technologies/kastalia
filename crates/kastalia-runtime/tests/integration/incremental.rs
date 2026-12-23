/* ***
 *
 * kastalia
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
use kastalia_domain::{DeleteBlock, EditBlock, InsertBlock, MergeBlock, MoveBlock, NodeId, SetCollapsed, SplitBlock};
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

/// Whether the graph the workspace serves is the one SQLite holds, read back from its rows.
fn stored(workspace: &Workspace) -> bool {
    let store = kastalia_storage::Store::open_read_only(workspace.path().unwrap()).unwrap();
    workspace.read(|graph| graph == store.graph())
}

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
    assert!(stored(&workspace));

    workspace.apply(DeleteBlock { block: second }).unwrap();
    assert!(workspace.read(|graph| graph.node(third).is_none()), "delete removes the subtree");
    for _ in 0..3 {
        assert!(workspace.undo().unwrap());
        assert!(stored(&workspace), "undo keeps the served graph in step");
    }
    assert!(workspace.redo().unwrap());
    assert!(stored(&workspace), "redo keeps the served graph in step");
    workspace
        .apply(EditBlock {
            block: third,
            content: "three, edited".into(),
        })
        .unwrap();
    assert!(!workspace.redo().unwrap(), "a new edit clears redo");
    assert!(stored(&workspace));

    let served = workspace.read(kastalia_domain::Graph::clone);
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
        // Undo May Take Back the Page Itself; a Redo Brings It Back.
        while workspace.read(|graph| graph.node(page).is_none()) {
            assert!(workspace.redo().unwrap(), "step {step}: the page comes back");
        }
        let blocks: Vec<NodeId> = workspace.read(|graph| graph.subtree(page).into_iter().skip(1).collect());
        let pick = |state: &mut u64, from: &[NodeId]| from[next(state) % from.len()];
        let result = match next(&mut state) % 12 {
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
                    Err(kastalia_runtime::Error::Refused(_)) if refused => Ok(false),
                    other => other.map(|()| true),
                }
            }
            8 => workspace.undo(),
            10 if !blocks.is_empty() => {
                let block = pick(&mut state, &blocks);
                workspace.attach(block, &format!("file {step}.txt"), format!("bytes {}", step % 7).as_bytes()).map(|_| true)
            }
            11 => {
                let attached: Vec<(NodeId, kastalia_domain::FileId)> = workspace.read(|graph| {
                    blocks.iter().flat_map(|block| graph.node(*block).unwrap().files.iter().map(|file| (*block, file.id))).collect()
                });
                match attached.is_empty() {
                    true => workspace.redo(),
                    false => {
                        let (block, file) = attached[next(&mut state) % attached.len()];
                        workspace.detach(block, file).map(|()| true)
                    }
                }
            }
            _ => workspace.redo(),
        };
        result.unwrap();
        if step.is_multiple_of(25) {
            assert!(stored(&workspace), "step {step}: the served graph matches the history");
        }
    }
    assert!(stored(&workspace));
    let served = workspace.read(kastalia_domain::Graph::clone);
    workspace.close().unwrap();
    let reopened = Workspace::open(&path).unwrap();
    assert!(reopened.read(|graph| *graph == served), "SQLite holds exactly the served graph");
}

#[test]
fn attached_files_survive_reopening_and_undo_keeps_their_blobs() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let mut workspace = Workspace::open(&path).unwrap();
    let page = workspace.page("Files").unwrap();
    let block = workspace.read(|graph| graph.node(page).unwrap().children[0]);
    let file = workspace.attach(block, "diagram.png", b"not really a png").unwrap();
    let attached = workspace.read(|graph| graph.node(block).unwrap().file(file).cloned()).unwrap();
    assert_eq!((attached.mime.as_str(), attached.size), ("image/png", 16));
    let blob = directory.path().join("files").join(&attached.hash[..2]).join(&attached.hash);
    assert!(blob.is_file(), "the bytes sit in the graph folder's files, named by their hash");

    assert!(workspace.undo().unwrap());
    assert!(workspace.read(|graph| graph.node(block).unwrap().files.is_empty()));
    assert!(blob.is_file(), "an undo keeps the blob, so a redo finds it");
    assert!(workspace.redo().unwrap());
    assert!(stored(&workspace));
    workspace.close().unwrap();

    let reopened = Workspace::open(&path).unwrap();
    let stored = reopened.read(|graph| graph.node(block).unwrap().file(file).cloned());
    assert_eq!(stored.as_ref(), Some(&attached));
    assert_eq!(reopened.blobs().get(&attached.hash).unwrap(), b"not really a png");
    let logged = reopened.store().changes_since(0).unwrap();
    assert!(logged.iter().any(|change| change.edit == "attach_file"), "attaching is logged as its own edit");
}

#[test]
fn first_highlight_and_book_page_share_one_history_step() {
    use kastalia_domain::highlight::{self, Anchor, Color};

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let mut workspace = Workspace::open(&path).unwrap();
    let page = workspace.page("Library").unwrap();
    let bytes = b"%PDF-1.7";
    let source = workspace.add_files(page, &[("Paper.pdf".into(), bytes.to_vec())]).unwrap()[0];
    let file = workspace.read(|graph| kastalia_domain::file_block::file_of(graph.node(source).unwrap()).unwrap());
    assert_eq!(workspace.file_bytes(&file).unwrap(), bytes);
    let anchor = Anchor {
        format: highlight::Format::Pdf,
        start: 0,
        end: 0,
        hash: file.hash,
        page: 0,
        quads: vec![[2., 3., 8., 3., 8., 6., 2., 6.]],
        exact: "A *literal* quote".into(),
        prefix: String::new(),
        suffix: String::new(),
    };
    let (edit, block) = workspace.read(|graph| highlight::add(graph, source, &file.name, anchor.clone(), Color::Blue)).unwrap();
    workspace.apply(edit).unwrap();
    let book = workspace.read(|graph| highlight::book_page(graph, source)).unwrap();
    assert!(stored(&workspace));
    assert!(workspace.undo().unwrap());
    workspace.read(|graph| {
        assert!(graph.node(block).is_none() && graph.node(book).is_none());
        assert!(graph.node(source).is_some());
    });
    assert!(stored(&workspace));
    assert!(workspace.redo().unwrap());
    drop(workspace);
    let reopened = Workspace::open(&path).unwrap();
    reopened.read(|graph| {
        assert_eq!(highlight::book_page(graph, source), Some(book));
        assert_eq!(highlight::highlights(graph, source), [(block, anchor, Color::Blue)]);
    });
}

#[test]
fn exported_files_keep_their_name_and_never_overwrite() {
    let directory = tempfile::tempdir().unwrap();
    let mut workspace = Workspace::open(directory.path().join("graph.db")).unwrap();
    let page = workspace.page("Exports").unwrap();
    let block = workspace.read(|graph| graph.node(page).unwrap().children[0]);
    let id = workspace.attach(block, "report:final.pdf", b"%PDF-1.7").unwrap();
    let file = workspace.read(|graph| graph.node(block).unwrap().file(id).cloned()).unwrap();

    let downloads = directory.path().join("Downloads");
    let first = workspace.export(&file, &downloads).unwrap();
    let second = workspace.export(&file, &downloads).unwrap();
    assert_eq!(first.file_name().unwrap(), "report_final.pdf", "characters Windows refuses are replaced");
    assert_eq!(second.file_name().unwrap(), "report_final (1).pdf", "a taken name is numbered, not overwritten");
    assert_eq!(std::fs::read(&second).unwrap(), b"%PDF-1.7");

    let opened = workspace.open_copy(&file).unwrap();
    assert_eq!(opened.extension().unwrap(), "pdf", "the default app sees the real extension");
    assert_eq!(std::fs::read(&opened).unwrap(), b"%PDF-1.7");
    assert_eq!(workspace.open_copy(&file).unwrap(), opened, "the copy is reused");
}

#[test]
fn retained_file_history() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let mut workspace = Workspace::open(&path).unwrap();
    let page = workspace.page("Files").unwrap();
    let block = workspace.read(|graph| graph.node(page).unwrap().children[0]);
    let kept = workspace.attach(block, "kept.png", b"kept bytes").unwrap();
    let gone = workspace.attach(block, "gone.png", b"gone bytes").unwrap();
    let hash = |workspace: &Workspace, file| workspace.read(|graph| graph.node(block).unwrap().file(file).unwrap().hash.clone());
    let (kept_hash, gone_hash) = (hash(&workspace, kept), hash(&workspace, gone));
    workspace.detach(block, gone).unwrap();
    assert!(workspace.blobs().has(&gone_hash).unwrap(), "an undo could still bring it back");
    // A Drawing Names Its Pictures as blob: Words in Its Text, Without Attaching Them.
    let orphan = workspace.blobs().put(b"orphan").unwrap();
    let drawn = workspace.blobs().put(b"drawn bytes").unwrap();
    let content = format!("```drawing\nsize 300 100\nimage blob:{drawn} 0 0 10 10\n```");
    workspace.apply(EditBlock { block, content }).unwrap();
    workspace.close().unwrap();

    let links = [("first", "user"), ("second", "user")];
    let reopened = Workspace::open_registered(&path, &links).unwrap();
    assert_eq!(reopened.collect_blobs().unwrap(), 1);
    assert!(!reopened.blobs().has(&orphan).unwrap());
    assert!(reopened.blobs().has(&gone_hash).unwrap(), "a new server needs the original put");
    assert!(reopened.blobs().has(&kept_hash).unwrap(), "a file still attached keeps its blob");
    assert!(reopened.blobs().has(&drawn).unwrap(), "a blob the text references is kept");
    assert_eq!(reopened.blobs().get(&orphan).unwrap(), b"orphan", "a collected blob waits in the trash");
    assert_eq!(reopened.collect_blobs().unwrap(), 0);
    let mut reopened = reopened;
    // A Graph That Names the Blob Again, as an Older Build's Rows Might, Brings It Back From the Trash.
    reopened
        .apply(EditBlock {
            block,
            content: format!("see blob:{orphan}"),
        })
        .unwrap();
    assert_eq!(reopened.collect_blobs().unwrap(), 0, "the drawing is still in the log");
    assert!(reopened.blobs().has(&orphan).unwrap());
    assert!(reopened.blobs().has(&drawn).unwrap());

    reopened.apply(DeleteBlock { block }).unwrap();
    reopened.close().unwrap();

    let old = [&gone_hash, &drawn];
    let collect = |links: &[(&str, &str)], removed| {
        let ws = Workspace::open_registered(&path, links).unwrap();
        assert_eq!(ws.collect_blobs().unwrap(), removed);
        assert!(ws.blobs().has(&kept_hash).unwrap(), "hidden attachments remain current");
        assert!(ws.blobs().has(&orphan).unwrap(), "hidden drawings remain current");
        ws
    };
    let age = |ws: &Workspace| {
        for hash in old {
            assert!(!ws.blobs().has(hash).unwrap());
            let trash = ws.blobs().local_path(hash).unwrap();
            std::fs::File::options().write(true).open(trash).unwrap().set_modified(std::time::SystemTime::UNIX_EPOCH).unwrap();
        }
    };
    collect(&links[..1], 0).close().unwrap();
    let local = collect(&[], 2);
    age(&local);
    local.close().unwrap();

    // Reconciliation and restoration must both precede the purge, even past day 30.
    let linked = collect(&links, 0);
    for hash in old {
        assert!(linked.blobs().has(hash).unwrap());
    }
    linked.close().unwrap();
    let mut local = collect(&[], 2);
    age(&local);
    local.start_hosting().unwrap();
    assert_eq!(local.collect_blobs().unwrap(), 0);
    for hash in old {
        assert!(local.blobs().has(hash).unwrap());
    }
    local.close().unwrap();
    let mut host = collect(&[], 0);
    host.stop_hosting().unwrap();
    host.close().unwrap();
    let local = collect(&[], 2);
    age(&local);
    local.close().unwrap();
    let local = collect(&[], 0);
    for hash in old {
        assert!(local.blobs().get(hash).is_err(), "expired trash was purged");
    }
}

#[test]
fn deferred_attachment_survives_local_collection() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let mut ws = Workspace::open(&path).unwrap();
    let page = ws.page("Deferred").unwrap();
    let file = ws.attach(page, "later", b"deferred").unwrap();
    let hash = ws.read(|graph| graph.node(page).unwrap().file(file).unwrap().hash.clone());
    let mut future = ws.store().unsent(1, 100).unwrap().pop().unwrap();
    ws.detach(page, file).unwrap();
    future.device = NodeId::generate();
    future.hlc = i64::MAX;
    ws.apply_remote(None, &[future]).unwrap();
    ws.close().unwrap();
    let local = Workspace::open_registered(&path, &[]).unwrap();
    assert_eq!(local.collect_blobs().unwrap(), 0);
    assert!(local.blobs().has(&hash).unwrap());
}
