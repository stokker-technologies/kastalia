/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Page layouts: an outline of bullets, the default, or a document of paragraphs for long-form
// writing, set by one page property.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Local Imports
use crate::edits::SetProperty;
use crate::graph::{Graph, Kind, Node, NodeId, Property, PropertyKind};

/* === Constants === */

/// The page property choosing how its blocks are laid out: `document` shows them as paragraphs,
/// without bullets or nesting guides, as PDF export prints them; anything else, or none, is an outline.
pub const LAYOUT: &str = "layout";

/// The [`LAYOUT`] value for long-form pages.
pub const DOCUMENT: &str = "document";

/* === Implementations === */

impl Graph {
    /// Whether the block or page `id` is on a document page.
    pub fn in_document(&self, id: NodeId) -> bool {
        self.page_of(id).and_then(|page| self.node(page)).is_some_and(is_document)
    }
}

/* === Public Functions === */

/// Whether `node` is a page laid out as a document.
pub fn is_document(node: &Node) -> bool {
    node.kind == Kind::Page && node.properties.get(LAYOUT).is_some_and(|property| property.value.trim().eq_ignore_ascii_case(DOCUMENT))
}

/// The edit that lays `page` out as a document, or as an outline again with `false`.
pub fn set_document(page: NodeId, document: bool) -> SetProperty {
    SetProperty {
        node: page,
        key: LAYOUT.to_owned(),
        value: document.then(|| Property {
            kind: PropertyKind::Text,
            value: DOCUMENT.to_owned(),
        }),
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edits::Edit;

    #[test]
    fn a_page_flag_makes_its_blocks_a_document() {
        let mut graph = Graph::default();
        graph.nodes.insert(
            NodeId(1),
            Node {
                children: vec![NodeId(2)],
                ..Node::page("Essay", None)
            },
        );
        graph.nodes.insert(
            NodeId(2),
            Node {
                children: vec![NodeId(3)],
                ..Node::block(NodeId(1), "Opening")
            },
        );
        graph.nodes.insert(NodeId(3), Node::block(NodeId(2), "Aside"));
        assert!(!graph.in_document(NodeId(3)));
        Edit::from(set_document(NodeId(1), true)).commit_to(&mut graph).unwrap();
        assert!(graph.in_document(NodeId(1)) && graph.in_document(NodeId(3)), "nested blocks follow their page");
        Edit::from(set_document(NodeId(1), false)).commit_to(&mut graph).unwrap();
        assert!(!graph.in_document(NodeId(2)));
        assert!(!graph.node(NodeId(1)).unwrap().properties.contains_key(LAYOUT), "an outline is the default, so the flag goes");
    }
}
