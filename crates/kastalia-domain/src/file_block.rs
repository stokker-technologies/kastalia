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
}
