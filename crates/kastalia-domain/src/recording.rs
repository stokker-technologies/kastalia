/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Recordings and the timestamps that name them.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use crate::{File, Graph, Kind, Node, NodeId, file_block};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/// The recording to play or the reason no recording was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binding {
    Recording(NodeId),
    MissingTarget,
    NotRecording,
    NoRecording,
}

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// The first audio or video file in a block.
pub fn recording_of(node: &Node) -> Option<File> {
    let files = if node.kind == Kind::Block { file_block::files(node) } else { Vec::new() };
    files.into_iter().find(|file| {
        file.media_type().split_once('/').is_some_and(|(kind, _)| kind.eq_ignore_ascii_case("audio") || kind.eq_ignore_ascii_case("video"))
    })
}

/// Whether a live node is a block holding audio or video.
pub fn is_recording(node: &Node) -> bool {
    recording_of(node).is_some()
}

/// Resolves a timestamp in `block`, to the recording beside it in the block first. Only an explicit reference can leave the page.
pub fn bind(graph: &Graph, block: NodeId, target: Option<NodeId>) -> Binding {
    if let Some(id) = target {
        return match graph.node(id) {
            None => Binding::MissingTarget,
            Some(node) if is_recording(node) => Binding::Recording(id),
            Some(_) => Binding::NotRecording,
        };
    }
    let Some(page) = graph.page_of(block) else { return Binding::NoRecording };
    if graph.node(block).is_some_and(is_recording) {
        return Binding::Recording(block);
    }
    let mut current = block;
    while let Some(parent) = graph.node(current).and_then(|node| node.parent) {
        if graph.node(parent).is_some_and(is_recording) {
            return Binding::Recording(parent);
        }
        current = parent;
    }

    // Walk Even Folded Branches, Stopping Before the Timestamp Itself
    let mut preceding = Binding::NoRecording;
    let mut stack = vec![page];
    while let Some(id) = stack.pop() {
        if id == block {
            return preceding;
        }
        if let Some(node) = graph.node(id) {
            if is_recording(node) {
                preceding = Binding::Recording(id);
            }
            stack.extend(node.children.iter().rev());
        }
    }
    Binding::NoRecording
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FileId;
    use crate::edits::{CreatePage, DeleteBlock, Edit, InsertBlock, MoveBlock, SetCollapsed};

    fn file(graph: &mut Graph, parent: NodeId, mime: &str) -> NodeId {
        let file = File {
            id: FileId::generate(),
            hash: "ab".repeat(32),
            name: "clip.FLAC".into(),
            mime: mime.into(),
            size: 1,
        };
        let insert = file_block::insert(graph, parent, vec![file]).unwrap();
        let block = insert.blocks[0].block;
        Edit::from(insert).commit_to(graph).unwrap();
        block
    }

    fn insert(graph: &mut Graph, parent: NodeId, content: &str) -> NodeId {
        let block = NodeId::generate();
        let order = graph.order_at(parent, graph.node(parent).unwrap().children.len(), None);
        Edit::from(InsertBlock {
            block,
            parent,
            order,
            content: content.into(),
        })
        .commit_to(graph)
        .unwrap();
        block
    }

    #[test]
    fn generic_files_use_the_name_without_changing_the_row() {
        let mut graph = Graph::default();
        let page = NodeId(1);
        Edit::from(CreatePage {
            page,
            title: "Audio".into(),
            journal: None,
            block: NodeId(2),
        })
        .commit_to(&mut graph)
        .unwrap();
        let audio = file(&mut graph, page, "Application/Octet-Stream");
        let note = insert(&mut graph, page, "#time(00:03)");
        assert_eq!(bind(&graph, note, None), Binding::Recording(audio));
        let mut row = file_block::file_of(graph.node(audio).unwrap()).unwrap();
        assert_eq!(row.media_type(), "audio/flac");
        assert_eq!(row.mime, "Application/Octet-Stream");
        row.mime = "text/plain".into();
        assert_eq!(row.media_type(), "text/plain");
        row.mime.clear();
        assert_eq!(row.media_type(), "audio/flac");
        row.name = "clip.unknown".into();
        assert_eq!(row.media_type(), "application/octet-stream");
    }

    #[test]
    fn timestamps_follow_ancestors_then_page_order() {
        let mut graph = Graph::default();
        let page = NodeId(1);
        let other = NodeId(11);
        for (page, title, block) in [(page, "Notes", NodeId(2)), (NodeId(10), "Other", other)] {
            Edit::from(CreatePage {
                page,
                title: title.into(),
                journal: None,
                block,
            })
            .commit_to(&mut graph)
            .unwrap();
        }
        let audio = file(&mut graph, page, "AuDiO/mpeg");
        let first = insert(&mut graph, audio, "#time(00:18)");
        let second = insert(&mut graph, audio, "#time(03:42)");
        let deep = insert(&mut graph, second, "#time(04:15)");
        let discussion = insert(&mut graph, page, "Discussion");
        let note = insert(&mut graph, discussion, "#time(12:30)");
        let video = file(&mut graph, page, "VIDEO/mp4");
        let child = insert(&mut graph, video, "#time(00:30)");
        let image = file(&mut graph, page, "image/png");
        let missing = insert(&mut graph, page, &format!("```file\nsource blob:{}\n```", "ab".repeat(32)));
        let last = insert(&mut graph, page, "#time(1:00)");

        assert_eq!(graph.ref_text(first).as_deref(), Some("0:18"));
        assert_eq!(bind(&graph, NodeId(2), None), Binding::NoRecording);
        for id in [audio, first, second, deep, note] {
            assert_eq!(bind(&graph, id, None), Binding::Recording(audio));
        }
        for id in [video, child, last] {
            assert_eq!(bind(&graph, id, None), Binding::Recording(video));
        }
        assert_eq!(bind(&graph, other, None), Binding::NoRecording);
        assert_eq!(bind(&graph, other, Some(video)), Binding::Recording(video));
        for id in [discussion, image, missing, page] {
            assert_eq!(bind(&graph, note, Some(id)), Binding::NotRecording);
        }
        assert_eq!(bind(&graph, note, Some(NodeId(99))), Binding::MissingTarget);

        let nested = file(&mut graph, first, "audio/ogg");
        let inside = insert(&mut graph, nested, "#time(02:10)");
        Edit::from(SetCollapsed { block: audio, collapsed: true }).commit_to(&mut graph).unwrap();
        assert_eq!(bind(&graph, inside, None), Binding::Recording(nested));
        assert_eq!(bind(&graph, deep, None), Binding::Recording(audio));
        assert_eq!(bind(&graph, note, None), Binding::Recording(nested));
        let order = graph.order_at(video, 0, Some(note));
        Edit::from(MoveBlock { block: note, parent: video, order }).commit_to(&mut graph).unwrap();
        assert_eq!(bind(&graph, note, None), Binding::Recording(video));
        Edit::from(DeleteBlock { block: video }).commit_to(&mut graph).unwrap();
        assert_eq!(bind(&graph, last, Some(video)), Binding::MissingTarget);
        assert_eq!(bind(&graph, last, None), Binding::Recording(nested));
    }
}
