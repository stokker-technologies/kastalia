/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Tags as their own kind of page, as Logseq 2.0 has them. A tag is a page marked by the `tag`
// property: it keeps a page for notes, lists what it tags apart from what links to it, and is ready
// to carry typed properties as a class. `#Tag` tags a block and `[[Page]]` links to a page; a tag can
// still be linked to, and a page used as a tag becomes one, its notes kept.
//
// `adopt` makes that true of a graph: every page that something tags is marked as a tag, in one
// `ConvertTags` edit. A journal day cannot be a tag, so a `#` naming a day is rewritten as a link to
// it and nothing is lost.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeSet;

// Third Party Imports

// Local Imports
use crate::edits::{ConvertTags, EditBlock, EditBlocks, SetProperty};
use crate::graph::{Graph, Kind, Node, NodeId, Property, PropertyKind};
use crate::index::Index;
use crate::markup::{self, ReferenceKind, normalize};

/* === Constants === */

/// The property that marks a page as a tag.
pub const TAG: &str = "tag";

/* === Public Functions === */

/// Whether `node` is a tag.
pub fn is_tag(node: &Node) -> bool {
    node.kind == Kind::Page && node.properties.get(TAG).is_some_and(|property| property.value == "true")
}

/// The edit that marks `page` as a tag.
pub fn mark(page: NodeId) -> SetProperty {
    SetProperty {
        node: page,
        key: TAG.to_owned(),
        value: Some(Property {
            kind: PropertyKind::Checkbox,
            value: "true".to_owned(),
        }),
    }
}

/// The edit that writes every block of a graph from before Kastalia's markup was plain Typst the
/// current way, as [`markup::from_legacy`] does; `None` when no block changes.
pub fn to_typst(graph: &Graph) -> Option<EditBlocks> {
    let blocks: Vec<EditBlock> = graph
        .pages()
        .into_iter()
        .flat_map(|page| graph.subtree(page).into_iter().skip(1))
        .filter_map(|block| {
            let content = markup::from_legacy(&graph.node(block)?.content)?;
            Some(EditBlock { block, content })
        })
        .collect();
    (!blocks.is_empty()).then_some(EditBlocks { blocks })
}

/// The edit that makes the pages that `titles` tag into tags, or `None` when nothing changes. A
/// title naming a journal day has its `#` references rewritten as links instead; titles naming no
/// page stay tags in use until a page is made for them.
pub fn adopt<'a>(graph: &Graph, index: &Index, titles: impl IntoIterator<Item = &'a str>) -> Option<ConvertTags> {
    let mut seen = BTreeSet::new();
    let mut edit = ConvertTags { tags: Vec::new(), blocks: Vec::new() };
    for title in titles {
        let Some(page) = index.find_page(title).or_else(|| graph.find_page(title)) else { continue };
        let Some(node) = graph.node(page) else { continue };
        if !seen.insert(page) || is_tag(node) {
            continue;
        }
        if node.journal.is_none() {
            edit.tags.push(mark(page));
            continue;
        }
        let title = graph.page_title(page);
        let key = normalize(&title);
        for block in index.tagged(&title) {
            let Some(content) = graph.node(block).filter(|node| node.kind == Kind::Block).map(|node| node.content.as_str()) else {
                continue;
            };
            let rewritten = as_links(content, &key, &title);
            if rewritten != content && !edit.blocks.iter().any(|edit| edit.block == block) {
                edit.blocks.push(EditBlock { block, content: rewritten });
            }
        }
    }
    (!edit.tags.is_empty() || !edit.blocks.is_empty()).then_some(edit)
}

/* === Private Functions === */

/// `content` with each `#` reference to the page keyed `key` written as a `[[title]]` link.
fn as_links(content: &str, key: &str, title: &str) -> String {
    let mut out = String::with_capacity(content.len() + 4);
    let mut last = 0;
    for reference in markup::references(content) {
        if reference.kind != ReferenceKind::Tag || normalize(&reference.title) != key {
            continue;
        }
        out.push_str(&content[last..reference.span.start]);
        out.push_str(&format!("[[{title}]]"));
        last = reference.span.end;
    }
    out.push_str(&content[last..]);
    out
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_from_before_typst_markup_are_converted() {
        let mut graph = Graph::default();
        let page = NodeId::generate();
        let (old, fine) = (NodeId::generate(), NodeId::generate());
        graph.nodes.insert(
            page,
            Node {
                children: vec![old, fine],
                ..Node::page("Notes", None)
            },
        );
        graph.nodes.insert(old, Node::block(page, "plan #[[Big Plan]] on <% today %>"));
        graph.nodes.insert(fine, Node::block(page, "learn #rust"));
        let edit = to_typst(&graph).unwrap();
        assert_eq!(
            edit.blocks,
            [EditBlock {
                block: old,
                content: "plan #tag(\"Big Plan\") on #today".into()
            }]
        );
        graph.nodes.get_mut(&old).unwrap().content = "plan #tag(\"Big Plan\") on #today".into();
        assert!(to_typst(&graph).is_none(), "converted text converts to itself");
    }

    #[test]
    fn pages_used_as_tags_become_tags_and_days_become_links() {
        let mut graph = Graph::default();
        let add = |graph: &mut Graph, node: Node| {
            let id = NodeId::generate();
            if let Some(parent) = node.parent {
                graph.nodes.get_mut(&parent).unwrap().children.push(id);
            }
            graph.nodes.insert(id, node);
            id
        };
        let rust = add(&mut graph, Node::page("Rust", None));
        let plain = add(&mut graph, Node::page("Plain", None));
        let day = add(&mut graph, Node::page("Dec 19th, 2026", Some(20261219)));
        let notes = add(&mut graph, Node::page("Notes", None));
        let block = add(&mut graph, Node::block(notes, "learn #rust on #tag(\"Dec 19th, 2026\") see [[Plain]]"));
        let index = Index::build(&graph);
        let titles: Vec<String> = index.tags().into_iter().map(|(title, _)| title).collect();
        let edit = adopt(&graph, &index, titles.iter().map(String::as_str)).unwrap();
        assert_eq!(edit.tags.iter().map(|mark| mark.node).collect::<Vec<_>>(), [rust]);
        assert_eq!(
            edit.blocks,
            [EditBlock {
                block,
                content: "learn #rust on [[Dec 19th, 2026]] see [[Plain]]".into()
            }]
        );
        let _ = (plain, day);
    }
}
