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

pub use kastalia_domain::{Bounds, Condition, FileId, NodeId, Query, Sort};
pub use time::{Date, Month};

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;

// Third Party Imports

// Local Imports
pub use kastalia_domain::task::{Clock, Priority, Status};
use kastalia_domain::{Graph as Model, Index, Node, Property, PropertyKind, Stamp};
use kastalia_storage::Store;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/// A node's properties by key.
pub type Properties = BTreeMap<String, Value>;

/* === Structs === */

/// What a page or block is, in the shape Harmos and dokime use. Pages and blocks share the tags,
/// attributes and timestamps; only a page has a readable identifier, a label and a description, since
/// a block's text is its label.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metadata {
    /// A page's readable identifier, derived from its title, such as `projects/kastalia`; `None` for
    /// a block. The UUID stays the node's identity.
    pub identifier: Option<String>,

    /// A page's title; `None` for a block.
    pub label: Option<String>,

    /// A page's description.
    pub description: Option<String>,

    /// The `tags` property's tags, then for a block the `#tags` in its text, unique ignoring case.
    pub tags: Vec<String>,

    /// Every property but `description` and the `tags/<tag>` members.
    pub attributes: Properties,

    /// When the node was created, in Unix milliseconds.
    pub created_at: i64,

    /// When the node last changed, in Unix milliseconds; a page counts its blocks' changes.
    pub updated_at: i64,
}

/// A page without its blocks, as lists and lookups return it.
#[derive(Clone, Debug, PartialEq)]
pub struct PageInfo {
    pub id: NodeId,
    pub title: String,

    /// The journal day for a journal page.
    pub journal: Option<Date>,

    /// Every property, by key, including those [`Metadata`] lifts out.
    pub properties: Properties,

    /// Live blocks on the page, at every depth.
    pub block_count: usize,

    pub metadata: Metadata,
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
    pub metadata: Metadata,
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
    pub metadata: Metadata,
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

/// A tag, from block text or a `tags` property, with how many pages and blocks carry it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    /// The tag as first written, such as `Project` for `#Project`.
    pub name: String,
    pub count: usize,
}

/// The graph as one read sees it: the nodes, the index that follows them, and the store's timestamps
/// for their metadata. It
/// dereferences to the graph.
pub(crate) struct View<'a> {
    pub graph: &'a Model,
    pub store: &'a Store,
    pub index: &'a Index,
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

impl std::ops::Deref for View<'_> {
    type Target = Model;

    fn deref(&self) -> &Model {
        self.graph
    }
}

impl View<'_> {
    pub(crate) fn stamp(&self, id: NodeId) -> Stamp {
        self.store.stamp(id)
    }
}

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
    node.visible_properties().map(|(key, property)| (key.clone(), Value::from_property(property))).collect()
}

pub(crate) fn files(node: &Node) -> Vec<File> {
    kastalia_domain::file_block::files(node)
        .into_iter()
        .map(|file| File {
            id: file.id,
            hash: file.hash,
            name: file.name,
            mime: file.mime,
            size: file.size,
        })
        .collect()
}

pub(crate) fn metadata(view: &View<'_>, id: NodeId, node: &Node) -> Metadata {
    let found = view.index.metadata(view.graph, id, node, view.store.stamp(id));
    Metadata {
        identifier: found.identifier,
        label: found.label,
        description: found.description,
        tags: found.tags,
        attributes: found.attributes.iter().map(|(key, value)| (key.clone(), Value::from_property(value))).collect(),
        created_at: found.created_at,
        updated_at: found.updated_at,
    }
}

pub(crate) fn page_info(graph: &View<'_>, id: NodeId, node: &Node) -> PageInfo {
    PageInfo {
        id,
        title: graph.page_title(id),
        journal: node.journal.and_then(journal_date),
        properties: properties(node),
        block_count: graph.block_count(id),
        metadata: metadata(graph, id, node),
    }
}

pub(crate) fn block_tree(graph: &View<'_>, id: NodeId) -> Option<Block> {
    let node = graph.node(id)?;
    Some(Block {
        id,
        content: node.content.clone(),
        collapsed: node.collapsed,
        properties: properties(node),
        files: files(node),
        children: node.children.iter().filter_map(|child| block_tree(graph, *child)).collect(),
        metadata: metadata(graph, id, node),
    })
}

pub(crate) fn block_info(graph: &View<'_>, id: NodeId) -> Option<BlockInfo> {
    let node = graph.node(id).filter(|node| node.kind == kastalia_domain::Kind::Block && !graph.is_project(id))?;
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
        metadata: metadata(graph, id, node),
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
