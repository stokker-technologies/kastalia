/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Page layouts: an outline of bullets, the default, or a document of paragraphs for long-form
// writing, set by one page property. Also how far a figure block, a diagram, drawing or image, is
// enlarged to fill its column, on the page and in exports alike.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Local Imports
use crate::edits::SetProperty;
use crate::graph::{Graph, Kind, Node, NodeId, Property, PropertyKind};
use crate::website::PUBLIC;

/* === Constants === */

/// The page property choosing how its blocks are laid out: `document` shows them as paragraphs,
/// without bullets or nesting guides, as PDF export prints them; anything else, or none, is an outline.
pub const LAYOUT: &str = "layout";

/// The [`LAYOUT`] value for long-form pages.
pub const DOCUMENT: &str = "document";

/// The page property overriding the app's Collapse Blocks by Default for one page: [`COLLAPSED`]
/// folds its blocks when it opens, [`EXPANDED`] never does, and none follows the app setting.
pub const COLLAPSE: &str = "collapse";

/// The [`COLLAPSE`] value that folds a page's blocks when it opens.
pub const COLLAPSED: &str = "collapsed";

/// The [`COLLAPSE`] value that leaves a page's blocks as they are when it opens.
pub const EXPANDED: &str = "expanded";

/// The page property naming the PDF export template for one page, instead of the app's.
pub const EXPORT_TEMPLATE: &str = "export-template";

/// The [`EXPORT_TEMPLATE`] value for the built-in template.
pub const BUILT_IN_TEMPLATE: &str = "built-in";

/// The block property that placed a figure across its column in versions up to 0.1.11, `left`, `center`
/// or `right`. Figures fill their column now, so it does nothing, and is kept out of sight.
pub const ALIGN: &str = "align";

/// How many times its own size a diagram or image is enlarged at most to fill its column, so a small
/// picture is not blown up until it blurs.
pub const MAX_GROWTH: f32 = 3.;

/// Whether `key` is a setting the app's own controls own, rather than a free attribute.
pub fn is_setting(key: &str) -> bool {
    matches!(key, LAYOUT | COLLAPSE | EXPORT_TEMPLATE | ALIGN | PUBLIC)
}

/* === Implementations === */

impl Graph {
    /// Whether the block or page `id` is on a document page.
    pub fn in_document(&self, id: NodeId) -> bool {
        self.page_of(id).and_then(|page| self.node(page)).is_some_and(is_document)
    }
}

/* === Public Functions === */

/// Whether `node`'s blocks fold when it opens: `Some` when the page says so, `None` to follow the app.
pub fn collapse(node: &Node) -> Option<bool> {
    match node.properties.get(COLLAPSE).map(|property| property.value.trim().to_ascii_lowercase()) {
        Some(value) if value == COLLAPSED => Some(true),
        Some(value) if value == EXPANDED => Some(false),
        _ => None,
    }
}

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

    #[test]
    fn the_old_placement_of_a_figure_stays_out_of_sight() {
        assert!(is_setting("align"), "graphs from versions up to 0.1.11 hold it");
    }
}
