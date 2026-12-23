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

/// Location and surrounding text of a PDF or EPUB passage.
#[derive(Clone, Debug, PartialEq)]
pub struct Anchor {
    /// Interpretation of the location fields.
    pub format: Format,
    /// SHA-256 of the highlighted file.
    pub hash: String,
    /// Zero-based PDF page or EPUB spine index.
    pub page: usize,
    /// Inclusive Unicode scalar offset in canonical chapter text, zero for PDF.
    pub start: usize,
    /// Exclusive Unicode scalar offset in canonical chapter text, zero for PDF.
    pub end: usize,
    /// PDF points from the top left, in pairs ordered TL, TR, BR, BL as read. Empty for EPUB.
    pub quads: Vec<[f32; 8]>,
    /// The unescaped passage.
    pub exact: String,
    /// Text immediately before the passage.
    pub prefix: String,
    /// Text immediately after the passage.
    pub suffix: String,
}

#[derive(Serialize, Deserialize)]
struct Record {
    v: u32,
    format: Format,
    hash: String,
    page: usize,
    quads: Vec<[f32; 8]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    start: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end: Option<usize>,
    quote: Quote,
}

#[derive(Serialize, Deserialize)]
struct Quote {
    exact: String,
    prefix: String,
    suffix: String,
}

/* === Enums === */

/// Location scheme stored in a highlight property.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    /// Positioned page text.
    Pdf,
    /// Reflowable chapter text.
    Epub,
}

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
    /// Encodes a version-one property, preserving the original PDF wire format.
    pub fn to_json(&self) -> String {
        let record = Record {
            v: 1,
            format: self.format,
            start: (self.format == Format::Epub).then_some(self.start),
            end: (self.format == Format::Epub).then_some(self.end),
            hash: self.hash.clone(),
            page: self.page,
            quads: self.quads.clone(),
            quote: Quote {
                exact: self.exact.clone(),
                prefix: self.prefix.clone(),
                suffix: self.suffix.clone(),
            },
        };
        serde_json::to_string(&record).expect("an anchor contains only JSON values")
    }

    /// Reads known anchors, leaving other formats and versions alone.
    pub fn parse(json: &str) -> Option<Anchor> {
        let record: Record = serde_json::from_str(json).ok()?;
        if record.v != 1 || !record.quads.iter().flatten().all(|v| v.is_finite()) {
            return None;
        }
        let (start, end) = match record.format {
            Format::Pdf => (0, 0),
            Format::Epub => {
                let (start, end) = (record.start?, record.end?);
                if !record.quads.is_empty() || start >= end {
                    return None;
                }
                (start, end)
            }
        };
        Some(Self {
            format: record.format,
            start,
            end,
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

/// The book page for the file in `file_block`, if one exists: its own, or the one its highlights are
/// on from before the file moved to this block.
pub fn book_page(graph: &Graph, file_block: NodeId) -> Option<NodeId> {
    let own = graph.visible_nodes().find_map(|(&id, node)| (node.kind == Kind::Page && link(node, BOOK) == Some(file_block)).then_some(id));
    own.or_else(|| {
        let book = |page: &NodeId| graph.node(*page).is_some_and(|node| link(node, BOOK).is_some());
        highlights(graph, file_block).into_iter().filter_map(|(id, _, _)| graph.page_of(id)).find(book)
    })
}

/// All live highlights of the files in `file_block` in page or spine order, then by position. A file
/// moves between blocks with their text, so highlights made in a block it has left count too.
pub fn highlights(graph: &Graph, file_block: NodeId) -> Vec<(NodeId, Anchor, Color)> {
    let hashes = |id: NodeId| -> Vec<String> {
        graph.node(id).map(|node| crate::file_block::files(node).into_iter().map(|file| file.hash).collect()).unwrap_or_default()
    };
    let held = hashes(file_block);
    let moved = |anchor: &Anchor, source: NodeId| {
        let hash = anchor.hash.trim_start_matches("sha256:");
        held.iter().any(|held| held == hash) && !hashes(source).iter().any(|there| there == hash)
    };
    let mut found: Vec<_> = graph
        .visible_nodes()
        .filter_map(|(&id, node)| {
            let source = link(node, SOURCE)?;
            let (anchor, color, _) = of(node)?;
            (source == file_block || moved(&anchor, source)).then_some((id, anchor, color))
        })
        .collect();
    let top = |a: &Anchor| a.quads.iter().flat_map(|q| [q[1], q[3], q[5], q[7]]).fold(f32::INFINITY, f32::min);
    found.sort_by(|(_, a, _), (_, b, _)| a.page.cmp(&b.page).then_with(|| a.start.cmp(&b.start)).then_with(|| top(a).total_cmp(&top(b))));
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
            format: Format::Pdf,
            start: 0,
            end: 0,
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
    fn pdf_round_trip() {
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
    fn legacy_pdf() {
        let json = r#"{"v":1,"format":"pdf","hash":"abc","page":3,"quads":[],"quote":{"exact":"text","prefix":"","suffix":""}}"#;
        let parsed = Anchor::parse(json).unwrap();
        assert_eq!((parsed.format, parsed.start, parsed.end), (Format::Pdf, 0, 0));
        assert_eq!(parsed.to_json(), json);
    }

    #[test]
    fn epub_round_trip() {
        let anchor = Anchor {
            format: Format::Epub,
            page: 4,
            start: 17,
            end: 21,
            exact: "Café".into(),
            quads: Vec::new(),
            ..anchor(4, 0.)
        };
        let json = anchor.to_json();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["format"], "epub");
        assert_eq!(value["start"], 17);
        assert_eq!(value["end"], 21);
        assert_eq!(Anchor::parse(&json), Some(anchor));
    }

    #[test]
    fn epub_ranges() {
        let json = r#"{"v":1,"format":"epub","hash":"abc","page":3,"quads":[],"quote":{"exact":"a","prefix":"","suffix":""}}"#;
        let mut value: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(Anchor::parse(json), None);
        value["end"] = 1.into();
        assert_eq!(Anchor::parse(&value.to_string()), None);
        value["start"] = 0.into();
        assert!(Anchor::parse(&value.to_string()).is_some());
        for start in [1, 2] {
            value["start"] = start.into();
            assert_eq!(Anchor::parse(&value.to_string()), None);
        }
        value.as_object_mut().unwrap().remove("end");
        assert_eq!(Anchor::parse(&value.to_string()), None);
    }

    #[test]
    fn undo_epub_highlight() {
        use std::io::{Cursor, Write};

        use harmos_runtime::state::Invertible;
        use kastalia_epub::Book;
        use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (name, contents) in [
            ("META-INF/container.xml", r#"<container><rootfiles><rootfile full-path="book.opf"/></rootfiles></container>"#),
            ("book.opf", r#"<package><manifest><item id="a" href="a.xhtml"/></manifest><spine><itemref idref="a"/></spine></package>"#),
            ("a.xhtml", "<html><body><p>📚 A Cafe&#x301;.</p></body></html>"),
        ] {
            zip.start_file(name, options).unwrap();
            zip.write_all(contents.as_bytes()).unwrap();
        }
        let book = Book::open(zip.finish().unwrap().into_inner()).unwrap();
        let hit = book.search("CAFÉ", 1).pop().unwrap();
        let chapter = book.chapter(hit.chapter).unwrap();
        assert_eq!(chapter.text, "📚 A Café.");
        assert_eq!(chapter.blocks[0].range, 0..9);
        assert_eq!(chapter.blocks[0].runs[0].range, 0..9);
        let anchor = Anchor {
            format: Format::Epub,
            hash: "ab".repeat(32),
            page: hit.chapter,
            start: hit.range.start,
            end: hit.range.end,
            quads: Vec::new(),
            exact: chapter.text.chars().skip(hit.range.start).take(hit.range.len()).collect(),
            prefix: "📚 A ".into(),
            suffix: ".".into(),
        };
        assert_eq!(anchor.exact, "Café");
        let mut graph = graph();
        let (edit, block) = add(&graph, SOURCE_ID, "Book.epub", anchor.clone(), Color::Blue).unwrap();
        let undo = edit.inverse(&graph);
        edit.commit_to(&mut graph).unwrap();
        let page = book_page(&graph, SOURCE_ID).unwrap();
        assert_eq!(highlights(&graph, SOURCE_ID), [(block, anchor, Color::Blue)]);
        undo.commit_to(&mut graph).unwrap();
        assert!(graph.node(page).is_none() && graph.node(block).is_none());
        assert!(graph.node(SOURCE_ID).is_some());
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
