/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! A highlight is an ordinary quoted block with a versioned anchor. Its source
//! is the file block, so a move or a deletion of the source leaves the quote intact.

/* === Imports === */

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::edits::{CreateNode, Edit, Op, Patch, SetProperty, SetValue};
use crate::error::Error;
use crate::graph::{Graph, Kind, Node, NodeId, Property, PropertyKind};
use crate::markup;

/* === Constants === */

/// The page property naming the file block a book page belongs to.
pub const BOOK: &str = "book";
/// The block property holding a highlight's anchor.
pub const HIGHLIGHT: &str = "highlight";
/// The block property naming the file block a highlight marks.
pub const SOURCE: &str = "highlight-source";
/// Internal properties omitted when exporting a book page and its highlights.
pub const BOOKKEEPING: [&str; 3] = [BOOK, HIGHLIGHT, SOURCE];
const COLOR: &str = "color";

/* === Structs === */

/// Location and surrounding text of a PDF passage.
#[derive(Clone, Debug, PartialEq)]
pub struct Anchor {
    /// SHA-256 of the highlighted file.
    pub hash: String,
    /// Zero-based page number.
    pub page: usize,
    /// Displayed points from the top left, in pairs ordered TL, TR, BR, BL as read.
    pub quads: Vec<[f32; 8]>,
    /// The unescaped passage.
    pub exact: String,
    /// Text immediately before the passage.
    pub prefix: String,
    /// Text immediately after the passage.
    pub suffix: String,
}

// The format discriminates location schemes. Reserve "epub" for spine href and offsets.
#[derive(Serialize, Deserialize)]
struct Record {
    v: u32,
    format: String,
    hash: String,
    page: usize,
    quads: Vec<[f32; 8]>,
    quote: Quote,
}

#[derive(Serialize, Deserialize)]
struct Quote {
    exact: String,
    prefix: String,
    suffix: String,
}

/* === Enums === */

/// The highlight palette stored in the colour property.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Color {
    /// Yellow marker.
    Yellow,
    /// Green marker.
    Green,
    /// Blue marker.
    Blue,
    /// Pink marker.
    Pink,
    /// Purple marker.
    Purple,
}

/* === Implementations === */

impl Anchor {
    /// Encodes this anchor as a version-one PDF property value.
    pub fn to_json(&self) -> String {
        let record = Record {
            v: 1,
            format: "pdf".into(),
            hash: self.hash.clone(),
            page: self.page,
            quads: self.quads.clone(),
            quote: Quote {
                exact: self.exact.clone(),
                prefix: self.prefix.clone(),
                suffix: self.suffix.clone(),
            },
        };
        serde_json::to_string(&record).expect("a PDF anchor contains only JSON values")
    }

    /// Reads known PDF anchors, leaving other formats and versions alone.
    pub fn parse(json: &str) -> Option<Anchor> {
        let record: Record = serde_json::from_str(json).ok()?;
        if record.v != 1 || record.format != "pdf" || !record.quads.iter().flatten().all(|v| v.is_finite()) {
            return None;
        }
        Some(Self {
            hash: record.hash,
            page: record.page,
            quads: record.quads,
            exact: record.quote.exact,
            prefix: record.quote.prefix,
            suffix: record.quote.suffix,
        })
    }
}

impl Color {
    /// All marker colours in palette order.
    pub const ALL: [Self; 5] = [Self::Yellow, Self::Green, Self::Blue, Self::Pink, Self::Purple];

    /// Stable spelling in a text property.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Blue => "blue",
            Self::Pink => "pink",
            Self::Purple => "purple",
        }
    }

    /// Reads a stored colour.
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == value)
    }
}

/* === Public Functions === */

/// The book page for a file block, if one exists.
pub fn book_page(graph: &Graph, file_block: NodeId) -> Option<NodeId> {
    graph.visible_nodes().find_map(|(&id, node)| (node.kind == Kind::Page && link(node, BOOK) == Some(file_block)).then_some(id))
}

/// All live highlights of this file block, wherever moved, in page and vertical order.
pub fn highlights(graph: &Graph, file_block: NodeId) -> Vec<(NodeId, Anchor, Color)> {
    let mut found: Vec<_> = graph
        .visible_nodes()
        .filter_map(|(&id, node)| {
            if link(node, SOURCE)? != file_block {
                return None;
            }
            let (anchor, color, _) = of(node)?;
            Some((id, anchor, color))
        })
        .collect();
    let top = |a: &Anchor| a.quads.iter().flat_map(|q| [q[1], q[3], q[5], q[7]]).fold(f32::INFINITY, f32::min);
    found.sort_by(|(_, a, _), (_, b, _)| a.page.cmp(&b.page).then_with(|| top(a).total_cmp(&top(b))));
    found
}

/// The anchor, colour and source of a highlight block.
pub fn of(node: &Node) -> Option<(Anchor, Color, NodeId)> {
    if node.kind != Kind::Block {
        return None;
    }
    let anchor = Anchor::parse(value(node, HIGHLIGHT, PropertyKind::Text)?)?;
    let color = Color::parse(value(node, COLOR, PropertyKind::Text)?)?;
    Some((anchor, color, link(node, SOURCE)?))
}

/// Appends a quoted block, creating its book page in the same undoable edit when needed.
pub fn add(graph: &Graph, file_block: NodeId, file_name: &str, anchor: Anchor, color: Color) -> Result<(Edit, NodeId), Error> {
    graph.require_block(file_block)?;
    if graph.is_project(file_block) {
        return Err(Error::Project);
    }
    let mut ops = Vec::new();
    let page = match book_page(graph, file_block) {
        Some(id) => id,
        None => {
            let id = NodeId::generate();
            ops.push(Op::Create(CreateNode {
                id,
                kind: Kind::Page,
                title: book_title(graph, file_name)?,
                parent: None,
                order: String::new(),
                content: String::new(),
                journal: None,
            }));
            ops.push(property(id, BOOK, PropertyKind::Node, file_block.to_string()));
            id
        }
    };
    let id = NodeId::generate();
    let index = graph.node(page).map_or(0, |node| node.children.len());
    ops.push(Op::Create(CreateNode {
        id,
        kind: Kind::Block,
        parent: Some(page),
        order: graph.order_at(page, index, None),
        title: String::new(),
        content: markup::escape(&anchor.exact),
        journal: None,
    }));
    ops.push(property(id, HIGHLIGHT, PropertyKind::Text, anchor.to_json()));
    ops.push(property(id, SOURCE, PropertyKind::Node, file_block.to_string()));
    ops.push(property(id, COLOR, PropertyKind::Text, color.as_str().into()));
    Ok((Patch { ops }.into(), id))
}

/// Changes only the colour property of a highlight.
pub fn recolor(graph: &Graph, highlight: NodeId, color: Color) -> Result<Edit, Error> {
    of(graph.require_block(highlight)?).ok_or(Error::NotAHighlight(highlight))?;
    Ok(SetProperty {
        node: highlight,
        key: COLOR.into(),
        value: Some(Property {
            kind: PropertyKind::Text,
            value: color.as_str().into(),
        }),
    }
    .into())
}

/* === Private Functions === */

fn value<'a>(node: &'a Node, key: &str, kind: PropertyKind) -> Option<&'a str> {
    let property = node.properties.get(key)?;
    (property.kind == kind).then_some(&property.value)
}

fn link(node: &Node, key: &str) -> Option<NodeId> {
    NodeId::parse(value(node, key, PropertyKind::Node)?)
}

fn property(node: NodeId, key: &str, kind: PropertyKind, value: String) -> Op {
    Op::Value(SetValue {
        node,
        key: key.into(),
        value: Some(Property { kind, value }),
    })
}

fn book_title(graph: &Graph, file_name: &str) -> Result<String, Error> {
    let stem = Path::new(file_name).file_stem().and_then(|s| s.to_str()).unwrap_or_default().trim();
    if stem.is_empty() {
        return Err(Error::EmptyTitle);
    }
    let mut title = stem.to_owned();
    let mut n = 2;
    while graph.find_page(&title).is_some() {
        title = format!("{stem} ({n})");
        n += 1;
    }
    Ok(title)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CreatePage, DeleteBlock, MoveBlock, graph, layout, metadata, namespace, plugin, task};

    const SOURCE_ID: NodeId = NodeId(2);

    fn graph() -> Graph {
        let mut graph = Graph::default();
        Edit::from(CreatePage {
            page: NodeId(1),
            title: "Book".into(),
            journal: None,
            block: SOURCE_ID,
        })
        .commit_to(&mut graph)
        .unwrap();
        graph
    }

    fn anchor(page: usize, y: f32) -> Anchor {
        Anchor {
            hash: "ab".repeat(32),
            page,
            quads: vec![[0., y, 20., y, 20., y + 10., 0., y + 10.]],
            exact: r"*bold* _em_ #tag $a$ [[Page]] \\ \* @name".into(),
            prefix: "before ".into(),
            suffix: " after".into(),
        }
    }

    fn append(graph: &mut Graph, page: usize, y: f32) -> NodeId {
        let (edit, id) = add(graph, SOURCE_ID, "book.pdf", anchor(page, y), Color::Pink).unwrap();
        edit.commit_to(graph).unwrap();
        id
    }

    #[test]
    fn only_known_pdf_anchors_round_trip() {
        let a = anchor(12, 22.5);
        let json = a.to_json();
        let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["quote"]["exact"], a.exact);
        assert_eq!(value["quads"][0][1], 22.5);
        assert_eq!(Anchor::parse(&json), Some(a));
        value["v"] = 2.into();
        assert_eq!(Anchor::parse(&value.to_string()), None);
        assert_eq!(Anchor::parse(&json.replace("pdf", "epub")), None);
        assert_eq!(Anchor::parse("bad"), None);
    }

    #[test]
    fn one_book_page_literal_quotes_and_ordinary_deletion() {
        let mut graph = graph();
        let first = append(&mut graph, 3, 4.);
        let page = book_page(&graph, SOURCE_ID).unwrap();
        let second = append(&mut graph, 1, 8.);
        assert_eq!(graph.pages().len(), 2);
        assert_eq!(graph.page_title(page), "book (2)");
        assert_eq!(graph.node(page).unwrap().children, [first, second]);
        let block = graph.node(first).unwrap();
        assert_eq!(markup::plain(&block.content), anchor(3, 4.).exact);
        assert!(markup::references(&block.content).is_empty());
        recolor(&graph, first, Color::Green).unwrap().commit_to(&mut graph).unwrap();
        assert_eq!(of(graph.node(first).unwrap()), Some((anchor(3, 4.), Color::Green, SOURCE_ID)));
        for block in [SOURCE_ID, second] {
            Edit::from(DeleteBlock { block }).commit_to(&mut graph).unwrap();
        }
        assert_eq!(book_page(&graph, SOURCE_ID), Some(page));
        assert_eq!(highlights(&graph, SOURCE_ID), [(first, anchor(3, 4.), Color::Green)]);
    }

    #[test]
    fn moved_quotes_still_sort_by_page_and_top() {
        let mut graph = graph();
        let last = append(&mut graph, 9, 1.);
        let middle = append(&mut graph, 2, 99.);
        let first = append(&mut graph, 2, 45.);
        let parent = NodeId(1);
        Edit::from(MoveBlock {
            block: first,
            parent,
            order: graph.order_at(parent, 1, None),
        })
        .commit_to(&mut graph)
        .unwrap();
        let order: Vec<_> = highlights(&graph, SOURCE_ID).into_iter().map(|entry| entry.0).collect();
        assert_eq!(order, [first, middle, last]);
    }

    #[test]
    fn keys_are_distinct_from_existing_properties() {
        let existing = [
            graph::FAVORITE,
            crate::alias::ALIAS,
            crate::label::LABEL,
            namespace::PARENT,
            metadata::DESCRIPTION,
            metadata::TAGS,
            task::STATUS,
            task::PRIORITY,
            task::SCHEDULED,
            task::DEADLINE,
            task::REPEAT,
            task::COMPLETED,
            task::LOGBOOK,
            task::STATUSES,
            layout::LAYOUT,
            layout::COLLAPSE,
            layout::EXPORT_TEMPLATE,
            layout::ALIGN,
            crate::tag::TAG,
            crate::template::TEMPLATE,
        ];
        let keys = [BOOK, HIGHLIGHT, SOURCE, COLOR];
        for (i, key) in keys.iter().enumerate() {
            assert!(!keys[..i].contains(key));
            assert!(!existing.contains(key) && !plugin::reserved(key));
        }
    }
}
