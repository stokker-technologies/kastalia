/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Which pages a website export may show. A page says so itself with its `public` attribute, a
// checkbox: on makes it public, off keeps it private. A page without one follows the graph, which
// starts private, so nothing goes on a website until someone says it may.
//
// The graph's own answer is the same attribute on its hidden project page, so it syncs with the graph
// and is the same on every device.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use crate::edits::{Op, Patch, SetProperty, SetValue};
use crate::error::Error;
use crate::graph::{Graph, Kind, Node, NodeId, Property, PropertyKind};
use crate::plugin;

/* === Constants === */

/// The page attribute saying whether websites may show the page.
pub const PUBLIC: &str = "public";

/* === Implementations === */

impl Graph {
    /// Whether pages are public unless they say otherwise.
    pub fn public_by_default(&self) -> bool {
        let Some(owner) = self.project else { return false };
        self.node(owner).or_else(|| self.tombstone(owner)).and_then(public).unwrap_or(false)
    }

    /// Whether websites may show `page`: as its own attribute says, or else as the graph does.
    pub fn is_public(&self, page: NodeId) -> bool {
        self.node(page)
            .filter(|node| node.kind == Kind::Page && !self.is_project(page))
            .is_some_and(|node| public(node).unwrap_or_else(|| self.public_by_default()))
    }
}

/* === Public Functions === */

/// What `node` itself says about being public; `None` when it follows the graph. A value that reads
/// as neither yes nor no is private, since someone meant to say something.
pub fn public(node: &Node) -> Option<bool> {
    let value = node.properties.get(PUBLIC)?.value.trim().to_ascii_lowercase();
    if value.is_empty() { None } else { Some(matches!(value.as_str(), "true" | "yes")) }
}

/// The edit that makes `page` public or private, or has it follow the graph with `None`.
pub fn set_public(page: NodeId, public: Option<bool>) -> SetProperty {
    SetProperty {
        node: page,
        key: PUBLIC.to_owned(),
        value: public.map(checkbox),
    }
}

/// The operations that make the pages of the graph `graph_id` public or private unless they say
/// otherwise. They write the hidden project page, so only the workspace's own settings path may
/// commit them.
pub fn set_public_by_default(graph: &Graph, graph_id: NodeId, public: bool) -> Result<Patch, Error> {
    let mut ops = plugin::carrier(graph, graph_id)?;
    ops.push(Op::Value(SetValue {
        node: NodeId::project(graph_id),
        key: PUBLIC.to_owned(),
        value: Some(checkbox(public)),
    }));
    Ok(Patch { ops })
}

/* === Private Functions === */

fn checkbox(on: bool) -> Property {
    Property {
        kind: PropertyKind::Checkbox,
        value: on.to_string(),
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_overrides_the_graph_which_starts_private() {
        let mut graph = Graph::default();
        let ids = [NodeId(1), NodeId(2), NodeId(3)];
        let [follows, shown, kept] = ids;
        for (id, own) in [(follows, None), (shown, Some(true)), (kept, Some(false))] {
            let mut node = Node::page(format!("Page {}", id.0), None);
            if let Some(value) = set_public(id, own).value {
                node.properties.insert(PUBLIC.into(), value);
            }
            graph.nodes.insert(id, node);
        }
        let public = |graph: &Graph| ids.map(|id| graph.is_public(id));
        assert!(!graph.public_by_default());
        assert_eq!(public(&graph), [false, true, false]);

        let graph_id = NodeId(9);
        let owner = NodeId::project(graph_id);
        graph.project = Some(owner);
        let patch = set_public_by_default(&graph, graph_id, true).unwrap();
        assert!(matches!(patch.ops.as_slice(), [Op::Create(_), Op::Value(value)] if value.node == owner));
        let mut carrier = Node::page("settings", None);
        carrier.properties.insert(PUBLIC.into(), checkbox(true));
        graph.nodes.insert(owner, carrier);
        assert_eq!(public(&graph), [true, true, false]);
        assert!(!graph.is_public(owner), "the project page is never shown");
        assert_eq!(set_public_by_default(&graph, graph_id, false).unwrap().ops.len(), 1, "the project page exists already");
    }

    #[test]
    fn an_imported_value_reads_and_an_unclear_one_is_private() {
        let read = |value: &str| {
            let mut node = Node::page("Page", None);
            let value = value.to_owned();
            node.properties.insert(PUBLIC.into(), Property { kind: PropertyKind::Text, value });
            public(&node)
        };
        assert_eq!(["true", " Yes ", "false", "maybe", ""].map(read), [Some(true), Some(true), Some(false), Some(false), None]);
    }
}
