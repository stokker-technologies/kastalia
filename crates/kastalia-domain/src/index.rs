/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// An incrementally maintained index of the references in block text and the pages by title, so backlinks, tags and title lookups cost what they return rather than a scan of every block.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

use std::collections::{BTreeMap, BTreeSet, HashMap};

// Third Party Imports

// Local Imports

use crate::graph::{Graph, Kind, Node, NodeId};
use crate::markup::{self, ReferenceKind, normalize};
use crate::metadata;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// What one block's text references and says, parsed once when the block changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Entry {
    /// Normalized referenced titles, with the title as written and the reference kind.
    references: Vec<(String, String, ReferenceKind)>,

    /// The normalized text a reader sees, for unlinked mentions.
    plain: String,

    /// The blocks the text references by id, embeds included.
    blocks: Vec<NodeId>,

    /// The labels the text references, embeds and timestamps included.
    labels: Vec<String>,
}

/// References and page titles of a graph, kept in step with it by [`Index::update`].
#[derive(Clone, Debug, Default)]
pub struct Index {
    entries: HashMap<NodeId, Entry>,

    /// Blocks referencing each normalized title.
    targets: HashMap<String, BTreeSet<NodeId>>,

    /// Blocks referencing each block by its id.
    referrers: HashMap<NodeId, BTreeSet<NodeId>>,

    /// Blocks referencing each label, and the blocks carrying each label with each block's own.
    label_referrers: HashMap<String, BTreeSet<NodeId>>,
    labelled: HashMap<String, BTreeSet<NodeId>>,
    labels: HashMap<NodeId, String>,

    /// Pages by normalized title, and each page's key, to update it on a rename.
    pages: HashMap<String, BTreeSet<NodeId>>,
    keys: HashMap<NodeId, String>,
    // Retain links to hidden pages so restoring one reindexes its namespace too.
    parents: HashMap<NodeId, NodeId>,
    children: HashMap<NodeId, BTreeSet<NodeId>>,

    /// Each node's `tags` property, as normalized key and tag as written, and the nodes carrying each.
    owned: HashMap<NodeId, Vec<(String, String)>>,
    owners: HashMap<String, BTreeSet<NodeId>>,

    /// Each page's normalized aliases, and the pages claiming each alias.
    aliased: HashMap<NodeId, Vec<String>>,
    aliases: HashMap<String, BTreeSet<NodeId>>,
}

/// One page or block that a search found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// The page or block that matched.
    pub node: NodeId,

    /// The page it is on, or itself for a page.
    pub page: NodeId,

    pub kind: Kind,

    /// The byte range of the first matched word in the node's own text, title or content, so a view
    /// can place the caret there or highlight it; `None` when the match is only in the plain text.
    pub at: Option<std::ops::Range<usize>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Index {
    /// Pages whose titles and blocks whose text hold every word of `query`, ignoring case, at most
    /// `limit` of them. Pages come first, the exact title, then titles starting with the query, then
    /// titles with a word starting with it, then titles merely containing its words. Blocks follow,
    /// the ones holding the query as one phrase first, newest first within a rank.
    pub fn search(&self, graph: &Graph, query: &str, limit: usize) -> Vec<Hit> {
        let query = normalize(query);
        let words: Vec<&str> = query.split_whitespace().collect();
        if words.is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut pages: Vec<(u8, &str, NodeId)> =
            self.names().filter_map(|(id, key)| title_rank(key, &query, &words).map(|rank| (rank, key, id))).collect();
        pages.sort_unstable();
        let mut seen = BTreeSet::new();
        pages.retain(|(_, _, id)| seen.insert(*id));
        let mut hits: Vec<Hit> = pages
            .into_iter()
            .take(limit)
            .filter(|(_, _, id)| graph.node(*id).is_some())
            .map(|(_, _, id)| Hit {
                node: id,
                page: id,
                kind: Kind::Page,
                at: find(&graph.page_title(id), words[0]),
            })
            .collect();
        if hits.len() == limit {
            return hits;
        }
        let rest = limit - hits.len();
        hits.extend(self.search_blocks(graph, &query, rest));
        hits
    }

    /// Blocks whose text holds every word of `query`, ignoring case, at most `limit`: the ones
    /// holding the query as one phrase first, newest first within a rank.
    pub fn search_blocks(&self, graph: &Graph, query: &str, limit: usize) -> Vec<Hit> {
        let query = normalize(query);
        let words: Vec<&str> = query.split_whitespace().collect();
        let mut hits = Vec::new();
        if words.is_empty() || limit == 0 {
            return hits;
        }
        let mut blocks: Vec<(u8, std::cmp::Reverse<NodeId>)> = self
            .entries
            .iter()
            .filter(|(_, entry)| words.iter().all(|word| entry.plain.contains(word)))
            .map(|(id, entry)| (u8::from(!entry.plain.contains(&query)), std::cmp::Reverse(*id)))
            .collect();
        blocks.sort_unstable();
        for (_, std::cmp::Reverse(id)) in blocks {
            let Some(page) = graph.page_of(id) else { continue };
            let at = graph.node(id).and_then(|node| find(&node.content, words[0]));
            hits.push(Hit { node: id, page, kind: Kind::Block, at });
            if hits.len() == limit {
                break;
            }
        }
        hits
    }

    /// The newest blocks with text, newest first, at most `limit`, for a block search not typed yet.
    pub fn recent_blocks(&self, limit: usize) -> Vec<NodeId> {
        let mut found: Vec<NodeId> = self.entries.iter().filter(|(_, entry)| !entry.plain.trim().is_empty()).map(|(id, _)| *id).collect();
        let limit = limit.min(found.len());
        if limit == 0 {
            return Vec::new();
        }
        found.select_nth_unstable_by(limit - 1, |left, right| right.cmp(left));
        found.truncate(limit);
        found.sort_unstable_by(|left, right| right.cmp(left));
        found
    }

    /// Page titles for completing a link or tag as it is typed: titles starting with `prefix` first,
    /// then titles with a word starting with it, then titles holding its words, shortest first within
    /// a rank, at most `limit`. An empty prefix lists the shortest titles.
    pub fn complete(&self, graph: &Graph, prefix: &str, limit: usize) -> Vec<NodeId> {
        let query = normalize(prefix);
        let words: Vec<&str> = query.split_whitespace().collect();
        let mut found: Vec<(u8, usize, &str, NodeId)> = self
            .names()
            .filter(|(id, key)| !key.is_empty() && graph.node(*id).is_some_and(|node| node.journal.is_none() || !query.is_empty()))
            .filter_map(|(id, key)| {
                let rank = if words.is_empty() { Some(1) } else { title_rank(key, &query, &words) };
                rank.map(|rank| (rank, key.chars().count(), key, id))
            })
            .collect();
        found.sort_unstable();
        let mut seen = BTreeSet::new();
        found.into_iter().filter(|(_, _, _, id)| seen.insert(*id)).take(limit).map(|(_, _, _, id)| id).collect()
    }

    /// Indexes every node of `graph`.
    pub fn build(graph: &Graph) -> Self {
        let mut index = Self::default();
        index.index(graph, graph.nodes.keys().copied());
        index
    }

    /// Re-indexes `ids` as they are now in `graph`; removed nodes leave the index. A page's title
    /// is built from the pages above it, so the pages under a re-indexed page are re-indexed too.
    pub fn update(&mut self, graph: &Graph, ids: impl IntoIterator<Item = NodeId>) {
        let mut ids: Vec<NodeId> = ids.into_iter().collect();
        let mut seen = BTreeSet::new();
        let mut pos = 0;
        while pos < ids.len() {
            let id = ids[pos];
            pos += 1;
            if seen.insert(id)
                && let Some(children) = self.children.get(&id)
            {
                ids.extend(children);
            }
        }
        self.index(graph, seen);
    }

    pub(crate) fn index(&mut self, graph: &Graph, ids: impl IntoIterator<Item = NodeId>) {
        for id in ids {
            self.forget(id);
            let Some(node) = graph.node(id).filter(|_| !graph.is_project(id)) else { continue };
            let owned: Vec<(String, String)> = metadata::property_tags(node)
                .map(|(member, property)| {
                    let tag = if property.value.trim().is_empty() { member } else { property.value.trim() };
                    (metadata::tag_key(tag), tag.to_owned())
                })
                .collect();
            if !owned.is_empty() {
                for (key, _) in &owned {
                    self.owners.entry(key.clone()).or_default().insert(id);
                }
                self.owned.insert(id, owned);
            }
            match node.kind {
                Kind::Page => {
                    let key = normalize(&graph.page_title(id));
                    self.pages.entry(key.clone()).or_default().insert(id);
                    self.keys.insert(id, key.clone());
                    let aliases: Vec<String> =
                        crate::alias::aliases(node).iter().map(|alias| normalize(alias)).filter(|alias| *alias != key).collect();
                    if !aliases.is_empty() {
                        for alias in &aliases {
                            self.aliases.entry(alias.clone()).or_default().insert(id);
                        }
                        self.aliased.insert(id, aliases);
                    }
                    if let Some(parent) = node.properties.get(crate::namespace::PARENT).and_then(|value| NodeId::parse(&value.value)) {
                        self.parents.insert(id, parent);
                        self.children.entry(parent).or_default().insert(id);
                    }
                }
                Kind::Block => {
                    let mut entry = Entry::default();
                    let mut plain = String::with_capacity(node.content.len());
                    for inline in markup::parse(&node.content) {
                        plain.push_str(&inline.text);
                        match inline.kind {
                            markup::InlineKind::Reference { title, kind } => {
                                let title = title.trim();
                                entry.references.push((normalize(title), title.to_owned(), kind));
                            }
                            markup::InlineKind::BlockRef(target)
                            | markup::InlineKind::Timestamp {
                                target: Some(markup::Target::Id(target)), ..
                            } => {
                                entry.blocks.push(target);
                            }
                            markup::InlineKind::Label { name, .. }
                            | markup::InlineKind::Timestamp {
                                target: Some(markup::Target::Label(name)),
                                ..
                            } => {
                                entry.labels.push(name);
                            }
                            _ => {}
                        }
                    }
                    entry.plain = normalize(&plain);
                    for (key, _, _) in &entry.references {
                        self.targets.entry(key.clone()).or_default().insert(id);
                    }
                    for target in &entry.blocks {
                        self.referrers.entry(*target).or_default().insert(id);
                    }
                    for name in &entry.labels {
                        self.label_referrers.entry(name.clone()).or_default().insert(id);
                    }
                    if let Some(name) = crate::label::label_of(node) {
                        self.labelled.entry(name.to_owned()).or_default().insert(id);
                        self.labels.insert(id, name.to_owned());
                    }
                    self.entries.insert(id, entry);
                }
            }
        }
    }

    fn forget(&mut self, id: NodeId) {
        for alias in self.aliased.remove(&id).unwrap_or_default() {
            if let Some(pages) = self.aliases.get_mut(&alias) {
                pages.remove(&id);
                if pages.is_empty() {
                    self.aliases.remove(&alias);
                }
            }
        }
        for (key, _) in self.owned.remove(&id).unwrap_or_default() {
            if let Some(nodes) = self.owners.get_mut(&key) {
                nodes.remove(&id);
                if nodes.is_empty() {
                    self.owners.remove(&key);
                }
            }
        }
        if let Some(name) = self.labels.remove(&id)
            && let Some(blocks) = self.labelled.get_mut(&name)
        {
            blocks.remove(&id);
            if blocks.is_empty() {
                self.labelled.remove(&name);
            }
        }
        if let Some(entry) = self.entries.remove(&id) {
            for name in &entry.labels {
                if let Some(blocks) = self.label_referrers.get_mut(name) {
                    blocks.remove(&id);
                    if blocks.is_empty() {
                        self.label_referrers.remove(name);
                    }
                }
            }
            for target in entry.blocks {
                if let Some(blocks) = self.referrers.get_mut(&target) {
                    blocks.remove(&id);
                    if blocks.is_empty() {
                        self.referrers.remove(&target);
                    }
                }
            }
            for (key, _, _) in entry.references {
                if let Some(blocks) = self.targets.get_mut(&key) {
                    blocks.remove(&id);
                    if blocks.is_empty() {
                        self.targets.remove(&key);
                    }
                }
            }
        }
        if let Some(parent) = self.parents.remove(&id)
            && let Some(children) = self.children.get_mut(&parent)
        {
            children.remove(&id);
            if children.is_empty() {
                self.children.remove(&parent);
            }
        }
        if let Some(key) = self.keys.remove(&id)
            && let Some(pages) = self.pages.get_mut(&key)
            && pages.remove(&id)
            && pages.is_empty()
        {
            self.pages.remove(&key);
        }
    }

    /// The page titled `title`, ignoring case and surrounding space, or else the page listing it
    /// as an alias.
    pub fn find_page(&self, title: &str) -> Option<NodeId> {
        let key = normalize(title);
        self.pages.get(&key).or_else(|| self.aliases.get(&key))?.first().copied()
    }

    /// The aliases of `page`, normalized.
    pub fn aliases_of(&self, page: NodeId) -> &[String] {
        self.aliased.get(&page).map_or(&[], Vec::as_slice)
    }

    /// Every name a page answers to, its title and then its aliases, normalized. An alias that is
    /// another page's title belongs to that page, so it is left out.
    fn names(&self) -> impl Iterator<Item = (NodeId, &str)> {
        let titles = self.keys.iter().map(|(id, key)| (*id, key.as_str()));
        let aliases = self
            .aliased
            .iter()
            .flat_map(|(id, aliases)| aliases.iter().map(move |alias| (*id, alias.as_str())))
            .filter(|(_, alias)| !self.pages.contains_key(*alias));
        titles.chain(aliases)
    }

    /// The normalized names that link to `page`: its title, then its aliases that no other page has
    /// as its title.
    fn link_keys(&self, page: NodeId) -> Vec<&str> {
        let mut keys: Vec<&str> = self.keys.get(&page).map(String::as_str).into_iter().collect();
        keys.extend(self.aliases_of(page).iter().map(String::as_str).filter(|alias| !self.pages.contains_key(*alias)));
        keys
    }

    /// The blocks referencing any name of `page`.
    fn targeting(&self, page: NodeId) -> BTreeSet<NodeId> {
        self.link_keys(page).into_iter().filter_map(|key| self.targets.get(key)).flatten().copied().collect()
    }

    /// How many blocks reference `page`, by its title or an alias.
    pub fn reference_count(&self, page: NodeId) -> usize {
        self.targeting(page).len()
    }

    /// The block labelled `name`. Two blocks given one label, as two devices can offline, both keep
    /// it, and it names the one with the lower id, the earlier made, so every device agrees.
    pub fn labelled(&self, name: &str) -> Option<NodeId> {
        self.labelled.get(name)?.first().copied()
    }

    /// The label block `block` carries.
    pub fn label_of(&self, block: NodeId) -> Option<&str> {
        self.labels.get(&block).map(String::as_str)
    }

    /// Whether a block carries the label `name`.
    pub fn label_taken(&self, name: &str) -> bool {
        self.labelled.contains_key(name)
    }

    /// Whether `block` carries a label that another, earlier block also carries, so references go
    /// to that block instead.
    pub fn label_shadowed(&self, block: NodeId) -> bool {
        self.label_of(block).is_some_and(|name| self.labelled(name) != Some(block))
    }

    /// The blocks that reference `block`, by its id or by the label that names it.
    fn referencing(&self, block: NodeId) -> BTreeSet<NodeId> {
        let mut out: BTreeSet<NodeId> = self.referrers.get(&block).cloned().unwrap_or_default();
        if let Some(name) = self.label_of(block).filter(|name| self.labelled(name) == Some(block)) {
            out.extend(self.label_referrers.get(name).into_iter().flatten().copied());
        }
        out
    }

    /// How many blocks reference block `block`, by its label or its id, embeds included.
    pub fn block_reference_count(&self, block: NodeId) -> usize {
        self.referencing(block).len()
    }

    /// The live blocks that reference block `block`, by its label or its id, embeds included,
    /// grouped by page in page order, each group in outline order. Unlike page backlinks, blocks on
    /// the same page count.
    pub fn block_referrers(&self, graph: &Graph, block: NodeId) -> Vec<(NodeId, Vec<NodeId>)> {
        if graph.is_project(block) {
            return Vec::new();
        }
        let referrers = self.referencing(block).into_iter().filter(|id| graph.node(*id).is_some());
        group(graph, NodeId::default(), referrers)
    }

    /// Blocks on other pages that reference `page`, grouped by page in page order, each group in
    /// outline order.
    pub fn backlinks(&self, graph: &Graph, page: NodeId) -> Vec<(NodeId, Vec<NodeId>)> {
        let keys = self.link_keys(page);
        if keys.is_empty() {
            return Vec::new();
        }
        // A `#tag` Tags the Block; Only `[[Links]]` Are References. Tagged Blocks Are Listed Apart.
        let blocks = self.targeting(page).into_iter().filter(|id| {
            self.entries
                .get(id)
                .is_some_and(|entry| entry.references.iter().any(|(k, _, kind)| keys.contains(&k.as_str()) && *kind == ReferenceKind::Link))
        });
        group(graph, page, blocks)
    }

    /// What `page` tags: the pages whose `tags` property holds it, and the blocks on other pages
    /// that tag it, grouped by page like [`Index::backlinks`].
    pub fn tagging(&self, graph: &Graph, page: NodeId) -> (Vec<NodeId>, Vec<(NodeId, Vec<NodeId>)>) {
        let Some(title) = graph.node(page).filter(|_| !graph.is_project(page)).map(|_| graph.page_title(page)) else {
            return Default::default();
        };
        let (pages, blocks): (Vec<NodeId>, Vec<NodeId>) = self
            .tagged(&title)
            .into_iter()
            .filter(|id| *id != page)
            .partition(|id| graph.node(*id).is_some_and(|node| node.kind == Kind::Page));
        (pages, group(graph, page, blocks.into_iter()))
    }

    /// Blocks on other pages that mention `page`'s title as plain words without referencing it.
    pub fn unlinked(&self, graph: &Graph, page: NodeId) -> Vec<(NodeId, Vec<NodeId>)> {
        let Some(key) = self.keys.get(&page).filter(|key| !key.is_empty()) else { return Vec::new() };
        let linked = self.targeting(page);
        let blocks =
            self.entries.iter().filter(|(id, entry)| !linked.contains(id) && crate::graph::mentions(&entry.plain, key)).map(|(id, _)| *id);
        group(graph, page, blocks)
    }

    /// Nodes tagged `tag`, ignoring case and a leading `#`: blocks whose text tags it (`#tag` or
    /// `#tag("Multi Word")`) and pages or blocks whose `tags` property holds it, in id order.
    pub fn tagged(&self, tag: &str) -> Vec<NodeId> {
        let key = metadata::tag_key(tag);
        let mut out: BTreeSet<NodeId> = self.owners.get(&key).cloned().unwrap_or_default();
        if let Some(blocks) = self.targets.get(&key) {
            out.extend(blocks.iter().copied().filter(|id| {
                self.entries
                    .get(id)
                    .is_some_and(|entry| entry.references.iter().any(|(k, _, kind)| *k == key && *kind == ReferenceKind::Tag))
            }));
        }
        out.into_iter().collect()
    }

    /// Every tag, from block text and from `tags` properties, with its display title and how many
    /// nodes carry it; a node that tags the same tag twice counts once.
    pub fn tags(&self) -> Vec<(String, usize)> {
        let mut counts: BTreeMap<&str, (String, usize)> = BTreeMap::new();
        for (id, entry) in &self.entries {
            let owned = self.owned.get(id).map_or(&[][..], Vec::as_slice);
            for (index, (key, title, kind)) in entry.references.iter().enumerate() {
                let first = !entry.references[..index].iter().any(|(earlier, _, kind)| earlier == key && *kind == ReferenceKind::Tag);
                if *kind == ReferenceKind::Tag && first && !owned.iter().any(|(owned, _)| owned == key) {
                    counts.entry(key).or_insert_with(|| (title.clone(), 0)).1 += 1;
                }
            }
        }
        for owned in self.owned.values() {
            for (index, (key, title)) in owned.iter().enumerate() {
                if !owned[..index].iter().any(|(earlier, _)| earlier == key) {
                    counts.entry(key).or_insert_with(|| (title.clone(), 0)).1 += 1;
                }
            }
        }
        counts.into_values().collect()
    }

    /// The tags of `node`, whose id is `id`, as written and unique ignoring case: its `tags` property
    /// members, then for a block the `#tags` in its text, read from the index rather than by parsing
    /// the text again. A node with neither costs no lookup.
    pub fn tags_of(&self, id: NodeId, node: &Node) -> Vec<String> {
        let owned = metadata::property_tags(node).next().and_then(|_| self.owned.get(&id));
        let written = (node.kind == Kind::Block && node.content.contains('#')).then(|| self.entries.get(&id)).flatten();
        let owned = owned.into_iter().flatten().map(|(key, tag)| (key, tag));
        let text = written.into_iter().flat_map(|entry| &entry.references);
        let text = text.filter(|(_, _, kind)| *kind == ReferenceKind::Tag).map(|(key, title, _)| (key, title));
        let mut seen: Vec<&str> = Vec::new();
        let mut out = Vec::new();
        for (key, tag) in owned.chain(text) {
            if !seen.contains(&key.as_str()) {
                seen.push(key);
                out.push(tag.clone());
            }
        }
        out
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// How well a normalized title matches a query, lower being better: 0 equal, 1 starting with it, 2 a
/// word starting with it, 3 holding all its words; `None` when it misses a word.
fn title_rank(key: &str, query: &str, words: &[&str]) -> Option<u8> {
    if key == query {
        Some(0)
    } else if key.starts_with(query) {
        Some(1)
    } else if key.split(|letter: char| !letter.is_alphanumeric()).any(|word| word.starts_with(query)) {
        Some(2)
    } else {
        words.iter().all(|word| key.contains(word)).then_some(3)
    }
}

/// The byte range of `word`, in lowercase, within `text`, ignoring case.
fn find(text: &str, word: &str) -> Option<std::ops::Range<usize>> {
    let lower = text.to_lowercase();
    // Lowercasing Can Change Byte Lengths Outside ASCII; Only Use the Offset When It Maps Back.
    if lower.len() != text.len() {
        return None;
    }
    let start = lower.find(word)?;
    text.is_char_boundary(start + word.len()).then_some(start..start + word.len())
}

/// Groups `blocks` by their page, leaving out `page` itself; pages in page order, blocks in outline order.
fn group(graph: &Graph, page: NodeId, blocks: impl Iterator<Item = NodeId>) -> Vec<(NodeId, Vec<NodeId>)> {
    let mut grouped: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    for block in blocks {
        if let Some(source) = graph.page_of(block).filter(|source| *source != page) {
            grouped.entry(source).or_default().push(block);
        }
    }
    if grouped.is_empty() {
        return Vec::new();
    }
    let order: HashMap<NodeId, usize> = graph.pages().into_iter().enumerate().map(|(index, id)| (id, index)).collect();
    let mut out: Vec<_> = grouped.into_iter().collect();
    out.sort_by_key(|(source, _)| order.get(source).copied());
    for (source, blocks) in &mut out {
        let outline: HashMap<NodeId, usize> = graph.subtree(*source).into_iter().enumerate().map(|(index, id)| (id, index)).collect();
        blocks.sort_by_key(|block| outline.get(block).copied());
    }
    out
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{self, Shape};
    use crate::{Edit, EditBlock};

    #[test]
    fn index_answers_like_a_scan_and_follows_edits() {
        let mut fixture = fixture::generate(Shape::SMALL);
        let mut index = Index::build(&fixture.graph);
        let page = fixture.pages[7];
        assert_eq!(index.backlinks(&fixture.graph, fixture.popular), fixture.graph.backlinks(fixture.popular));
        assert_eq!(index.unlinked(&fixture.graph, page), fixture.graph.unlinked(page));
        assert_eq!(index.tags(), fixture.graph.tags());
        assert_eq!(index.find_page("reference 23"), fixture.graph.find_page("Reference 23"));

        let block = fixture.graph.node(page).unwrap().children[0];
        let title = fixture.graph.page_title(fixture.popular);
        Edit::from(EditBlock {
            block,
            content: format!("now about [[{title}]]"),
        })
        .commit_to(&mut fixture.graph)
        .unwrap();
        index.update(&fixture.graph, [block]);
        assert_eq!(index.backlinks(&fixture.graph, fixture.popular), fixture.graph.backlinks(fixture.popular));
        assert_eq!(index.tags(), fixture.graph.tags());
    }

    #[test]
    fn aliases_find_complete_and_collect_references() {
        let mut fixture = fixture::generate(Shape::SMALL);
        let mut index = Index::build(&fixture.graph);
        let (page, other) = (fixture.pages[3], fixture.pages[4]);
        let taken = fixture.graph.page_title(other);
        Edit::from(crate::SetProperty {
            node: page,
            key: crate::alias::ALIAS.into(),
            value: Some(crate::Property {
                kind: crate::PropertyKind::Text,
                value: format!("Zebra Nickname, {taken}"),
            }),
        })
        .commit_to(&mut fixture.graph)
        .unwrap();
        index.update(&fixture.graph, [page]);
        assert_eq!(index.find_page("zebra nickname"), Some(page));
        assert_eq!(index.find_page(&taken), Some(other), "another page's title wins over an alias");
        assert_eq!(index.complete(&fixture.graph, "zebra", 5), [page]);
        assert_eq!(index.search(&fixture.graph, "zebra nick", 5)[0].node, page);

        let block = fixture.graph.node(fixture.pages[9]).unwrap().children[0];
        Edit::from(EditBlock {
            block,
            content: "about [[Zebra Nickname]]".into(),
        })
        .commit_to(&mut fixture.graph)
        .unwrap();
        index.update(&fixture.graph, [block]);
        assert!(index.reference_count(page) >= 1);
        assert!(index.backlinks(&fixture.graph, page).iter().any(|(_, blocks)| blocks.contains(&block)));
        assert_eq!(fixture.graph.find_page("Zebra Nickname"), Some(page));
    }

    #[test]
    fn timestamps_refer_to_their_recording() {
        let mut fixture = fixture::generate(Shape::SMALL);
        let page = fixture.pages[1];
        let children = &fixture.graph.node(page).unwrap().children;
        let (target, block) = (children[0], children[1]);
        Edit::from(EditBlock {
            block,
            content: format!("#time(0:42, {})", markup::id_ref(target)),
        })
        .commit_to(&mut fixture.graph)
        .unwrap();
        assert_eq!(Index::build(&fixture.graph).block_referrers(&fixture.graph, target), [(page, vec![block])]);
    }

    #[test]
    fn block_references_are_counted_and_follow_edits() {
        let mut fixture = fixture::generate(Shape::SMALL);
        let mut index = Index::build(&fixture.graph);
        let (first, second) = (fixture.pages[1], fixture.pages[2]);
        let target = fixture.graph.node(first).unwrap().children[0];
        let same_page = fixture.graph.node(first).unwrap().children[1];
        let other = fixture.graph.node(second).unwrap().children[0];
        assert_eq!(index.block_reference_count(target), 0);
        for (block, content) in [(same_page, markup::id_ref(target)), (other, format!("{{{{embed {}}}}}", markup::id_ref(target)))] {
            Edit::from(EditBlock { block, content }).commit_to(&mut fixture.graph).unwrap();
            index.update(&fixture.graph, [block]);
        }
        assert_eq!(index.block_reference_count(target), 2);
        let grouped = index.block_referrers(&fixture.graph, target);
        let mut found: Vec<NodeId> = grouped.into_iter().flat_map(|(_, blocks)| blocks).collect();
        found.sort();
        let mut expected = vec![same_page, other];
        expected.sort();
        assert_eq!(found, expected, "blocks on the target's own page count too");
        Edit::from(EditBlock {
            block: other,
            content: "no longer".into(),
        })
        .commit_to(&mut fixture.graph)
        .unwrap();
        index.update(&fixture.graph, [other]);
        assert_eq!(index.block_reference_count(target), 1);
    }

    #[test]
    fn search_ranks_titles_then_blocks_and_completion_ranks_prefixes() {
        use crate::{CreatePage, InsertBlock};
        let mut graph = Graph::default();
        let page = |graph: &mut Graph, title: &str| {
            let (page, block) = (NodeId::generate(), NodeId::generate());
            Edit::from(CreatePage {
                page,
                block,
                title: title.into(),
                journal: None,
            })
            .commit_to(graph)
            .unwrap();
            (page, block)
        };
        let (odyssey, _) = page(&mut graph, "Odyssey");
        let (reading, first) = page(&mut graph, "Reading List");
        let (homer, _) = page(&mut graph, "Homer's Odyssey Notes");
        Edit::from(EditBlock {
            block: first,
            content: "*The* odyssey begins at [[Homer's Odyssey Notes]]".into(),
        })
        .commit_to(&mut graph)
        .unwrap();
        let later = NodeId::generate();
        let order = graph.order_at(reading, 1, None);
        Edit::from(InsertBlock {
            block: later,
            parent: reading,
            order,
            content: "begins the odyssey again".into(),
        })
        .commit_to(&mut graph)
        .unwrap();
        let index = Index::build(&graph);

        let hits = index.search(&graph, "ODYSSEY", 10);
        let nodes: Vec<NodeId> = hits.iter().map(|hit| hit.node).collect();
        assert_eq!(nodes[..2], [odyssey, homer], "the exact title, then a title with the word");
        assert_eq!(hits[2].page, reading);
        assert_eq!(hits.iter().filter(|hit| hit.kind == Kind::Block).count(), 2);
        assert_eq!(hits[0].at, Some(0..7));

        let phrase: Vec<NodeId> = index.search(&graph, "odyssey begins", 10).into_iter().map(|hit| hit.node).collect();
        assert_eq!(phrase, [first, later], "the phrase before the words in another order");
        assert!(index.search(&graph, "  ", 10).is_empty());
        assert_eq!(index.search(&graph, "odyssey", 1).len(), 1);

        assert_eq!(index.complete(&graph, "od", 10), [odyssey, homer]);
        assert_eq!(index.complete(&graph, "read", 10), [reading]);
        assert_eq!(index.complete(&graph, "", 2), [odyssey, reading], "shortest titles first");
    }
}
