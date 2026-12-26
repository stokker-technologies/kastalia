/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A page's table of contents: its heading blocks in outline order.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Local Imports
use crate::graph::{Graph, NodeId};
use crate::markup::{self, PrefixKind};

/* === Structs === */

/// One heading of a page: a block opening with `=` to `======`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heading {
    pub block: NodeId,

    /// One for `=`, up to six for `======`.
    pub level: u8,

    /// The heading's text as a reader sees it, on one line.
    pub text: String,
}

/* === Public Functions === */

/// The headings on `page` in outline order, folded blocks included.
pub fn headings(graph: &Graph, page: NodeId) -> Vec<Heading> {
    graph
        .subtree(page)
        .into_iter()
        .filter(|id| *id != page)
        .filter_map(|id| {
            let node = graph.node(id)?;
            let prefix = markup::prefix(&node.content)?;
            let PrefixKind::Heading(level) = prefix.kind else { return None };
            let text = markup::plain(&node.content[prefix.len..]).split_whitespace().collect::<Vec<_>>().join(" ");
            (!text.is_empty()).then_some(Heading { block: id, level, text })
        })
        .collect()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::Node;

    #[test]
    fn headings_follow_outline_order_with_their_levels() {
        let mut graph = Graph::default();
        let page = NodeId(1);
        graph.nodes.insert(page, Node::page("Essay", None));
        for (id, parent, content) in
            [(2, 1, "= Intro"), (3, 2, "plain text"), (4, 2, "== *Why* it matters"), (5, 1, "=no space"), (6, 1, "= "), (7, 1, "= Close")]
        {
            graph.nodes.insert(NodeId(id), Node::block(NodeId(parent), content));
            graph.attach(NodeId(parent), NodeId(id));
        }
        let found: Vec<(u8, String)> = headings(&graph, page).into_iter().map(|heading| (heading.level, heading.text)).collect();
        assert_eq!(found, [(1, "Intro".into()), (2, "Why it matters".into()), (1, "Close".into())]);
    }
}
