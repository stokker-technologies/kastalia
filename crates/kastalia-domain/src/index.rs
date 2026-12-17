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
}

/// References and page titles of a graph, kept in step with it by [`Index::update`].
#[derive(Clone, Debug, Default)]
pub struct Index {
    entries: HashMap<NodeId, Entry>,

    /// Blocks referencing each normalized title.
    targets: HashMap<String, BTreeSet<NodeId>>,

    /// Pages by normalized title, and each page's key, to update it on a rename.
    pages: HashMap<String, NodeId>,
    keys: HashMap<NodeId, String>,

    /// Each node's `tags` property, as normalized key and tag as written, and the nodes carrying each.
    owned: HashMap<NodeId, Vec<(String, String)>>,
    owners: HashMap<String, BTreeSet<NodeId>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Index {
    /// Indexes every node of `graph`.
    pub fn build(graph: &Graph) -> Self {
        let mut index = Self::default();
        index.update(graph, graph.nodes.keys().copied());
        index
    }

    /// Re-indexes `ids` as they are now in `graph`; removed nodes leave the index.
    pub fn update(&mut self, graph: &Graph, ids: impl IntoIterator<Item = NodeId>) {
        for id in ids {
            self.forget(id);
            let Some(node) = graph.node(id) else { continue };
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
                    let key = normalize(&node.title);
                    self.pages.insert(key.clone(), id);
                    self.keys.insert(id, key);
                }
                Kind::Block => {
                    let entry = Entry {
                        references: markup::references(&node.content)
                            .into_iter()
                            .map(|reference| (normalize(&reference.title), reference.title, reference.kind))
                            .collect(),
                        plain: normalize(&markup::plain(&node.content)),
                    };
                    for (key, _, _) in &entry.references {
                        self.targets.entry(key.clone()).or_default().insert(id);
                    }
                    self.entries.insert(id, entry);
                }
            }
        }
    }

    fn forget(&mut self, id: NodeId) {
        for (key, _) in self.owned.remove(&id).unwrap_or_default() {
            if let Some(nodes) = self.owners.get_mut(&key) {
                nodes.remove(&id);
                if nodes.is_empty() {
                    self.owners.remove(&key);
                }
            }
        }
        if let Some(entry) = self.entries.remove(&id) {
            for (key, _, _) in entry.references {
                if let Some(blocks) = self.targets.get_mut(&key) {
                    blocks.remove(&id);
                    if blocks.is_empty() {
                        self.targets.remove(&key);
                    }
                }
            }
        }
        if let Some(key) = self.keys.remove(&id)
            && self.pages.get(&key) == Some(&id)
        {
            self.pages.remove(&key);
        }
    }

    /// The page titled `title`, ignoring case and surrounding space.
    pub fn find_page(&self, title: &str) -> Option<NodeId> {
        self.pages.get(&normalize(title)).copied()
    }

    /// How many blocks reference `page`.
    pub fn reference_count(&self, page: NodeId) -> usize {
        self.keys.get(&page).and_then(|key| self.targets.get(key)).map_or(0, BTreeSet::len)
    }

    /// Blocks on other pages that reference `page`, grouped by page in page order, each group in
    /// outline order.
    pub fn backlinks(&self, graph: &Graph, page: NodeId) -> Vec<(NodeId, Vec<NodeId>)> {
        let Some(key) = self.keys.get(&page) else { return Vec::new() };
        let blocks = self.targets.get(key).into_iter().flatten().copied();
        group(graph, page, blocks)
    }

    /// Blocks on other pages that mention `page`'s title as plain words without referencing it.
    pub fn unlinked(&self, graph: &Graph, page: NodeId) -> Vec<(NodeId, Vec<NodeId>)> {
        let Some(key) = self.keys.get(&page).filter(|key| !key.is_empty()) else { return Vec::new() };
        let linked = self.targets.get(key);
        let blocks = self
            .entries
            .iter()
            .filter(|(id, entry)| linked.is_none_or(|linked| !linked.contains(id)) && crate::graph::mentions(&entry.plain, key))
            .map(|(id, _)| *id);
        group(graph, page, blocks)
    }

    /// Nodes tagged `tag`, ignoring case and a leading `#`: blocks whose text tags it (`#tag` or
    /// `#[[Multi Word]]`) and pages or blocks whose `tags` property holds it, in id order.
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
        let title = fixture.graph.node(fixture.popular).unwrap().title.clone();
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
}
