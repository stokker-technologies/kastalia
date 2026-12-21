/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Metadata: one shape for what a page or a block is, named like Harmos' `Metadata` (identifier,
// label, description, tags, attributes, created_at, updated_at), so All Pages, queries, the SDKs and
// MCP sort and filter the same fields.
//
// Pages and blocks share the identity, tags, attributes and timestamps. A page adds a readable
// identifier, its title as the label and a description; a block's text is its label, so it has none
// of the three. Description and tags are stored as ordinary properties (`description`, and one
// `tags/<tag>` member per tag), so they sync, undo, import and migrate like any other property and
// need no schema change. Timestamps come from SQLite's node rows, so the graph itself stays free of
// wall-clock time and every replica applies the same operations.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

// Third Party Imports
use serde::{Deserialize, Serialize};

// Local Imports
use crate::edits::{PropertyChange, SetProperties, SetProperty};
use crate::graph::{Graph, Kind, Node, NodeId, Property, PropertyKind};
use crate::index::Index;
use crate::markup::{self, ReferenceKind, normalize};

/* === Constants === */

/// The property holding a page's description, as text.
pub const DESCRIPTION: &str = "description";

/// The multi-valued property holding a node's own tags: one `tags/<tag>` member per tag, keyed by the
/// normalized tag, with the tag as written as its text (empty means the member key).
pub const TAGS: &str = "tags";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// When a node was created and last changed, in Unix milliseconds. A page's `updated_at` includes
/// changes to its blocks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Stamp {
    pub created_at: i64,
    pub updated_at: i64,
}

/// What a page or block is, in the shape Harmos and dokime use.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Metadata {
    /// The node's UUID, which never changes.
    pub id: NodeId,

    pub kind: Kind,

    /// A page's readable identifier, derived from its title (see [`slug`]); `None` for a block.
    pub identifier: Option<String>,

    /// A page's title; `None` for a block, whose text is its label.
    pub label: Option<String>,

    /// A page's description; `None` when it has none, and always for a block.
    pub description: Option<String>,

    /// The node's tags as written, unique ignoring case: its `tags` property first, then for a block
    /// the `#tags` in its text.
    pub tags: Vec<String>,

    /// Every other typed property, by key. Multi-valued properties keep their `key/member` keys.
    pub attributes: BTreeMap<String, Property>,

    pub created_at: i64,
    pub updated_at: i64,
}

/// Which nodes to list and in what order. Every condition must hold.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Query {
    /// Pages, blocks, or both with `None`.
    pub kind: Option<Kind>,

    /// Tags the node must all carry, ignoring case and a leading `#`.
    pub tags: Vec<String>,

    /// Attribute conditions the node must all meet.
    pub attributes: Vec<Condition>,

    /// Inclusive bounds on `created_at` and `updated_at`, in Unix milliseconds.
    pub created: Bounds,
    pub updated: Bounds,

    pub sort: Sort,
    pub descending: bool,

    /// At most this many results; `None` for all.
    pub limit: Option<usize>,
}

/// An attribute condition: the key is present, or with a value, one of its values equals it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Condition {
    /// A property key. A multi-valued key such as `logbook` matches any of its members.
    pub key: String,

    /// The value to match, ignoring case and surrounding space. A page-link attribute also matches
    /// the linked page's title.
    pub value: Option<String>,
}

/// Inclusive bounds in Unix milliseconds; `None` leaves a side open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bounds {
    pub after: Option<i64>,
    pub before: Option<i64>,
}

/* === Enums === */

/// The order of a query's results.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sort {
    /// Journals newest first, then pages by title, then blocks by id (which is creation order).
    #[default]
    Default,

    /// By label: a page's title or a block's plain text.
    Label,

    CreatedAt,
    UpdatedAt,

    /// By an attribute's value, numbers numerically; nodes without it come last.
    Attribute(String),
}

/* === Traits === */

/* === Implementations === */

impl Bounds {
    fn holds(self, at: i64) -> bool {
        self.after.is_none_or(|after| at >= after) && self.before.is_none_or(|before| at <= before)
    }
}

impl Index {
    /// The metadata of the live node `node`, whose id is `id`, in the graph this index follows, with
    /// its timestamps.
    pub fn metadata(&self, graph: &Graph, id: NodeId, node: &Node, stamp: Stamp) -> Metadata {
        let page = node.kind == Kind::Page;
        let attributes =
            node.properties.iter().filter(|(key, _)| !is_reserved(key)).map(|(key, value)| (key.clone(), value.clone())).collect();
        Metadata {
            id,
            kind: node.kind,
            identifier: page.then(|| identifier(&graph.page_title(id), node, id)),
            label: page.then(|| graph.page_title(id)),
            description: page.then(|| description(node)).flatten(),
            tags: self.tags_of(id, node),
            attributes,
            created_at: stamp.created_at,
            updated_at: stamp.updated_at,
        }
    }

    /// The live nodes of `graph`, which this index follows, that `query` selects, in its order.
    /// `stamp` gives each node's timestamps. Tag filters start from the index's tagged sets, so
    /// only nodes carrying every wanted tag are looked at.
    pub fn query(&self, graph: &Graph, query: &Query, stamp: impl Fn(NodeId) -> Stamp) -> Vec<NodeId> {
        let timed = query.created != Bounds::default()
            || query.updated != Bounds::default()
            || matches!(query.sort, Sort::CreatedAt | Sort::UpdatedAt);
        let tagged = self.tagged_all(&query.tags);
        let pages = query.kind == Some(Kind::Page);
        let candidates: Box<dyn Iterator<Item = NodeId>> = match (&tagged, pages) {
            // Pages Come in Page Order, So the Default Sort Is Already Done for Them.
            (Some(tagged), true) => Box::new(graph.pages().into_iter().filter(|id| tagged.contains(id))),
            (None, true) => Box::new(graph.pages().into_iter()),
            (Some(tagged), false) => Box::new(tagged.iter().copied()),
            (None, false) => Box::new(graph.nodes.keys().copied()),
        };
        // In Page Order Without Reordering, the First `limit` Matches Are the Answer.
        let ordered = pages && query.sort == Sort::Default && !query.descending;
        let limit = query.limit.unwrap_or(usize::MAX);
        let mut found: Vec<(NodeId, &Node, Stamp)> = Vec::new();
        for id in candidates {
            if ordered && found.len() >= limit {
                break;
            }
            let Some(node) = graph.nodes.get(&id).filter(|_| !graph.is_project(id)) else { continue };
            if query.kind.is_some_and(|kind| kind != node.kind) {
                continue;
            }
            if !query.attributes.iter().all(|condition| graph.meets(node, condition)) {
                continue;
            }
            let at = if timed { stamp(id) } else { Stamp::default() };
            if !query.created.holds(at.created_at) || !query.updated.holds(at.updated_at) {
                continue;
            }
            found.push((id, node, at));
        }
        match &query.sort {
            Sort::Default if pages => {}
            Sort::Default => {
                let order: BTreeMap<NodeId, usize> = graph.pages().into_iter().enumerate().map(|(index, id)| (id, index)).collect();
                found.sort_by_key(|(id, node, _)| (node.kind == Kind::Block, order.get(id).copied().unwrap_or(usize::MAX), *id));
            }
            Sort::Label => found.sort_by_cached_key(|(id, node, _)| (normalize(&label(graph, *id, node)), *id)),
            Sort::CreatedAt => found.sort_by_key(|(id, _, at)| (at.created_at, *id)),
            Sort::UpdatedAt => found.sort_by_key(|(id, _, at)| (at.updated_at, *id)),
            Sort::Attribute(key) => {
                found.sort_by(|(left_id, left, _), (right_id, right, _)| {
                    compare_values(attribute(left, key), attribute(right, key)).then(left_id.cmp(right_id))
                });
            }
        }
        if query.descending {
            // Nodes Without the Sorted Attribute Stay Last Either Way.
            match &query.sort {
                Sort::Attribute(key) => {
                    let split = found.partition_point(|(_, node, _)| attribute(node, key).is_some());
                    found[..split].reverse();
                }
                _ => found.reverse(),
            }
        }
        found.into_iter().take(limit).map(|(id, _, _)| id).collect()
    }

    /// The nodes carrying every tag in `tags`, or `None` when no tag is wanted.
    fn tagged_all(&self, tags: &[String]) -> Option<BTreeSet<NodeId>> {
        let mut sets: Vec<BTreeSet<NodeId>> =
            tags.iter().filter(|tag| !tag_key(tag).is_empty()).map(|tag| self.tagged(tag).into_iter().collect()).collect();
        sets.sort_by_key(BTreeSet::len);
        let mut sets = sets.into_iter();
        let first = sets.next()?;
        Some(sets.fold(first, |all, set| all.intersection(&set).copied().collect()))
    }
}

impl Graph {
    /// The page whose readable identifier is `identifier`; the first in page order when two titles
    /// give the same one.
    pub fn find_identifier(&self, identifier: &str) -> Option<NodeId> {
        let wanted = identifier.trim().to_lowercase();
        self.pages()
            .into_iter()
            .find(|id| self.nodes.get(id).is_some_and(|node| self::identifier(&self.page_title(*id), node, *id) == wanted))
    }

    fn meets(&self, node: &Node, condition: &Condition) -> bool {
        let key = condition.key.trim();
        let mut values = node
            .visible_properties()
            .filter(|(name, _)| name.as_str() == key || name.strip_prefix(key).is_some_and(|rest| rest.starts_with('/')))
            .map(|(_, property)| property)
            .peekable();
        let Some(wanted) = &condition.value else { return values.peek().is_some() };
        let wanted = normalize(wanted);
        values.any(|property| {
            normalize(&property.value) == wanted
                || (property.kind == PropertyKind::Node
                    && NodeId::parse(property.value.trim())
                        .filter(|id| self.node(*id).is_some())
                        .is_some_and(|page| normalize(&self.page_title(page)) == wanted))
        })
    }
}

/* === Public Functions === */

/// A readable identifier for a page title: lowercase letters and digits, every other run of
/// characters a single `-`, with `/` kept between namespace levels, such as `projects/kastalia-v2`.
/// The levels are the title's [namespace parts](crate::namespace::parts), so a title that is no
/// namespace, such as a URL, is one level.
pub fn slug(title: &str) -> String {
    crate::namespace::parts(title)
        .unwrap_or_else(|| vec![title])
        .into_iter()
        .map(|level| {
            let mut out = String::new();
            for word in level.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()) {
                if !out.is_empty() {
                    out.push('-');
                }
                out.extend(word.chars().flat_map(char::to_lowercase));
            }
            out
        })
        .filter(|level| !level.is_empty())
        .collect::<Vec<_>>()
        .join(&crate::namespace::SEPARATOR.to_string())
}

/// The key a tag is matched by: normalized, without a leading `#`.
pub fn tag_key(tag: &str) -> String {
    normalize(tag.trim().trim_start_matches('#'))
}

/// A node's tags as written, unique ignoring case: its `tags` property members, then for a block the
/// `#tags` in its text.
pub fn tags(node: &Node) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (member, property) in property_tags(node) {
        let tag = if property.value.trim().is_empty() { member.to_owned() } else { property.value.trim().to_owned() };
        if seen.insert(tag_key(&tag)) {
            out.push(tag);
        }
    }
    if node.kind == Kind::Block {
        for reference in markup::references(&node.content) {
            if reference.kind == ReferenceKind::Tag && seen.insert(tag_key(&reference.title)) {
                out.push(reference.title);
            }
        }
    }
    out
}

/// The `tags` property members of `node`, as member key and value.
pub fn property_tags(node: &Node) -> impl Iterator<Item = (&str, &Property)> {
    node.properties.iter().filter_map(|(key, property)| Some((key.strip_prefix(TAGS)?.strip_prefix('/')?, property)))
}

/// Whether metadata omits a property from ordinary attributes.
pub fn is_reserved(key: &str) -> bool {
    crate::plugin::reserved(key)
        || key == DESCRIPTION
        || key == crate::tag::TAG
        || key == TAGS
        || key.strip_prefix(TAGS).is_some_and(|rest| rest.starts_with('/'))
}

/// The edit that sets `node`'s description, or removes it when `description` is empty.
pub fn set_description(node: NodeId, description: &str) -> SetProperty {
    let text = description.trim();
    SetProperty {
        node,
        key: DESCRIPTION.into(),
        value: (!text.is_empty()).then(|| Property {
            kind: PropertyKind::Text,
            value: text.to_owned(),
        }),
    }
}

/// The edit that makes `wanted` the `tags` property of `node`, keeping members that stay and
/// removing the rest; `None` when nothing changes. Inline `#tags` in a block's text are text, so they
/// are not touched.
pub fn set_tags(graph: &Graph, node: NodeId, wanted: &[String]) -> Option<SetProperties> {
    let current = graph.node(node)?;
    let mut keep: BTreeMap<String, String> = BTreeMap::new();
    for tag in wanted {
        let tag = tag.trim().trim_start_matches('#').trim();
        let key = tag_key(tag);
        if !key.is_empty() {
            keep.entry(key).or_insert_with(|| tag.to_owned());
        }
    }
    let mut changes = Vec::new();
    for (member, property) in property_tags(current) {
        if !keep.contains_key(member) {
            changes.push(PropertyChange {
                key: format!("{TAGS}/{member}"),
                value: None,
            });
        } else if property.value.trim() == keep[member] || (property.value.trim().is_empty() && member == keep[member]) {
            keep.remove(member);
        }
    }
    for (key, tag) in keep {
        changes.push(PropertyChange {
            key: format!("{TAGS}/{key}"),
            value: Some(Property { kind: PropertyKind::Text, value: tag }),
        });
    }
    (!changes.is_empty()).then_some(SetProperties { node, changes })
}

/* === Private Functions === */

fn identifier(title: &str, node: &Node, id: NodeId) -> String {
    if let Some(day) = node.journal {
        return format!("{:04}-{:02}-{:02}", day / 10_000, day / 100 % 100, day % 100);
    }
    let slug = slug(title);
    if slug.is_empty() { id.to_string() } else { slug }
}

fn description(node: &Node) -> Option<String> {
    node.properties.get(DESCRIPTION).map(|property| property.value.trim().to_owned()).filter(|text| !text.is_empty())
}

fn label(graph: &Graph, id: NodeId, node: &Node) -> String {
    match node.kind {
        Kind::Page => graph.page_title(id),
        Kind::Block => markup::plain(&node.content),
    }
}

/// The first value of `key` on `node`, or of its first member for a multi-valued key.
fn attribute<'a>(node: &'a Node, key: &str) -> Option<&'a Property> {
    if crate::plugin::reserved(key) {
        return None;
    }
    node.properties.get(key).or_else(|| {
        node.properties
            .range(format!("{key}/")..)
            .next()
            .filter(|(name, _)| name.starts_with(key) && name[key.len()..].starts_with('/'))
            .map(|(_, value)| value)
    })
}

/// Orders two attribute values: numbers numerically when both are numbers, otherwise as text
/// ignoring case; a missing value comes last.
fn compare_values(left: Option<&Property>, right: Option<&Property>) -> Ordering {
    match (left, right) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(left), Some(right)) => match (left.value.trim().parse::<f64>(), right.value.trim().parse::<f64>()) {
            (Ok(left), Ok(right)) => left.total_cmp(&right),
            _ => normalize(&left.value).cmp(&normalize(&right.value)),
        },
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edits::{CreatePage, EditBlock};

    fn page(graph: &mut Graph, title: &str) -> NodeId {
        let page = NodeId::generate();
        crate::edits::Edit::from(CreatePage {
            page,
            title: title.into(),
            journal: None,
            block: NodeId::generate(),
        })
        .commit_to(graph)
        .unwrap();
        page
    }

    fn set(graph: &mut Graph, node: NodeId, key: &str, kind: PropertyKind, value: &str) {
        crate::edits::Edit::from(SetProperty {
            node,
            key: key.into(),
            value: Some(Property { kind, value: value.into() }),
        })
        .commit_to(graph)
        .unwrap();
    }

    #[test]
    fn slugs_are_readable_and_keep_namespaces() {
        assert_eq!(slug("Kastalia Roadmap 2027!"), "kastalia-roadmap-2027");
        assert_eq!(slug(" Projects / Café Notes "), "projects/café-notes");
        assert_eq!(slug("!!!"), "");
        assert_eq!(slug("https://example.com"), "https-example-com");
    }

    #[test]
    fn page_metadata_lifts_description_and_tags() {
        let mut graph = Graph::default();
        let id = page(&mut graph, "Reading List");
        crate::edits::Edit::from(set_description(id, "  Books to read  ")).commit_to(&mut graph).unwrap();
        let tags = set_tags(&graph, id, &["#Books".into(), "books".into(), "Later".into()]).unwrap();
        crate::edits::Edit::from(tags).commit_to(&mut graph).unwrap();
        set(&mut graph, id, "rating", PropertyKind::Number, "4");
        let stamp = Stamp { created_at: 1, updated_at: 2 };
        let metadata = Index::build(&graph).metadata(&graph, id, graph.node(id).unwrap(), stamp);
        assert_eq!(metadata.identifier.as_deref(), Some("reading-list"));
        assert_eq!(metadata.label.as_deref(), Some("Reading List"));
        assert_eq!(metadata.description.as_deref(), Some("Books to read"));
        assert_eq!(metadata.tags, ["Books", "Later"]);
        assert_eq!(metadata.attributes.keys().collect::<Vec<_>>(), ["rating"]);
        assert_eq!((metadata.created_at, metadata.updated_at), (1, 2));
        assert_eq!(graph.find_identifier("Reading-List"), Some(id));
        // Setting the Same Tags Again Changes Nothing; Dropping One Removes Only It.
        assert!(set_tags(&graph, id, &["Books".into(), "Later".into()]).is_none());
        let fewer = set_tags(&graph, id, &["books".into()]).unwrap();
        assert_eq!(fewer.changes.len(), 2);
    }

    #[test]
    fn block_tags_include_inline_hashtags_and_blocks_have_no_label() {
        let mut graph = Graph::default();
        let id = page(&mut graph, "Notes");
        let block = graph.node(id).unwrap().children[0];
        crate::edits::Edit::from(EditBlock {
            block,
            content: "Read #rust and #tag(\"Type Theory\")".into(),
        })
        .commit_to(&mut graph)
        .unwrap();
        set(&mut graph, block, "tags/rust", PropertyKind::Text, "Rust");
        let metadata = Index::build(&graph).metadata(&graph, block, graph.node(block).unwrap(), Stamp::default());
        assert_eq!(metadata.tags, ["Rust", "Type Theory"]);
        assert_eq!((metadata.identifier, metadata.label, metadata.description), (None, None, None));
    }

    #[test]
    fn queries_filter_by_tags_attributes_and_time_and_sort() {
        let mut graph = Graph::default();
        let alpha = page(&mut graph, "Alpha");
        let beta = page(&mut graph, "Beta");
        let gamma = page(&mut graph, "Gamma");
        for (id, rating) in [(alpha, "10"), (beta, "9"), (gamma, "x")] {
            set(&mut graph, id, "rating", PropertyKind::Text, rating);
        }
        set(&mut graph, alpha, "tags/book", PropertyKind::Text, "");
        set(&mut graph, beta, "tags/book", PropertyKind::Text, "Book");
        set(&mut graph, gamma, "parent", PropertyKind::Node, &alpha.to_string());
        let stamps: BTreeMap<NodeId, Stamp> = [(alpha, 30), (beta, 10), (gamma, 20)]
            .into_iter()
            .map(|(id, at)| (id, Stamp { created_at: at, updated_at: 100 - at }))
            .collect();
        let stamp = |id: NodeId| stamps.get(&id).copied().unwrap_or_default();
        let index = Index::build(&graph);
        let pages = |query: Query| index.query(&graph, &Query { kind: Some(Kind::Page), ..query }, stamp);

        assert_eq!(pages(Query::default()), [alpha, gamma, beta], "by title, and Gamma's is Alpha/Gamma");
        assert_eq!(
            pages(Query {
                tags: vec!["#BOOK".into()],
                ..Query::default()
            }),
            [alpha, beta]
        );
        assert_eq!(
            pages(Query {
                attributes: vec![Condition {
                    key: "parent".into(),
                    value: Some("alpha".into())
                }],
                ..Query::default()
            }),
            [gamma]
        );
        assert_eq!(
            pages(Query {
                sort: Sort::CreatedAt,
                ..Query::default()
            }),
            [beta, gamma, alpha]
        );
        assert_eq!(
            pages(Query {
                sort: Sort::UpdatedAt,
                descending: true,
                limit: Some(2),
                ..Query::default()
            }),
            [beta, gamma]
        );
        assert_eq!(
            pages(Query {
                created: Bounds { after: Some(15), before: None },
                ..Query::default()
            }),
            [alpha, gamma]
        );
        // Numbers Sort Numerically and Text After; Descending Keeps Missing Values Last.
        assert_eq!(
            pages(Query {
                sort: Sort::Attribute("rating".into()),
                ..Query::default()
            }),
            [beta, alpha, gamma]
        );
        assert_eq!(
            pages(Query {
                sort: Sort::Attribute("parent".into()),
                descending: true,
                ..Query::default()
            }),
            [gamma, alpha, beta]
        );
    }

    #[test]
    fn tag_queries_match_a_scan_of_every_node() {
        let fixture = crate::fixture::generate(crate::fixture::Shape::SMALL);
        let graph = &fixture.graph;
        let index = Index::build(graph);
        for wanted in [vec!["graph"], vec!["#Outline"], vec!["graph", "outline"], vec!["nothing-tags-this"]] {
            let keys: Vec<String> = wanted.iter().map(|tag| tag_key(tag)).collect();
            let mut scanned: Vec<NodeId> = graph
                .nodes
                .iter()
                .filter(|(_, node)| {
                    let have: BTreeSet<String> = tags(node).iter().map(|tag| tag_key(tag)).collect();
                    keys.iter().all(|key| have.contains(key))
                })
                .map(|(id, _)| *id)
                .collect();
            let query = Query {
                tags: wanted.iter().map(|tag| (*tag).to_owned()).collect(),
                ..Query::default()
            };
            let mut found = index.query(graph, &query, |_| Stamp::default());
            scanned.sort();
            found.sort();
            assert_eq!(found, scanned, "{wanted:?}");
        }
    }
}
