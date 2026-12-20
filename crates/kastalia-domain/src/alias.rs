/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Page aliases: other names a page answers to in links, search, completion and references.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Local Imports
use crate::graph::{Graph, Kind, Node, NodeId};
use crate::markup::normalize;

/* === Constants === */

/// The page property listing a page's other names, separated by commas, as `alias: JS, ECMAScript`.
/// A name may be written as a link, `[[JS]]`.
pub const ALIAS: &str = "alias";

/* === Public Functions === */

/// The other names `node` answers to, as written, unique ignoring case, without its own title.
pub fn aliases(node: &Node) -> Vec<String> {
    if node.kind != Kind::Page {
        return Vec::new();
    }
    let Some(property) = node.properties.get(ALIAS) else { return Vec::new() };
    parse(&property.value)
}

/// The names in an `alias` property's text: split by commas, links unwrapped, blanks and repeats
/// dropped. A YAML flow list in brackets reads the same.
pub fn parse(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    // A YAML Flow List, `[JS, ECMAScript]`, Is the Same List.
    let text = text.trim();
    let text = match text.starts_with('[') && !text.starts_with("[[") {
        true => text.trim_start_matches('[').strip_suffix(']').unwrap_or(text),
        false => text,
    };
    for part in text.split(',') {
        let name = part.trim();
        let name = name.strip_prefix("[[").and_then(|rest| rest.strip_suffix("]]")).unwrap_or(name).trim();
        let name = name.strip_prefix('#').unwrap_or(name).trim();
        if !name.is_empty() && !out.iter().any(|seen| normalize(seen) == normalize(name)) {
            out.push(name.to_owned());
        }
    }
    out
}

impl Graph {
    /// The live page with `name` among its aliases, ignoring case; the oldest when several claim it.
    /// A page's real title always wins over another page's alias: see [`Graph::find_page`].
    pub fn find_alias(&self, name: &str) -> Option<NodeId> {
        let key = normalize(name);
        if key.is_empty() {
            return None;
        }
        self.nodes
            .iter()
            .filter(|(id, node)| node.kind == Kind::Page && !node.is_project(**id) && node.properties.contains_key(ALIAS))
            .find(|(_, node)| aliases(node).iter().any(|alias| normalize(alias) == key))
            .map(|(id, _)| *id)
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{Property, PropertyKind};

    #[test]
    fn aliases_split_unwrap_and_drop_repeats() {
        assert_eq!(parse(" JS, [[ECMAScript]], js, #Script ,, "), vec!["JS", "ECMAScript", "Script"]);
        assert_eq!(parse("[Holiday, Trip]"), vec!["Holiday", "Trip"]);
    }

    #[test]
    fn a_page_is_found_by_its_alias_but_its_title_wins() {
        let mut graph = Graph::default();
        let mut javascript = Node::page("JavaScript", None);
        javascript.properties.insert(
            ALIAS.into(),
            Property {
                kind: PropertyKind::Text,
                value: "JS, Notes".into(),
            },
        );
        graph.nodes.insert(NodeId(1), javascript);
        graph.nodes.insert(NodeId(2), Node::page("Notes", None));
        assert_eq!(graph.find_page("js"), Some(NodeId(1)));
        assert_eq!(graph.find_page("Notes"), Some(NodeId(2)), "a real title wins over an alias");
        assert_eq!(graph.find_page("Nothing"), None);
    }
}
