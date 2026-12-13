/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The values the SDK hands out: owned snapshots of pages, blocks, properties, files and changes. They
// copy out of the graph, so a caller can keep them across edits without holding the graph.

/* === Modules === */

/* === Re-Exports === */

pub use kastalia_domain::{FileId, NodeId};
pub use time::{Date, Month};

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;

// Third Party Imports

// Local Imports
pub use kastalia_domain::task::{Clock, Priority, Status};
use kastalia_domain::{Graph as Model, Node, Property, PropertyKind};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/// A node's properties by key.
pub type Properties = BTreeMap<String, Value>;

/* === Structs === */

/// A page without its blocks, as lists and lookups return it.
#[derive(Clone, Debug, PartialEq)]
pub struct PageInfo {
    pub id: NodeId,
    pub title: String,

    /// The journal day for a journal page.
    pub journal: Option<Date>,

    pub properties: Properties,

    /// Live blocks on the page, at every depth.
    pub block_count: usize,
}

/// A page with its outline.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub info: PageInfo,

    /// Top-level blocks in outline order, each with its children.
    pub blocks: Vec<Block>,
}

/// One block of an outline with its children.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub id: NodeId,

    /// The block's source text in Kastalia markup, such as `See [[Page]] #tag *bold*`.
    pub content: String,

    pub collapsed: bool,
    pub properties: Properties,
    pub files: Vec<File>,
    pub children: Vec<Block>,
}

/// One block without its children, with where it sits.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockInfo {
    pub id: NodeId,
    pub content: String,

    /// The page the block is on.
    pub page: NodeId,

    /// The block or page it hangs under.
    pub parent: NodeId,

    /// Its position among its parent's children, from 0.
    pub index: usize,

    pub collapsed: bool,
    pub properties: Properties,
    pub files: Vec<File>,
    pub child_count: usize,
}

/// A file attached to a page or block. Its bytes live in the graph's blob store under `hash`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub id: FileId,

    /// The lowercase hexadecimal SHA-256 of the bytes.
    pub hash: String,

    pub name: String,
    pub mime: String,
    pub size: u64,
}

/// The blocks of one page that reference or mention another page.
#[derive(Clone, Debug, PartialEq)]
pub struct Backlinks {
    pub page: NodeId,
    pub title: String,

    /// The blocks, in outline order.
    pub blocks: Vec<BlockInfo>,
}

/// A tag used in block text, with how many blocks use it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    /// The tag as first written, such as `Project` for `#Project`.
    pub name: String,
    pub count: usize,
}

/// One search result.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// The matching page or block.
    pub id: NodeId,

    /// The page it is on, or itself for a page.
    pub page: NodeId,

    pub kind: NodeKind,

    /// The page title or block text that matched.
    pub text: String,
}

/// One field-level operation from the graph's change log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The change log's sequence number; pass the last one seen to read only newer changes.
    pub seq: i64,

    /// When it was logged, in Unix milliseconds.
    pub at_ms: i64,

    /// Who made it: `local` for the desktop user, or the principal an SDK graph was opened as.
    pub actor: String,

    pub cause: Cause,

    /// The edit's name for an edit cause, such as `insert_block`; empty for undo and redo.
    pub edit: String,

    /// Changes with the same batch were committed together.
    pub batch: i64,

    pub op: OpKind,

    /// The node the operation changed.
    pub node: Option<NodeId>,
}

/* === Enums === */

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NodeKind {
    Page,
    Block,
}

/// A typed property value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Text(String),
    Number(f64),
    Checkbox(bool),
    Date(Date),

    /// A reference to a page or block.
    Node(NodeId),

    /// One time log entry of a task.
    Clock(Clock),
}

/// Where a block goes among a parent's children.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Position {
    /// Before every child.
    First,

    /// After every child.
    #[default]
    Last,

    /// At this index, counted without the block being moved; past the end means last.
    Index(usize),

    /// Just before this sibling.
    Before(NodeId),

    /// Just after this sibling.
    After(NodeId),
}

/// Why a change was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cause {
    Edit,
    Undo,
    Redo,
}

/// What a change did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OpKind {
    Create,
    Place,
    Text,
    Title,
    Fold,
    Value,
    Delete,
    Undelete,
    File,
    Unknown,
}

/* === Traits === */

/* === Implementations === */

impl Value {
    pub(crate) fn from_property(property: &Property) -> Self {
        let text = || Self::Text(property.value.clone());
        match property.kind {
            PropertyKind::Text => text(),
            PropertyKind::Number => property.value.trim().parse().map_or_else(|_| text(), Self::Number),
            PropertyKind::Checkbox => Self::Checkbox(property.value.trim() == "true"),
            PropertyKind::Date => parse_date(&property.value).map_or_else(text, Self::Date),
            PropertyKind::Node => NodeId::parse(property.value.trim()).map_or_else(text, Self::Node),
            PropertyKind::Clock => Clock::parse(&property.value).map_or_else(text, Self::Clock),
        }
    }

    pub(crate) fn to_property(&self) -> Property {
        let (kind, value) = match self {
            Self::Text(text) => (PropertyKind::Text, text.clone()),
            Self::Number(number) => (PropertyKind::Number, number.to_string()),
            Self::Checkbox(checked) => (PropertyKind::Checkbox, checked.to_string()),
            Self::Date(date) => (PropertyKind::Date, format!("{:04}-{:02}-{:02}", date.year(), u8::from(date.month()), date.day())),
            Self::Node(id) => (PropertyKind::Node, id.to_string()),
            Self::Clock(clock) => (PropertyKind::Clock, clock.to_text()),
        };
        Property { kind, value }
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Self::Number(value)
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Checkbox(value)
    }
}

impl From<Date> for Value {
    fn from(value: Date) -> Self {
        Self::Date(value)
    }
}

impl From<NodeId> for Value {
    fn from(value: NodeId) -> Self {
        Self::Node(value)
    }
}

impl Cause {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Edit => "edit",
            Self::Undo => "undo",
            Self::Redo => "redo",
        }
    }
}

impl OpKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Place => "place",
            Self::Text => "text",
            Self::Title => "title",
            Self::Fold => "fold",
            Self::Value => "value",
            Self::Delete => "delete",
            Self::Undelete => "undelete",
            Self::File => "file",
            Self::Unknown => "unknown",
        }
    }
}

impl NodeKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Page => "page",
            Self::Block => "block",
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

pub(crate) fn properties(node: &Node) -> Properties {
    node.properties.iter().map(|(key, property)| (key.clone(), Value::from_property(property))).collect()
}

pub(crate) fn files(node: &Node) -> Vec<File> {
    node.files
        .iter()
        .map(|file| File {
            id: file.id,
            hash: file.hash.clone(),
            name: file.name.clone(),
            mime: file.mime.clone(),
            size: file.size,
        })
        .collect()
}

pub(crate) fn page_info(graph: &Model, id: NodeId, node: &Node) -> PageInfo {
    PageInfo {
        id,
        title: node.title.clone(),
        journal: node.journal.and_then(journal_date),
        properties: properties(node),
        block_count: graph.block_count(id),
    }
}

pub(crate) fn block_tree(graph: &Model, id: NodeId) -> Option<Block> {
    let node = graph.node(id)?;
    Some(Block {
        id,
        content: node.content.clone(),
        collapsed: node.collapsed,
        properties: properties(node),
        files: files(node),
        children: node.children.iter().filter_map(|child| block_tree(graph, *child)).collect(),
    })
}

pub(crate) fn block_info(graph: &Model, id: NodeId) -> Option<BlockInfo> {
    let node = graph.node(id).filter(|node| node.kind == kastalia_domain::Kind::Block)?;
    let (parent, index) = graph.position(id)?;
    Some(BlockInfo {
        id,
        content: node.content.clone(),
        page: graph.page_of(id)?,
        parent,
        index,
        collapsed: node.collapsed,
        properties: properties(node),
        files: files(node),
        child_count: node.children.len(),
    })
}

/// The date of a `YYYYMMDD` journal key.
pub(crate) fn journal_date(key: u32) -> Option<Date> {
    let year = i32::try_from(key / 10_000).ok()?;
    let month = Month::try_from(u8::try_from(key / 100 % 100).ok()?).ok()?;
    Date::from_calendar_date(year, month, u8::try_from(key % 100).ok()?).ok()
}

fn parse_date(text: &str) -> Option<Date> {
    let mut parts = text.trim().splitn(3, '-');
    let year = parts.next()?.parse().ok()?;
    let month = Month::try_from(parts.next()?.parse::<u8>().ok()?).ok()?;
    Date::from_calendar_date(year, month, parts.next()?.parse().ok()?).ok()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_round_trip_through_properties() {
        let date = Date::from_calendar_date(2026, Month::December, 13).unwrap();
        for value in [
            Value::Text("hello".into()),
            Value::Number(2.5),
            Value::Checkbox(true),
            Value::Date(date),
            Value::Node(NodeId::generate()),
            Value::Clock(Clock {
                start: 1,
                end: Some(2),
                principal: "local".into(),
            }),
        ] {
            assert_eq!(Value::from_property(&value.to_property()), value);
        }
    }

    #[test]
    fn journal_keys_become_dates() {
        assert_eq!(journal_date(20261213), Some(Date::from_calendar_date(2026, Month::December, 13).unwrap()));
        assert_eq!(journal_date(20261340), None);
    }
}
