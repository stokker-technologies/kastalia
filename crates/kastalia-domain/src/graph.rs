/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The open node model: pages and blocks are both nodes with typed properties.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;
use std::fmt;

// Third Party Imports
use serde::{Deserialize, Serialize};

// Local Imports
use crate::error::Error;
use crate::markup::{self, normalize, references};
use crate::order;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(harmos_runtime::Described, Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
/// A node's stable identity: a UUIDv7, so identifiers sort by creation time and never repeat,
/// across sessions and across graphs.
pub struct NodeId(pub u128);

/// A file's stable identity: a UUIDv7, like a node's, so a file row keeps its identity across
/// renames, moves to another blob and devices.
#[derive(harmos_runtime::Described, Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct FileId(pub u128);

/// A file attached to a node. The bytes live in a blob store under `hash`, never in the graph, so
/// the row is small and two files with the same bytes share one blob.
#[derive(harmos_runtime::Described, Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct File {
    pub id: FileId,
    /// The lowercase hexadecimal SHA-256 of the bytes: the blob's address.
    pub hash: String,
    /// The file name as attached, such as `diagram.png`.
    pub name: String,
    /// The media type, such as `image/png`.
    pub mime: String,
    /// The size in bytes.
    pub size: u64,
}

/// A typed property value. The kind says how to read the canonical text.
#[derive(harmos_runtime::Described, Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Property {
    pub kind: PropertyKind,
    pub value: String,
}

/// One node of the graph. Pages are roots with a name; blocks hang under a page or another block.
#[derive(harmos_runtime::Described, Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Node {
    pub kind: Kind,

    /// A page's own name, as `Q1` for the page whose title is `Projects/Acme/Q1`: the path above it
    /// comes from its `parent` links, so a page's title is always built, never stored; see
    /// [`Graph::page_title`]. A journal's name is its date. Empty for a block.
    pub name: String,
    pub content: String,
    pub parent: Option<NodeId>,

    /// The fractional key that orders the node among its siblings; see [`crate::order`].
    pub order: String,

    /// Live children, sorted by order key and then by id.
    pub children: Vec<NodeId>,

    pub collapsed: bool,

    /// The journal day as `YYYYMMDD`, for daily journal pages.
    pub journal: Option<u32>,

    pub properties: BTreeMap<String, Property>,

    /// Files attached to the node, in id order, which is attach order.
    pub files: Vec<File>,
}

/// The whole knowledge graph, as the edit history sees it.
#[derive(Clone, Debug, Default, Deserialize, Eq, Serialize)]
pub struct Graph {
    /// Derived from the store's graph id. This is projection context, outside the node data.
    #[serde(skip)]
    pub project: Option<NodeId>,

    /// Live nodes; every query reads only these.
    pub nodes: BTreeMap<NodeId, Node>,

    /// Deleted nodes, kept so an undelete or a later change from another device still finds them.
    /// A deleted subtree keeps its shape; only its root leaves its parent's children.
    pub tombstones: BTreeMap<NodeId, Node>,
}

/* === Enums === */

#[derive(harmos_runtime::Described, Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Hash, Serialize)]
pub enum Kind {
    #[default]
    Block,

    Page,
}

#[derive(harmos_runtime::Described, Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Hash, Serialize)]
pub enum PropertyKind {
    #[default]
    Text,

    Number,
    Checkbox,
    Date,
    Node,
    /// A time log entry: see [`crate::task::Clock`].
    Clock,
}

/* === Traits === */

/* === Implementations === */

impl crate::CreateNode {
    /// Shared hidden page for project files and graph preferences.
    pub fn project(graph: NodeId) -> Self {
        Self {
            id: NodeId::project(graph),
            kind: Kind::Page,
            parent: None,
            order: String::new(),
            title: NodeId::project_title(graph),
            content: String::new(),
            journal: None,
        }
    }
}

impl NodeId {
    /// The stable owner of the graph's Typst project files.
    pub fn project(graph: Self) -> Self {
        Self::derive(graph, "typst")
    }

    /// Initial title for clients that display the carrier.
    pub fn project_title(graph: Self) -> String {
        format!("kastalia:typst:{graph}")
    }

    /// A new UUIDv7 identifier from the current time and fresh randomness.
    pub fn generate() -> Self {
        Self(uuid::Uuid::now_v7().as_u128())
    }

    /// A name-based UUIDv5 identifier, the same on every device for the same scope and name, such as
    /// a journal day's page in one graph.
    pub fn derive(scope: NodeId, name: &str) -> Self {
        Self(uuid::Uuid::new_v5(&uuid::Uuid::from_u128(scope.0), name.as_bytes()).as_u128())
    }

    /// Parses the canonical hyphenated UUID form, as stored in SQLite.
    pub fn parse(text: &str) -> Option<Self> {
        uuid::Uuid::try_parse(text).ok().map(|id| Self(id.as_u128()))
    }

    /// The creation time a UUIDv7 carries, in Unix milliseconds; zero for other identifiers.
    pub fn created_ms(self) -> i64 {
        let id = uuid::Uuid::from_u128(self.0);
        if id.get_version_num() != 7 {
            return 0;
        }
        i64::try_from(self.0 >> 80).unwrap_or(0)
    }
}

impl File {
    /// The stored media type, falling back to the name for files saved without a specific type.
    pub fn media_type(&self) -> &str {
        if self.mime.is_empty() || self.mime.eq_ignore_ascii_case("application/octet-stream") { mime(&self.name) } else { &self.mime }
    }
}

/// The canonical lowercase hyphenated UUID form.
impl FileId {
    /// A new UUIDv7 identifier from the current time and fresh randomness.
    pub fn generate() -> Self {
        Self(uuid::Uuid::now_v7().as_u128())
    }
}

impl fmt::Display for FileId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        uuid::Uuid::from_u128(self.0).hyphenated().fmt(formatter)
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        uuid::Uuid::from_u128(self.0).hyphenated().fmt(formatter)
    }
}

impl PropertyKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Number => "number",
            Self::Checkbox => "checkbox",
            Self::Date => "date",
            Self::Node => "node",
            Self::Clock => "clock",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "text" => Self::Text,
            "number" => Self::Number,
            "checkbox" => Self::Checkbox,
            "date" => Self::Date,
            "node" => Self::Node,
            "clock" => Self::Clock,
            _ => return None,
        })
    }
}

impl Node {
    /// The attached file `id`.
    pub fn file(&self, id: FileId) -> Option<&File> {
        self.files.binary_search_by_key(&id, |file| file.id).ok().map(|index| &self.files[index])
    }

    /// Attaches `file`, replacing the row with its id.
    pub fn put_file(&mut self, file: File) {
        match self.files.binary_search_by_key(&file.id, |file| file.id) {
            Ok(index) => self.files[index] = file,
            Err(index) => self.files.insert(index, file),
        }
    }

    /// Detaches the file `id`.
    pub fn remove_file(&mut self, id: FileId) {
        if let Ok(index) = self.files.binary_search_by_key(&id, |file| file.id) {
            self.files.remove(index);
        }
    }

    pub fn page(title: impl Into<String>, journal: Option<u32>) -> Self {
        Self {
            kind: Kind::Page,
            name: title.into(),
            journal,
            ..Self::default()
        }
    }

    pub fn block(parent: NodeId, content: impl Into<String>) -> Self {
        Self {
            kind: Kind::Block,
            content: content.into(),
            parent: Some(parent),
            ..Self::default()
        }
    }
}

impl PartialEq for Graph {
    fn eq(&self, other: &Self) -> bool {
        self.nodes == other.nodes && self.tombstones == other.tombstones
    }
}

impl Graph {
    /// The reserved carrier and any live or deleted outline descendants left by older clients.
    pub fn is_project(&self, id: NodeId) -> bool {
        let Some(owner) = self.project else { return false };
        if id == owner {
            return true;
        }
        if !self.nodes.contains_key(&owner) && !self.tombstones.contains_key(&owner) {
            return false;
        }
        let mut current = id;
        for _ in 0..self.nodes.len() + self.tombstones.len() {
            let Some(parent) = self.nodes.get(&current).or_else(|| self.tombstones.get(&current)).and_then(|node| node.parent) else {
                return false;
            };
            if parent == owner {
                return true;
            }
            current = parent;
        }
        false
    }

    /// Live outline nodes visible to readers, including unindexed scans.
    pub(crate) fn visible_nodes(&self) -> impl Iterator<Item = (&NodeId, &Node)> {
        self.nodes.iter().filter(|(id, _)| !self.is_project(**id))
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(&id)
    }

    pub fn require(&self, id: NodeId) -> Result<&Node, Error> {
        self.nodes.get(&id).ok_or(Error::UnknownNode(id))
    }

    pub fn require_block(&self, id: NodeId) -> Result<&Node, Error> {
        let node = self.require(id)?;
        if node.kind == Kind::Block { Ok(node) } else { Err(Error::NotABlock(id)) }
    }

    /// Fails when `id` names a live or a deleted node, since ids are never reused.
    pub fn require_free(&self, id: NodeId) -> Result<(), Error> {
        if self.nodes.contains_key(&id) || self.tombstones.contains_key(&id) { Err(Error::NodeTaken(id)) } else { Ok(()) }
    }

    /// A node's fields to change, live or tombstoned: a field write from another replica reaches a
    /// deleted node too, so an undelete brings back what every replica has.
    pub fn node_or_tombstone_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        match self.nodes.get_mut(&id) {
            Some(node) => Some(node),
            None => self.tombstones.get_mut(&id),
        }
    }

    pub fn tombstone(&self, id: NodeId) -> Option<&Node> {
        self.tombstones.get(&id)
    }

    /// The order key that puts a node at `index` among `parent`'s children, counted without `moving`
    /// when it is already one of them.
    pub fn order_at(&self, parent: NodeId, index: usize, moving: Option<NodeId>) -> String {
        let siblings: Vec<&str> = self
            .nodes
            .get(&parent)
            .map(|node| {
                node.children
                    .iter()
                    .filter(|child| Some(**child) != moving)
                    .filter_map(|child| self.nodes.get(child).map(|child| child.order.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        let before = index.checked_sub(1).and_then(|before| siblings.get(before).copied());
        order::between(before, siblings.get(index).copied())
    }

    /// Puts `id` among `parent`'s children at the place its order key and id give it.
    pub(crate) fn attach(&mut self, parent: NodeId, id: NodeId) {
        let Some(order) = self.nodes.get(&id).map(|node| node.order.as_str()) else { return };
        let place = self.nodes.get(&parent).map(|node| {
            node.children
                .partition_point(|child| self.nodes.get(child).is_some_and(|sibling| (sibling.order.as_str(), *child) < (order, id)))
        });
        if let (Some(place), Some(node)) = (place, self.nodes.get_mut(&parent)) {
            node.children.insert(place, id);
        }
    }

    /// Takes `id` out of its parent's children.
    pub(crate) fn detach(&mut self, id: NodeId) {
        let parent = self.nodes.get(&id).and_then(|node| node.parent);
        if let Some(parent) = parent.and_then(|parent| self.nodes.get_mut(&parent)) {
            parent.children.retain(|child| *child != id);
        }
    }

    /// Every page, journals newest first, then named pages by title.
    pub fn pages(&self) -> Vec<NodeId> {
        let mut pages: Vec<(NodeId, Option<u32>)> = self
            .nodes
            .iter()
            .filter(|(id, node)| node.kind == Kind::Page && !self.is_project(**id))
            .map(|(id, node)| (*id, node.journal))
            .collect();
        pages.sort_by_cached_key(|(id, journal)| (std::cmp::Reverse(*journal), normalize(&self.page_title(*id)), *id));
        pages.into_iter().map(|(id, _)| id).collect()
    }

    /// The page a node belongs to: the root of its parent chain.
    pub fn page_of(&self, id: NodeId) -> Option<NodeId> {
        let mut current = id;
        let mut steps = 0;
        while let Some(parent) = self.nodes.get(&current)?.parent {
            current = parent;
            steps += 1;
            if steps > self.nodes.len() {
                return None;
            }
        }
        (self.nodes.get(&current)?.kind == Kind::Page).then_some(current)
    }

    /// Whether `ancestor` is `id` or lies on its parent chain.
    pub fn is_within(&self, id: NodeId, ancestor: NodeId) -> bool {
        let mut current = Some(id);
        let mut steps = 0;
        while let Some(node) = current {
            if node == ancestor {
                return true;
            }
            steps += 1;
            if steps > self.nodes.len() {
                return false;
            }
            current = self.nodes.get(&node).and_then(|node| node.parent);
        }
        false
    }

    /// `id` and every node beneath it, parents before children.
    pub fn subtree(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(next) = stack.pop() {
            out.push(next);
            if let Some(node) = self.nodes.get(&next) {
                stack.extend(node.children.iter().rev());
            }
        }
        out
    }

    /// The blocks shown under `root`, depth first, with their depth; collapsed blocks hide their children.
    pub fn visible(&self, root: NodeId) -> Vec<(NodeId, usize)> {
        let mut out = Vec::new();
        let Some(node) = self.nodes.get(&root) else { return out };
        let mut stack: Vec<_> = node.children.iter().rev().map(|child| (*child, 0)).collect();
        while let Some((id, depth)) = stack.pop() {
            out.push((id, depth));
            if let Some(node) = self.nodes.get(&id)
                && !node.collapsed
            {
                stack.extend(node.children.iter().rev().map(|child| (*child, depth + 1)));
            }
        }
        out
    }

    /// The position of `id` among its siblings, with its parent.
    pub fn position(&self, id: NodeId) -> Option<(NodeId, usize)> {
        let parent = self.nodes.get(&id)?.parent?;
        let index = self.nodes.get(&parent)?.children.iter().position(|child| *child == id)?;
        Some((parent, index))
    }

    /// The text a block reference to `id` shows: the block's text as a reader sees it, on one line,
    /// with block references inside it resolved a few levels deep; `None` when no live block has
    /// the id. A reference by label inside it is looked up among the graph's blocks; with an index
    /// at hand, [`Graph::ref_text_by`] looks it up there instead.
    pub fn ref_text(&self, id: NodeId) -> Option<String> {
        let labelled = |name: &str| {
            self.nodes
                .iter()
                .filter(|(_, node)| node.kind == Kind::Block && crate::label::label_of(node) == Some(name))
                .map(|(id, _)| *id)
                .min()
        };
        self.ref_text_within(id, 3, &labelled)
    }

    /// [`Graph::ref_text`], with `labelled` naming the block a label references.
    pub fn ref_text_by(&self, id: NodeId, labelled: &dyn Fn(&str) -> Option<NodeId>) -> Option<String> {
        self.ref_text_within(id, 3, labelled)
    }

    fn ref_text_within(&self, id: NodeId, depth: usize, labelled: &dyn Fn(&str) -> Option<NodeId>) -> Option<String> {
        let node = self.nodes.get(&id).filter(|node| node.kind == Kind::Block && !self.is_project(id))?;
        let mut out = String::new();
        for inline in crate::markup::parse(&node.content) {
            let inner = match &inline.kind {
                crate::markup::InlineKind::BlockRef(inner) => Some(*inner),
                crate::markup::InlineKind::Label { name, custom: false } => labelled(name),
                _ => None,
            };
            match inner {
                Some(inner) if depth > 0 && inner != id => {
                    out.push_str(&self.ref_text_within(inner, depth - 1, labelled).unwrap_or(inline.text));
                }
                _ => out.push_str(&inline.text),
            }
        }
        Some(out.split_whitespace().collect::<Vec<_>>().join(" "))
    }

    /// The titles of the pages a node's text references.
    pub fn outgoing(&self, id: NodeId) -> Vec<String> {
        self.nodes
            .get(&id)
            .filter(|_| !self.is_project(id))
            .map(|node| references(&node.content).into_iter().map(|reference| reference.title).collect())
            .unwrap_or_default()
    }

    /// Blocks on other pages that reference `page`, grouped by their page in page order.
    pub fn backlinks(&self, page: NodeId) -> Vec<(NodeId, Vec<NodeId>)> {
        if self.is_project(page) || self.nodes.get(&page).is_none_or(|node| node.kind != Kind::Page) {
            return Vec::new();
        }
        let key = normalize(&self.page_title(page));
        let mut grouped: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
        for (id, node) in self.visible_nodes() {
            if node.kind != Kind::Block || !references(&node.content).iter().any(|reference| normalize(&reference.title) == key) {
                continue;
            }
            if let Some(source) = self.page_of(*id).filter(|source| *source != page) {
                grouped.entry(source).or_default().push(*id);
            }
        }
        let order = self.pages();
        let mut out: Vec<_> = grouped.into_iter().collect();
        out.sort_by_key(|(source, _)| order.iter().position(|id| id == source));
        for (source, blocks) in &mut out {
            let flattened = self.subtree(*source);
            blocks.sort_by_key(|block| flattened.iter().position(|id| id == block));
        }
        out
    }
}

impl Graph {
    /// Blocks on other pages that mention `page`'s title as plain words without referencing it.
    pub fn unlinked(&self, page: NodeId) -> Vec<(NodeId, Vec<NodeId>)> {
        if self.is_project(page) || self.nodes.get(&page).is_none_or(|node| node.kind != Kind::Page) {
            return Vec::new();
        }
        let key = normalize(&self.page_title(page));
        if key.is_empty() {
            return Vec::new();
        }
        let mut grouped: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
        for (id, node) in self.visible_nodes() {
            if node.kind != Kind::Block || references(&node.content).iter().any(|reference| normalize(&reference.title) == key) {
                continue;
            }
            if !mentions(&normalize(&markup::plain(&node.content)), &key) {
                continue;
            }
            if let Some(source) = self.page_of(*id).filter(|source| *source != page) {
                grouped.entry(source).or_default().push(*id);
            }
        }
        let order = self.pages();
        let mut out: Vec<_> = grouped.into_iter().collect();
        out.sort_by_key(|(source, _)| order.iter().position(|id| id == source));
        out
    }

    /// Every tag, from block text and from `tags` properties, with its display title and how many
    /// nodes carry it, by normalized name.
    pub fn tags(&self) -> Vec<(String, usize)> {
        let mut counts: BTreeMap<String, (String, usize)> = BTreeMap::new();
        for (_, node) in self.visible_nodes() {
            for tag in crate::metadata::tags(node) {
                counts.entry(crate::metadata::tag_key(&tag)).or_insert_with(|| (tag, 0)).1 += 1;
            }
        }
        counts.into_values().collect()
    }

    /// Journal pages, newest first.
    pub fn journals(&self) -> Vec<NodeId> {
        self.pages().into_iter().filter(|id| self.nodes.get(id).is_some_and(|node| node.journal.is_some())).collect()
    }

    /// Pages marked with a true `favorite` property, by title.
    /// The node that holds the live file `file`, on a live node.
    pub fn file_owner(&self, file: FileId) -> Option<NodeId> {
        self.nodes.iter().find(|(_, node)| node.file(file).is_some()).map(|(id, _)| *id)
    }

    pub fn favorites(&self) -> Vec<NodeId> {
        self.pages()
            .into_iter()
            .filter(|id| self.nodes.get(id).and_then(|node| node.properties.get(FAVORITE)).is_some_and(|property| property.value == "true"))
            .collect()
    }

    /// Every block beneath a page, at any depth.
    pub fn block_count(&self, page: NodeId) -> usize {
        self.subtree(page).len().saturating_sub(1)
    }

    /// Links between pages: each page paired with every page its blocks reference, existing or not.
    pub fn page_links(&self) -> Vec<(NodeId, String)> {
        let mut out = Vec::new();
        for (id, node) in self.visible_nodes() {
            if node.kind != Kind::Block {
                continue;
            }
            let Some(source) = self.page_of(*id) else { continue };
            for reference in references(&node.content) {
                out.push((source, reference.title));
            }
        }
        out
    }
}

/* === Public Functions === */

/// The media type of a file named `name`, from its extension; unknown kinds are plain bytes.
pub fn mime(name: &str) -> &'static str {
    let extension = name.rsplit_once('.').map(|(_, extension)| extension.to_ascii_lowercase()).unwrap_or_default();
    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "csv" => "text/csv",
        "json" => "application/json",
        "html" | "htm" => "text/html",
        "zip" => "application/zip",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/opus",
        "m4a" => "audio/mp4",
        "aac" | "adts" => "audio/aac",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "mkv" => "video/matroska",
        "ogv" => "video/ogg",
        "avi" => "video/x-msvideo",
        "mpeg" | "mpg" => "video/mpeg",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

/// The page property that pins a page to the sidebar's Favorites.
pub const FAVORITE: &str = "favorite";

/* === Private Functions === */

/// Whether `haystack` holds `needle` with word boundaries on both sides.
pub(crate) fn mentions(haystack: &str, needle: &str) -> bool {
    haystack.match_indices(needle).any(|(start, _)| {
        let before = haystack[..start].chars().next_back();
        let after = haystack[start + needle.len()..].chars().next();
        before.is_none_or(|c| !c.is_alphanumeric()) && after.is_none_or(|c| !c.is_alphanumeric())
    })
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Graph {
        let mut graph = Graph::default();
        graph.nodes.insert(
            NodeId(1),
            Node {
                children: vec![NodeId(2), NodeId(4)],
                ..Node::page("Rust", None)
            },
        );
        graph.nodes.insert(
            NodeId(2),
            Node {
                children: vec![NodeId(3)],
                ..Node::block(NodeId(1), "ownership")
            },
        );
        graph.nodes.insert(NodeId(3), Node::block(NodeId(2), "borrowing"));
        graph.nodes.insert(NodeId(4), Node::block(NodeId(1), "traits"));
        graph.nodes.insert(
            NodeId(5),
            Node {
                children: vec![NodeId(6)],
                ..Node::page("Dec 12th, 2026", Some(20_261_212))
            },
        );
        graph.nodes.insert(NodeId(6), Node::block(NodeId(5), "learned more [[rust]] today"));
        graph
    }

    #[test]
    fn visible_blocks_follow_outline_order_and_collapse() {
        let mut graph = sample();
        assert_eq!(graph.visible(NodeId(1)), vec![(NodeId(2), 0), (NodeId(3), 1), (NodeId(4), 0)]);

        graph.nodes.get_mut(&NodeId(2)).unwrap().collapsed = true;
        assert_eq!(graph.visible(NodeId(1)), vec![(NodeId(2), 0), (NodeId(4), 0)]);
    }

    #[test]
    fn backlinks_match_titles_ignoring_case() {
        let graph = sample();
        assert_eq!(graph.backlinks(NodeId(1)), vec![(NodeId(5), vec![NodeId(6)])]);
        assert_eq!(graph.page_of(NodeId(3)), Some(NodeId(1)));
        assert_eq!(graph.find_page(" RUST "), Some(NodeId(1)));
    }

    #[test]
    fn unlinked_references_find_plain_mentions_only() {
        let mut graph = sample();
        graph.nodes.insert(NodeId(7), Node::block(NodeId(5), "Rust is fast, rusty is not"));
        graph.nodes.get_mut(&NodeId(5)).unwrap().children.push(NodeId(7));
        assert_eq!(graph.unlinked(NodeId(1)), vec![(NodeId(5), vec![NodeId(7)])]);
    }

    #[test]
    fn pages_list_journals_first() {
        assert_eq!(sample().pages(), vec![NodeId(5), NodeId(1)]);
    }
}
