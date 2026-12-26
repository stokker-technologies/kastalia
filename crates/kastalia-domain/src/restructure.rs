/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Reshaping pages: turning a block into a page of its own, and merging one page into another. Each
// is one `Patch` of plain operations, so it undoes, syncs and reaches SQLite as a single step.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Local Imports
use crate::alias::{self, ALIAS};
use crate::edits::{CreateNode, DeleteNode, Op, Patch, PlaceNode, SetText, SetValue};
use crate::error::Error;
use crate::graph::{Graph, Kind, NodeId, Property, PropertyKind};
use crate::markup::{self, normalize};
use crate::order;

/* === Public Functions === */

/// The page title a block turns into: its text as a reader sees it, without heading or list markup,
/// on one line; `None` when that leaves nothing.
pub fn title_of(graph: &Graph, block: NodeId) -> Option<String> {
    let node = graph.node(block).filter(|node| node.kind == Kind::Block)?;
    let text = match markup::prefix(&node.content) {
        Some(prefix) => &node.content[prefix.len..],
        None => node.content.as_str(),
    };
    let first = text.lines().find(|line| !line.trim().is_empty()).unwrap_or("");
    let title = markup::plain(first).split_whitespace().collect::<Vec<_>>().join(" ");
    let title = title.trim_matches(|c: char| c == '[' || c == ']').trim().to_owned();
    (!title.is_empty()).then_some(title)
}

/// Turns `block` into a link to the page `target`, moving the block's children to the end of that
/// page. `page` and `empty` are fresh ids for when `target` is `None`: a new top-level page named
/// `title` is created, with an empty block when there are no children to move. An empty block alone
/// on an existing target page gives way to the moved children.
pub fn block_to_page(
    graph: &Graph, block: NodeId, title: &str, target: Option<NodeId>, page: NodeId, empty: NodeId,
) -> Result<(Patch, NodeId), Error> {
    let node = graph.require_block(block)?;
    let title = title.trim();
    if title.is_empty() {
        return Err(Error::EmptyTitle);
    }
    let children = node.children.clone();
    let mut ops = Vec::new();
    let into = match target {
        Some(target) => {
            let existing = graph.require(target)?;
            if existing.kind != Kind::Page {
                return Err(Error::NotAPage(target));
            }
            if graph.page_of(block) == Some(target) {
                return Err(Error::SamePage(target));
            }
            target
        }
        None => {
            graph.require_free(page)?;
            if graph.name_taken(None, title, &[]) {
                return Err(Error::TitleTaken(title.to_owned()));
            }
            ops.push(Op::Create(CreateNode {
                id: page,
                kind: Kind::Page,
                parent: None,
                order: String::new(),
                title: title.to_owned(),
                content: String::new(),
                journal: None,
            }));
            if children.is_empty() {
                graph.require_free(empty)?;
                ops.push(Op::Create(CreateNode {
                    id: empty,
                    kind: Kind::Block,
                    parent: Some(page),
                    order: order::between(None, None),
                    title: String::new(),
                    content: String::new(),
                    journal: None,
                }));
            }
            page
        }
    };
    if target.is_some() {
        ops.extend(append(graph, into, &children));
    } else {
        let mut last: Option<String> = None;
        for child in &children {
            let key = order::between(last.as_deref(), None);
            ops.push(Op::Place(PlaceNode {
                node: *child,
                parent: into,
                order: key.clone(),
            }));
            last = Some(key);
        }
    }
    let prefix = markup::prefix(&node.content).map_or("", |prefix| &node.content[..prefix.len]);
    ops.push(Op::Text(SetText {
        node: block,
        text: format!("{prefix}[[{title}]]"),
    }));
    Ok((Patch { ops }, into))
}

/// Merges page `from` into page `into`: its blocks move to the end of `into`, its title and aliases
/// become aliases of `into`, so links to it reach `into`, and `from` is deleted. One undo restores it.
pub fn merge_pages(graph: &Graph, from: NodeId, into: NodeId) -> Result<Patch, Error> {
    for page in [from, into] {
        if graph.require(page)?.kind != Kind::Page {
            return Err(Error::NotAPage(page));
        }
    }
    if from == into {
        return Err(Error::SamePage(into));
    }
    let source = graph.require(from)?;
    if source.journal.is_some() {
        return Err(Error::JournalTitle(from));
    }
    let mut ops = append(graph, into, &source.children);
    let target = graph.require(into)?;
    let own = normalize(&graph.page_title(into));
    let mut names = alias::aliases(target);
    for name in std::iter::once(graph.page_title(from)).chain(alias::aliases(source)) {
        if normalize(&name) != own && !names.iter().any(|seen| normalize(seen) == normalize(&name)) {
            names.push(name);
        }
    }
    if !names.is_empty() {
        ops.push(Op::Value(SetValue {
            node: into,
            key: ALIAS.into(),
            value: Some(Property {
                kind: PropertyKind::Text,
                value: names.join(", "),
            }),
        }));
    }
    ops.push(Op::Delete(DeleteNode { node: from }));
    Ok(Patch { ops })
}

/* === Private Functions === */

/// Operations that move `blocks`, in order, to the end of page `into`. An empty block alone on
/// `into` is deleted when blocks arrive, so a fresh page takes them without a blank first line.
fn append(graph: &Graph, into: NodeId, blocks: &[NodeId]) -> Vec<Op> {
    let mut ops = Vec::new();
    let Some(target) = graph.node(into) else { return ops };
    let mut last: Option<String> = target.children.last().and_then(|id| graph.node(*id)).map(|node| node.order.clone());
    if let [only] = target.children.as_slice()
        && !blocks.is_empty()
        && graph.node(*only).is_some_and(|node| {
            node.content.trim().is_empty() && node.children.is_empty() && node.properties.is_empty() && node.files.is_empty()
        })
    {
        ops.push(Op::Delete(DeleteNode { node: *only }));
        last = None;
    }
    for block in blocks {
        let key = order::between(last.as_deref(), None);
        ops.push(Op::Place(PlaceNode {
            node: *block,
            parent: into,
            order: key.clone(),
        }));
        last = Some(key);
    }
    ops
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Edit;
    use crate::graph::Node;

    fn sample() -> Graph {
        let mut graph = Graph::default();
        graph.nodes.insert(NodeId(1), Node::page("Journal", None));
        for (id, parent, content) in [(2, 1, "== Big *idea*"), (3, 2, "first thought"), (4, 2, "second thought"), (5, 1, "after")] {
            let mut node = Node::block(NodeId(parent), content);
            node.order = order::between(None, None);
            graph.nodes.insert(NodeId(id), node);
            graph.attach(NodeId(parent), NodeId(id));
        }
        graph
    }

    #[test]
    fn a_block_becomes_a_page_with_its_children_and_undoes_in_one_step() {
        let mut graph = sample();
        let title = title_of(&graph, NodeId(2)).unwrap();
        assert_eq!(title, "Big idea");
        let before = graph.clone();
        let (patch, page) = block_to_page(&graph, NodeId(2), &title, None, NodeId(10), NodeId(11)).unwrap();
        let edit = Edit::from(patch);
        let inverse = harmos_runtime::state::Invertible::inverse(&edit, &graph);
        edit.commit_to(&mut graph).unwrap();
        assert_eq!(page, NodeId(10));
        assert_eq!(graph.node(NodeId(2)).unwrap().content, "== [[Big idea]]");
        assert!(graph.node(NodeId(2)).unwrap().children.is_empty());
        assert_eq!(graph.node(page).unwrap().children, [NodeId(3), NodeId(4)]);
        assert_eq!(graph.find_page("big idea"), Some(page));
        assert!(graph.node(NodeId(11)).is_none(), "no empty block when children move in");
        inverse.commit_to(&mut graph).unwrap();
        assert_eq!(graph.nodes, before.nodes, "one undo restores the block");
    }

    #[test]
    fn a_block_into_an_existing_page_appends_and_replaces_its_empty_block() {
        let mut graph = sample();
        graph.nodes.insert(NodeId(20), Node::page("Ideas", None));
        let mut blank = Node::block(NodeId(20), "");
        blank.order = order::between(None, None);
        graph.nodes.insert(NodeId(21), blank);
        graph.attach(NodeId(20), NodeId(21));
        let (patch, page) = block_to_page(&graph, NodeId(2), "Ideas", Some(NodeId(20)), NodeId(10), NodeId(11)).unwrap();
        Edit::from(patch).commit_to(&mut graph).unwrap();
        assert_eq!(page, NodeId(20));
        assert_eq!(graph.node(page).unwrap().children, [NodeId(3), NodeId(4)]);
        assert!(graph.node(NodeId(21)).is_none());
    }

    #[test]
    fn merging_moves_blocks_keeps_links_as_aliases_and_deletes_the_page() {
        let mut graph = sample();
        graph.nodes.insert(NodeId(20), Node::page("Ideas", None));
        let mut kept = Node::block(NodeId(20), "kept");
        kept.order = order::between(None, None);
        graph.nodes.insert(NodeId(21), kept);
        graph.attach(NodeId(20), NodeId(21));
        Edit::from(merge_pages(&graph, NodeId(1), NodeId(20)).unwrap()).commit_to(&mut graph).unwrap();
        assert_eq!(graph.node(NodeId(20)).unwrap().children, [NodeId(21), NodeId(2), NodeId(5)]);
        assert!(graph.node(NodeId(1)).is_none());
        assert_eq!(graph.find_page("Journal"), Some(NodeId(20)), "links to the merged page still reach it");
        assert!(merge_pages(&graph, NodeId(20), NodeId(20)).is_err());
    }
}
