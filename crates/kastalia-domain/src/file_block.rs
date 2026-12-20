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
//     ```
//
// Pasting or dropping files adds one file block per file under the block they land on, in one
// `InsertFiles` edit. The app shows each by its type, and the file blocks under one parent as a
// gallery. A file block moves, nests, references, embeds and exports like any other block.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use crate::edits::{InsertFiles, NewFile};
use crate::error::Error;
use crate::graph::{File, Graph, Node, NodeId};
use crate::markup;
use crate::order;

/* === Constants === */

/// The fence language of a file block.
pub const LANGUAGE: &str = "file";

/// The line of a file block's fence that names its blob, before the `blob:` hash.
const SOURCE: &str = "source";

/* === Public Functions === */

/// The text of a file block for the blob `hash`.
pub fn fence(hash: &str) -> String {
    format!("```{LANGUAGE}\n{SOURCE} blob:{hash}\n```")
}

/// The blob hash a file block's text names, or `None` when `text` is not a file block.
pub fn source(text: &str) -> Option<&str> {
    let fence = markup::fence(text).filter(|fence| fence.language == LANGUAGE)?;
    fence.body.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some(SOURCE)).then(|| words.next()).flatten().and_then(|word| markup::blob_refs(word).next())
    })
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
