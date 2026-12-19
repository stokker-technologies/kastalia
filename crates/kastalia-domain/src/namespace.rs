/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Page namespaces: a page may sit under a parent page, as `Projects/Acme` sits under `Projects`.
// The link is the page's `parent` property, a node value, so it is a real relation that a rename of
// either page keeps; a slash title is only how a new page names where it goes.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet, HashSet};

// Third Party Imports

// Local Imports
use crate::graph::{Graph, Kind, NodeId, Property, PropertyKind};
use crate::markup::normalize;

/* === Constants === */

/// The page property that links a page to its parent page.
pub const PARENT: &str = "parent";

/// What separates the parts of a namespaced title, as in `Projects/Acme`.
pub const SEPARATOR: char = '/';

/// How a namespace divider is shown: the separator with a space on each side, as in
/// `Projects / Acme`. Titles are stored with a bare [`SEPARATOR`]; only display adds the spaces.
pub const DIVIDER: &str = " / ";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The pages under each page, and the pages under none, all by title.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hierarchy {
    /// Named pages with no live parent, by title. Journals are left out.
    pub roots: Vec<NodeId>,
    pub children: BTreeMap<NodeId, Vec<NodeId>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Hierarchy {
    /// The pages directly under `page`, by title.
    pub fn children_of(&self, page: NodeId) -> &[NodeId] {
        self.children.get(&page).map_or(&[], Vec::as_slice)
    }

    /// Every page in tree order with its depth, entering only the pages `open` says are expanded.
    pub fn rows(&self, open: impl Fn(NodeId) -> bool) -> Vec<(NodeId, usize)> {
        let mut out = Vec::new();
        let mut stack: Vec<(NodeId, usize)> = self.roots.iter().rev().map(|page| (*page, 0)).collect();
        while let Some((page, depth)) = stack.pop() {
            out.push((page, depth));
            if open(page) {
                stack.extend(self.children_of(page).iter().rev().map(|child| (*child, depth + 1)));
            }
        }
        out
    }
}

impl Graph {
    /// The live page `page` is filed under, if any. A link to a deleted page, a block or the page
    /// itself counts as none, so a deleted parent leaves its children at the top level.
    pub fn page_parent(&self, page: NodeId) -> Option<NodeId> {
        let property = self.nodes.get(&page)?.properties.get(PARENT)?;
        let parent = NodeId::parse(&property.value)?;
        (parent != page && self.nodes.get(&parent).is_some_and(|node| node.kind == Kind::Page && node.journal.is_none())).then_some(parent)
    }

    /// The pages above `page`, outermost first. A cycle, which concurrent moves on two devices can
    /// make, ends the chain before it repeats a page.
    pub fn page_ancestors(&self, page: NodeId) -> Vec<NodeId> {
        let mut seen = HashSet::from([page]);
        let mut out = Vec::new();
        let mut current = page;
        while let Some(parent) = self.page_parent(current) {
            if !seen.insert(parent) {
                break;
            }
            out.push(parent);
            current = parent;
        }
        out.reverse();
        out
    }

    /// The pages directly under `page`, by title.
    pub fn page_children(&self, page: NodeId) -> Vec<NodeId> {
        let mut children: Vec<NodeId> = self
            .nodes
            .iter()
            .filter(|(id, node)| node.kind == Kind::Page && self.page_parent(**id) == Some(page))
            .map(|(id, _)| *id)
            .collect();
        self.sort_by_title(&mut children);
        children
    }

    /// The named pages as a tree. A page caught in a cycle of parent links becomes a root when it
    /// has the lowest id of its cycle, so every page appears exactly once.
    pub fn hierarchy(&self) -> Hierarchy {
        let pages: Vec<NodeId> =
            self.nodes.iter().filter(|(_, node)| node.kind == Kind::Page && node.journal.is_none()).map(|(id, _)| *id).collect();
        let mut hierarchy = Hierarchy::default();
        for page in &pages {
            match self.page_parent(*page) {
                Some(parent) if !self.cycle_root(*page) => hierarchy.children.entry(parent).or_default().push(*page),
                _ => hierarchy.roots.push(*page),
            }
        }
        self.sort_by_title(&mut hierarchy.roots);
        for children in hierarchy.children.values_mut() {
            self.sort_by_title(children);
        }
        hierarchy
    }

    /// The last part of a page's title, as it shows under its parent: `Acme` for `Projects/Acme`
    /// under `Projects`. A title that does not start with its parent's keeps its whole title.
    pub fn short_title(&self, page: NodeId) -> String {
        let Some(node) = self.nodes.get(&page) else { return String::new() };
        let Some(parent) = self.page_parent(page).and_then(|parent| self.nodes.get(&parent)) else { return node.title.clone() };
        let (Some(own), above) = (parts(&node.title), parts(&parent.title).unwrap_or_else(|| vec![parent.title.trim()])) else {
            return node.title.clone();
        };
        let under = own.len() > above.len() && own.iter().zip(&above).all(|(own, above)| normalize(own) == normalize(above));
        match under {
            true => own[above.len()..].join(&SEPARATOR.to_string()),
            false => node.title.clone(),
        }
    }

    /// The namespace trail of `page`: the pages above it, outermost first, then the page itself,
    /// each with the title it shows at that level, as `Projects` then `Acme` for `Projects/Acme`,
    /// [displayed](display).
    /// Every breadcrumb of a page is built from this.
    pub fn page_path(&self, page: NodeId) -> Vec<(NodeId, String)> {
        let mut path: Vec<(NodeId, String)> =
            self.page_ancestors(page).into_iter().map(|above| (above, display(&self.short_title(above)))).collect();
        if self.nodes.contains_key(&page) {
            path.push((page, display(&self.short_title(page))));
        }
        path
    }

    /// The whole title of `page` as it is shown, its namespace parts divided by [`DIVIDER`].
    pub fn display_title(&self, page: NodeId) -> String {
        self.nodes.get(&page).map(|node| display(&node.title)).unwrap_or_default()
    }

    /// Whether `page` closes a cycle of parent links and has the lowest id on it.
    fn cycle_root(&self, page: NodeId) -> bool {
        let mut on_chain = BTreeSet::from([page]);
        let mut current = page;
        while let Some(parent) = self.page_parent(current) {
            if parent == page {
                return on_chain.first() == Some(&page);
            }
            if !on_chain.insert(parent) {
                return false;
            }
            current = parent;
        }
        false
    }

    fn sort_by_title(&self, pages: &mut [NodeId]) {
        pages.sort_by_cached_key(|page| (self.nodes.get(page).map(|node| normalize(&node.title)).unwrap_or_default(), *page));
    }
}

/* === Public Functions === */

/// The parts of a namespaced title, trimmed: `["Projects", "Acme"]` for `Projects / Acme`. `None`
/// for a title with no separator or with an empty part, such as `a//b` or a URL, which stays flat.
pub fn parts(title: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = title.split(SEPARATOR).map(str::trim).collect();
    (parts.len() > 1 && parts.iter().all(|part| !part.is_empty())).then_some(parts)
}

/// A title as it is stored and compared: trimmed, and with a namespaced title's parts trimmed and
/// joined by a bare separator, so `Projects / Acme` and `Projects/Acme` name the same page.
pub fn canonical(title: &str) -> String {
    match parts(title) {
        Some(parts) => parts.join(&SEPARATOR.to_string()),
        None => title.trim().to_owned(),
    }
}

/// A title as it is shown: a namespaced title's parts joined by [`DIVIDER`], as `Projects / Acme`
/// for `Projects/Acme`. Any other title is shown as it is.
pub fn display(title: &str) -> String {
    match parts(title) {
        Some(parts) => parts.join(DIVIDER),
        None => title.to_owned(),
    }
}

/// The title of the page a namespaced title sits under: `Projects/Acme` for `Projects/Acme/Q1`.
/// `None` for a flat title.
pub fn parent_title(title: &str) -> Option<String> {
    ancestor_titles(title).pop()
}

/// The titles of the pages above a namespaced title, outermost first: `Projects` and
/// `Projects/Acme` for `Projects/Acme/Q1`. Empty for a flat title.
pub fn ancestor_titles(title: &str) -> Vec<String> {
    let Some(parts) = parts(title) else { return Vec::new() };
    (1..parts.len()).map(|count| parts[..count].join(&SEPARATOR.to_string())).collect()
}

/// The `parent` property value that files a page under `parent`.
pub fn parent_property(parent: NodeId) -> Property {
    Property {
        kind: PropertyKind::Node,
        value: parent.to_string(),
    }
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::Node;

    fn page(graph: &mut Graph, id: u128, title: &str, parent: Option<u128>) {
        let mut node = Node::page(title, None);
        if let Some(parent) = parent {
            node.properties.insert(PARENT.to_owned(), parent_property(NodeId(parent)));
        }
        graph.nodes.insert(NodeId(id), node);
    }

    #[test]
    fn titles_split_into_trimmed_parts() {
        assert_eq!(parts("Projects / Acme/Q1"), Some(vec!["Projects", "Acme", "Q1"]));
        assert_eq!(parts("Projects"), None);
        assert_eq!(parts("https://example.com"), None);
        assert_eq!(parts("a/"), None);
        assert_eq!(ancestor_titles("Projects / Acme/Q1"), vec!["Projects".to_owned(), "Projects/Acme".to_owned()]);
        assert!(ancestor_titles("Rust").is_empty());
        assert_eq!(canonical(" Projects / Acme /Q1 "), "Projects/Acme/Q1");
        assert_eq!(canonical(" https://example.com "), "https://example.com");
        assert_eq!(parent_title("Projects / Acme/Q1").as_deref(), Some("Projects/Acme"));
        assert_eq!(parent_title("Projects"), None);
        assert_eq!(display("Projects/Acme /Q1"), "Projects / Acme / Q1");
        assert_eq!(display("https://example.com"), "https://example.com");
    }

    #[test]
    fn hierarchy_nests_children_by_title() {
        let mut graph = Graph::default();
        page(&mut graph, 1, "Projects", None);
        page(&mut graph, 2, "Projects/Zeta", Some(1));
        page(&mut graph, 3, "Projects/Acme", Some(1));
        page(&mut graph, 4, "Projects/Acme/Q1", Some(3));
        page(&mut graph, 5, "Areas", None);
        graph.nodes.insert(NodeId(6), Node::page("Dec 16th, 2026", Some(20_261_216)));

        let hierarchy = graph.hierarchy();
        assert_eq!(hierarchy.roots, vec![NodeId(5), NodeId(1)]);
        assert_eq!(hierarchy.children_of(NodeId(1)), &[NodeId(3), NodeId(2)]);
        assert_eq!(hierarchy.rows(|_| true), vec![(NodeId(5), 0), (NodeId(1), 0), (NodeId(3), 1), (NodeId(4), 2), (NodeId(2), 1)]);
        assert_eq!(hierarchy.rows(|page| page != NodeId(3)), vec![(NodeId(5), 0), (NodeId(1), 0), (NodeId(3), 1), (NodeId(2), 1)]);
        assert_eq!(graph.page_ancestors(NodeId(4)), vec![NodeId(1), NodeId(3)]);
        assert_eq!(graph.page_children(NodeId(1)), vec![NodeId(3), NodeId(2)]);
        assert_eq!(graph.short_title(NodeId(4)), "Q1");
        assert_eq!(graph.short_title(NodeId(1)), "Projects");
        assert_eq!(graph.page_path(NodeId(4)), vec![(NodeId(1), "Projects".into()), (NodeId(3), "Acme".into()), (NodeId(4), "Q1".into())]);
        assert_eq!(graph.page_path(NodeId(5)), vec![(NodeId(5), "Areas".into())]);
    }

    #[test]
    fn a_moved_page_keeps_its_whole_title() {
        let mut graph = Graph::default();
        page(&mut graph, 1, "Areas", None);
        page(&mut graph, 2, "Reading List", Some(1));
        assert_eq!(graph.short_title(NodeId(2)), "Reading List");
    }

    #[test]
    fn a_deleted_parent_leaves_children_at_the_top() {
        let mut graph = Graph::default();
        page(&mut graph, 2, "Projects/Acme", Some(1));
        assert_eq!(graph.page_parent(NodeId(2)), None);
        assert_eq!(graph.hierarchy().roots, vec![NodeId(2)]);
    }

    #[test]
    fn a_cycle_still_lists_every_page_once() {
        let mut graph = Graph::default();
        page(&mut graph, 1, "A", Some(2));
        page(&mut graph, 2, "B", Some(1));
        let hierarchy = graph.hierarchy();
        assert_eq!(hierarchy.roots, vec![NodeId(1)]);
        assert_eq!(hierarchy.rows(|_| true), vec![(NodeId(1), 0), (NodeId(2), 1)]);
        assert_eq!(graph.page_ancestors(NodeId(1)), vec![NodeId(2)]);
    }
}
