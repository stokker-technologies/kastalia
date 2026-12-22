/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// File blocks: every file in a graph is a block of its own. Its text is a `file` fence naming the
// blob, and the block holds that file's row (name, media type, size), which is how sync and blob
// collection find the bytes:
//
//     ```file
//     source blob:<sha-256>
//     caption A caption shown under it
//     size 4000 3000
//     pen red 12 100,100,0.5 200,200,0.5
//     ```
//
// The caption and the drawing lines after it are optional. The drawing annotates the image in
// its own pixels. An `EditBlock` changes the annotations without touching the file row or blob.
// Pasting or picking files in a block adds one file block per file beside it, taking its place when
// it is empty, in one `PlaceFiles` edit; dropping files on a block adds them under it, in one
// `InsertFiles` edit. Renaming a file or changing its caption is one `EditFileBlock` edit. The app shows each by its type, and the file blocks under one parent as a
// gallery. A file block moves, nests, references, embeds and exports like any other block.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use crate::edits::{EditFileBlock, InsertFiles, NewFile, PlaceFiles};
use crate::error::Error;
use crate::graph::{File, Graph, Node, NodeId};
use crate::markup;
use crate::order;

/* === Constants === */

/// The fence language of a file block.
pub const LANGUAGE: &str = "file";

/// The line of a file block's fence that names its blob, before the `blob:` hash.
const SOURCE: &str = "source";

/// The line of a file block's fence that holds its caption.
const CAPTION: &str = "caption";

/* === Public Functions === */

/// The text of a file block for the blob `hash`.
pub fn fence(hash: &str) -> String {
    file_text(hash, "", None)
}

/// The blob hash a file block's text names, or `None` when `text` is not a file block.
pub fn source(text: &str) -> Option<&str> {
    let fence = markup::fence(text).filter(|fence| fence.language == LANGUAGE)?;
    fence.body.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some(SOURCE)).then(|| words.next()).flatten().and_then(|word| markup::blob_refs(word).next())
    })
}

/// The text of a file block for the blob `hash` with `caption` under it; an empty caption writes no
/// caption line, and a caption's line breaks become spaces.
pub fn fence_with(hash: &str, caption: &str) -> String {
    file_text(hash, &single_line(caption), None)
}

/// The caption a file block's text gives its file, or `None` when it gives none.
pub fn caption(text: &str) -> Option<&str> {
    let fence = markup::fence(text).filter(|fence| fence.language == LANGUAGE)?;
    fence.body.lines().find_map(|line| {
        let rest = line.trim_start().strip_prefix(CAPTION)?;
        rest.starts_with(char::is_whitespace).then(|| rest.trim()).filter(|caption| !caption.is_empty())
    })
}

/// The drawing lines in a file block, or `None` when there are none.
pub fn annotations(text: &str) -> Option<String> {
    let fence = markup::fence(text).filter(|fence| fence.language == LANGUAGE)?;
    annotation_body(fence.body)
}

/// Replaces a file block's drawing, ignoring source and caption lines in `body`. A blank body
/// clears the drawing. Returns `None` unless the block names a blob.
pub fn annotate(text: &str, body: &str) -> Option<String> {
    Some(file_text(source(text)?, caption(text).unwrap_or_default(), annotation_body(body)))
}

fn annotation_body(body: &str) -> Option<String> {
    let lines =
        body.lines().filter(|line| !matches!(line.split_whitespace().next(), Some(SOURCE | CAPTION))).collect::<Vec<_>>().join("\n");
    (!lines.trim().is_empty()).then_some(lines)
}

fn single_line(caption: &str) -> String {
    caption.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn file_text(hash: &str, caption: &str, annotations: Option<String>) -> String {
    let mut text = format!("```{LANGUAGE}\n{SOURCE} blob:{hash}\n");
    if !caption.is_empty() {
        text.push_str(CAPTION);
        text.push(' ');
        text.push_str(caption);
        text.push('\n');
    }
    if let Some(body) = annotations {
        text.push_str(&body);
        text.push('\n');
    }
    // Only the Last Backtick Line Can Close a Fence, So Earlier Ones Stay in the Body.
    text.push_str("```");
    text
}

/// Whether `text` is written as a file block, named blob or not.
pub fn is_file_block(text: &str) -> bool {
    markup::fence(text).is_some_and(|fence| fence.language == LANGUAGE)
}

/// The file a file block shows: its row for the blob its text names.
pub fn file_of(node: &Node) -> Option<&File> {
    let hash = source(&node.content)?;
    node.files.iter().find(|file| file.hash == hash)
}

/// The edit that adds a file block for each of `files` under `parent`, after its children, in order.
pub fn insert(graph: &Graph, parent: NodeId, files: Vec<File>) -> Result<InsertFiles, Error> {
    let node = graph.require(parent)?;
    let mut last = node.children.last().and_then(|child| graph.node(*child)).map(|child| child.order.clone());
    let blocks = files
        .into_iter()
        .map(|file| {
            let key = order::between(last.as_deref(), None);
            last = Some(key.clone());
            NewFile {
                block: NodeId::generate(),
                order: key,
                file,
            }
        })
        .collect();
    Ok(InsertFiles { parent, blocks })
}

/// The edit that adds a file block for each of `files` where they were pasted or picked in `block`:
/// in place of `block` when it is an empty leaf, as its first children when its children show, and
/// right after it otherwise. On a page they go after its blocks.
pub fn place(graph: &Graph, block: NodeId, files: Vec<File>) -> Result<PlaceFiles, Error> {
    let node = graph.require(block)?;
    let next_after = |parent: NodeId| -> Result<Option<String>, Error> {
        let siblings = &graph.require(parent)?.children;
        let at = siblings.iter().position(|id| *id == block);
        Ok(at.and_then(|at| siblings.get(at + 1)).and_then(|id| graph.node(*id)).map(|next| next.order.clone()))
    };
    let empty = node.content.trim().is_empty() && node.children.is_empty() && node.files.is_empty() && node.properties.is_empty();
    let (parent, before, after, remove) = match (node.kind, node.parent) {
        (crate::graph::Kind::Block, Some(parent)) if empty => (parent, Some(node.order.clone()), next_after(parent)?, Some(block)),
        (crate::graph::Kind::Block, _) if !node.children.is_empty() && !node.collapsed => {
            let first = node.children.first().and_then(|id| graph.node(*id)).map(|first| first.order.clone());
            (block, None, first, None)
        }
        (crate::graph::Kind::Block, Some(parent)) => (parent, Some(node.order.clone()), next_after(parent)?, None),
        _ => {
            let last = node.children.last().and_then(|id| graph.node(*id)).map(|last| last.order.clone());
            (block, last, None, None)
        }
    };
    let mut previous = before;
    let blocks = files
        .into_iter()
        .map(|file| {
            let key = order::between(previous.as_deref(), after.as_deref());
            previous = Some(key.clone());
            NewFile {
                block: NodeId::generate(),
                order: key,
                file,
            }
        })
        .collect();
    Ok(PlaceFiles { parent, blocks, remove })
}

/// The edit that renames the file of file block `block` to `name` and sets its caption, an empty
/// caption removing it. The file keeps its type; `None` when `block` is not a file block holding
/// its file, or `name` is blank.
pub fn describe(graph: &Graph, block: NodeId, name: &str, caption: &str) -> Option<EditFileBlock> {
    let node = graph.node(block)?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let mut file = file_of(node)?.clone();
    file.name = name.to_owned();
    Some(EditFileBlock {
        block,
        content: file_text(&file.hash, &single_line(caption), annotations(&node.content)),
        file,
    })
}

/// A file no live page uses any more: it sits on a deleted block or page, and nothing live names
/// its blob. Its bytes stay until the graph is next opened past any undo, then wait 30 days in the
/// blob trash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unused {
    pub file: File,

    /// The deleted node that holds the file.
    pub node: NodeId,

    /// The deleted block or page whose undelete brings the file back: the top of what was deleted.
    pub restore: NodeId,

    /// The title of the page it was on, live or deleted, when one is known.
    pub page: Option<String>,
}

/// The unused files of `graph`, one per blob, largest first.
pub fn unused(graph: &Graph) -> Vec<Unused> {
    let live: std::collections::HashSet<&str> = graph
        .nodes
        .values()
        .flat_map(|node| node.files.iter().map(|file| file.hash.as_str()).chain(markup::blob_refs(&node.content)))
        .collect();
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<Unused> = Vec::new();
    for (id, node) in &graph.tombstones {
        if graph.is_project(*id) {
            continue;
        }
        for file in &node.files {
            if live.contains(file.hash.as_str()) || !seen.insert(file.hash.clone()) {
                continue;
            }
            let restore = deleted_root(graph, *id);
            out.push(Unused {
                file: file.clone(),
                node: *id,
                restore,
                page: page_title(graph, *id),
            });
        }
    }
    out.sort_by(|left, right| right.file.size.cmp(&left.file.size).then_with(|| left.file.name.cmp(&right.file.name)));
    out
}

/// The edit that brings unused file `entry` back: undeleting what was deleted with it.
pub fn restore(entry: &Unused) -> crate::edits::Patch {
    crate::edits::Patch {
        ops: vec![crate::edits::Op::Undelete(crate::edits::UndeleteNode { node: entry.restore })],
    }
}

/// The top of the deleted subtree holding tombstone `id`: the first node up whose parent is live.
fn deleted_root(graph: &Graph, id: NodeId) -> NodeId {
    let mut current = id;
    while let Some(parent) = graph.tombstone(current).and_then(|node| node.parent) {
        if graph.tombstone(parent).is_none() {
            break;
        }
        current = parent;
    }
    current
}

/// The title of the page above node `id`, looking through live nodes and tombstones.
fn page_title(graph: &Graph, id: NodeId) -> Option<String> {
    let mut current = id;
    for _ in 0..10_000 {
        let node = graph.node(current).or_else(|| graph.tombstone(current))?;
        if node.kind == crate::graph::Kind::Page {
            return Some(match graph.node(current) {
                Some(_) => graph.page_title(current),
                None => node.name.clone(),
            });
        }
        current = node.parent?;
    }
    None
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "a3f1c2d4e5b6a7980a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f6071";

    #[::core::prelude::v1::test]
    fn file_blocks_name_their_blob() {
        let text = fence(HASH);
        assert_eq!(text, format!("```file\nsource blob:{HASH}\n```"));
        assert_eq!(source(&text), Some(HASH));
        assert!(is_file_block(&text));
        assert_eq!(source("```file\nsource nothing\n```"), None);
        assert!(is_file_block("```file\nsource nothing\n```"));
        assert_eq!(source(&format!("```media\nsource blob:{HASH}\n```")), None);
        assert_eq!(source("plain text"), None);
    }

    #[::core::prelude::v1::test]
    fn captions_sit_on_their_own_line() {
        let text = fence_with(HASH, "  A map\nof the valley ");
        assert_eq!(text, format!("```file\nsource blob:{HASH}\ncaption A map of the valley\n```"));
        assert_eq!(source(&text), Some(HASH));
        assert_eq!(caption(&text), Some("A map of the valley"));
        assert_eq!(fence_with(HASH, " "), fence(HASH));
        assert_eq!(caption(&fence(HASH)), None);
        assert_eq!(caption("```file\ncaptioned\n```"), None);
    }

    #[::core::prelude::v1::test]
    fn annotations_cannot_change_the_file_or_its_caption() {
        let text = fence(HASH);
        let body = format!("  source blob:{}\r\n\tcaption\tFake\n```  \nsize 40 30\n```", "b".repeat(64));
        let written = annotate(&text, &body).unwrap();
        assert_eq!(source(&written), Some(HASH));
        assert_eq!(caption(&written), None);
        assert!(markup::fence(&written).unwrap().closed);
        assert_eq!(annotations(&written).as_deref(), Some("```  \nsize 40 30\n```"));
        assert_eq!(annotate(&written, " \n\t").unwrap(), text);
        assert_eq!(annotations(&text), None);
        assert_eq!(annotations("```file\n \n\t\n```"), None);
        assert_eq!(annotations("```drawing\nsize 40 30\n```"), None);
        assert_eq!(annotate("```file\nsource missing\n```", &body), None);
        assert_eq!(annotate("plain", &body), None);
    }

    #[::core::prelude::v1::test]
    fn annotations_undo_and_survive_renaming() {
        use crate::{Edit, EditBlock};
        use harmos_runtime::state::Invertible;

        let mut graph = Graph::default();
        let block = NodeId(2);
        let mut node = Node::block(NodeId(1), fence(HASH));
        node.files.push(File {
            id: crate::FileId(1),
            hash: HASH.into(),
            name: "map.png".into(),
            mime: "image/png".into(),
            size: 42,
        });
        graph.nodes.insert(block, node);
        Edit::from(describe(&graph, block, "map.png", "A map").unwrap()).commit_to(&mut graph).unwrap();
        let node = graph.node(block).unwrap();
        let original = node.content.clone();
        let files = node.files.clone();
        let body = "size 4000 3000\npen red 12 100,100 200,200";
        let edit = Edit::from(EditBlock {
            block,
            content: annotate(&original, body).unwrap(),
        });
        let undo = edit.inverse(&graph);
        edit.commit_to(&mut graph).unwrap();
        let node = graph.node(block).unwrap();
        assert_eq!(node.files, files);
        assert_eq!(file_of(node), files.first());
        assert_eq!(source(&node.content), Some(HASH));
        assert_eq!(caption(&node.content), Some("A map"));
        assert_eq!(annotations(&node.content).as_deref(), Some(body));
        undo.commit_to(&mut graph).unwrap();
        assert_eq!(graph.node(block).unwrap().content, original);
        assert_eq!(graph.node(block).unwrap().files, files);

        edit.commit_to(&mut graph).unwrap();
        Edit::from(describe(&graph, block, "route.png", "The\nroute").unwrap()).commit_to(&mut graph).unwrap();
        let node = graph.node(block).unwrap();
        assert_eq!(file_of(node).unwrap().name, "route.png");
        assert_eq!(node.content, format!("```file\nsource blob:{HASH}\ncaption The route\n{body}\n```"));
    }

    #[::core::prelude::v1::test]
    fn pasted_files_take_an_empty_blocks_place_or_follow_the_block() {
        use crate::{CreatePage, Edit, EditBlock, InsertBlock};
        let mut graph = Graph::default();
        let (page, first, empty, last) = (NodeId::generate(), NodeId::generate(), NodeId::generate(), NodeId::generate());
        Edit::from(CreatePage {
            page,
            title: "Photos".into(),
            journal: None,
            block: first,
        })
        .commit_to(&mut graph)
        .unwrap();
        Edit::from(EditBlock { block: first, content: "First".into() }).commit_to(&mut graph).unwrap();
        let order = |graph: &Graph, at: usize| graph.order_at(page, at, None);
        for (id, content) in [(empty, ""), (last, "Last")] {
            let len = graph.node(page).unwrap().children.len();
            let edit = InsertBlock {
                block: id,
                parent: page,
                order: order(&graph, len),
                content: content.into(),
            };
            Edit::from(edit).commit_to(&mut graph).unwrap();
        }
        let file = |hash: char| File {
            id: crate::graph::FileId::generate(),
            hash: std::iter::repeat_n(hash, 64).collect(),
            name: format!("{hash}.png"),
            mime: "image/png".into(),
            size: 1,
        };
        // An Empty Block Gives Way to the Files, at Its Own Level.
        let edit = place(&graph, empty, vec![file('a'), file('b')]).unwrap();
        assert_eq!((edit.parent, edit.remove), (page, Some(empty)));
        Edit::from(edit).commit_to(&mut graph).unwrap();
        let children = graph.node(page).unwrap().children.clone();
        assert_eq!(children.len(), 4);
        assert_eq!((children[0], children[3]), (first, last));
        assert!(graph.node(empty).is_none());
        assert!(children[1..3].iter().all(|id| graph.node(*id).is_some_and(|node| file_of(node).is_some())));
        // A Block With Text Keeps It, and the File Follows at Its Level.
        let edit = place(&graph, first, vec![file('c')]).unwrap();
        assert_eq!((edit.parent, edit.remove), (page, None));
        let added = edit.blocks[0].block;
        Edit::from(edit).commit_to(&mut graph).unwrap();
        assert_eq!(graph.node(page).unwrap().children[1], added);
        // Renaming and Captioning Is One Edit That Keeps the Blob.
        let edit = describe(&graph, added, " shot.png ", "The view").unwrap();
        Edit::from(edit).commit_to(&mut graph).unwrap();
        let node = graph.node(added).unwrap();
        assert_eq!(file_of(node).map(|file| file.name.as_str()), Some("shot.png"));
        assert_eq!(caption(&node.content), Some("The view"));
        assert!(describe(&graph, added, "  ", "").is_none());
        assert!(describe(&graph, last, "x.png", "").is_none());
    }

    #[test]
    fn deleted_files_nothing_else_uses_are_unused_and_restorable() {
        use crate::{DeleteBlock, Edit};
        let mut graph = Graph::default();
        graph.nodes.insert(NodeId(1), Node::page("Photos", None));
        let file = |hash: char, size: u64| File {
            id: crate::FileId(size as u128),
            hash: hash.to_string().repeat(64),
            name: format!("{hash}.png"),
            mime: "image/png".into(),
            size,
        };
        for (id, content, attached) in [(2, "holder", Some(file('a', 10))), (3, "kept", Some(file('b', 20))), (4, "names blob:", None)] {
            let mut node = Node::block(NodeId(1), content);
            node.order = order::between(None, None);
            if let Some(attached) = attached {
                node.files.push(attached);
            }
            graph.nodes.insert(NodeId(id), node);
            graph.attach(NodeId(1), NodeId(id));
        }
        graph.nodes.get_mut(&NodeId(4)).unwrap().content = format!("names blob:{}", "b".repeat(64));
        for block in [2, 3] {
            Edit::from(DeleteBlock { block: NodeId(block) }).commit_to(&mut graph).unwrap();
        }
        let found = unused(&graph);
        assert_eq!(found.len(), 1, "a blob live text still names is in use");
        assert_eq!((found[0].file.name.as_str(), found[0].restore, found[0].page.as_deref()), ("a.png", NodeId(2), Some("Photos")));
        Edit::from(restore(&found[0])).commit_to(&mut graph).unwrap();
        assert!(graph.node(NodeId(2)).is_some() && unused(&graph).is_empty());
    }
}
