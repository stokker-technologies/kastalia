/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Page layouts: an outline of bullets, the default, or a document of paragraphs for long-form
// writing, set by one page property. Also where a figure block, a diagram, drawing or image, sits
// across its column: one block property holding a Typst alignment. Without it diagrams and
// drawings are centred and images are on the left. The page and PDF export (which wraps the figure
// in `#align(..)`) both read it here, so they place it alike.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Local Imports
use crate::edits::SetProperty;
use crate::file_block;
use crate::graph::{Graph, Kind, Node, NodeId, Property, PropertyKind};
use crate::markup;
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

/// The block property placing a figure across its column, holding the Typst alignment `left`,
/// `center` or `right`; without it a diagram or drawing is centred and an image is on the left.
pub const ALIGN: &str = "align";

/// Whether `key` is a setting the app's own controls own, rather than a free attribute.
pub fn is_setting(key: &str) -> bool {
    matches!(key, LAYOUT | COLLAPSE | EXPORT_TEMPLATE | ALIGN | PUBLIC)
}

/* === Enums === */

/// Where a figure sits across its column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Align {
    Left,
    #[default]
    Center,
    Right,
}

impl Align {
    pub const ALL: [Self; 3] = [Self::Left, Self::Center, Self::Right];

    /// The Typst alignment, as `#align(..)` takes it and the [`ALIGN`] property stores it.
    pub fn typst(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
        }
    }

    /// The alignment a stored value names; Typst's `start` and `end` read as left and right.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "left" | "start" => Some(Self::Left),
            "center" | "centre" => Some(Self::Center),
            "right" | "end" => Some(Self::Right),
            _ => None,
        }
    }
}

/* === Implementations === */

impl Graph {
    /// Whether the block or page `id` is on a document page.
    pub fn in_document(&self, id: NodeId) -> bool {
        self.page_of(id).and_then(|page| self.node(page)).is_some_and(is_document)
    }
}

/* === Public Functions === */

/// Where the figure block `node` sits: as its [`ALIGN`] property says, or else centred for a
/// diagram or drawing and left for an image.
pub fn align(node: &Node) -> Align {
    let set = node.properties.get(ALIGN).and_then(|property| Align::parse(&property.value));
    set.unwrap_or_else(|| {
        let drawn = !file_block::is_file_block(&node.content) && markup::fence(&node.content).is_some();
        if drawn { Align::Center } else { Align::Left }
    })
}

/// The edit that places the figure `block` at `align`. The choice is stored even when it is the
/// default, so it stays as set.
pub fn set_align(block: NodeId, align: Align) -> SetProperty {
    SetProperty {
        node: block,
        key: ALIGN.to_owned(),
        value: Some(Property {
            kind: PropertyKind::Text,
            value: align.typst().to_owned(),
        }),
    }
}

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
    fn diagrams_and_drawings_are_centred_and_images_left_unless_set() {
        let mut graph = Graph::default();
        graph.nodes.insert(NodeId(1), Node::page("Diagrams", None));
        graph.nodes.insert(NodeId(2), Node::block(NodeId(1), "```d2\na -> b\n```"));
        assert_eq!(align(graph.node(NodeId(2)).unwrap()), Align::Center);
        Edit::from(set_align(NodeId(2), Align::Right)).commit_to(&mut graph).unwrap();
        assert_eq!(align(graph.node(NodeId(2)).unwrap()), Align::Right);
        assert_eq!(graph.node(NodeId(2)).unwrap().properties[ALIGN].value, "right");
        Edit::from(set_align(NodeId(2), Align::Center)).commit_to(&mut graph).unwrap();
        assert_eq!(graph.node(NodeId(2)).unwrap().properties[ALIGN].value, "center", "a choice is stored even when it is the default");
        graph.nodes.insert(NodeId(3), Node::block(NodeId(1), "```drawing\nsize 400 120\n```"));
        assert_eq!(align(graph.node(NodeId(3)).unwrap()), Align::Center);
        graph.nodes.insert(NodeId(4), Node::block(NodeId(1), format!("#file(\"blob:{}\", name: \"a.png\", size: 1)", "a".repeat(64))));
        assert_eq!(align(graph.node(NodeId(4)).unwrap()), Align::Left, "images start on the left");
        Edit::from(set_align(NodeId(4), Align::Center)).commit_to(&mut graph).unwrap();
        assert_eq!(align(graph.node(NodeId(4)).unwrap()), Align::Center);
        assert_eq!(Align::parse(" Start "), Some(Align::Left));
        assert_eq!(Align::parse("top"), None);
        assert!(is_setting(ALIGN));
    }
}
