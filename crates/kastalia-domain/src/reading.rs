/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// What a page shows beyond its own blocks: the blocks an embed stands for and the ones a query finds.
// The app, the PDF and the website all read it here, so a page means the same wherever it is read and
// only its look is each one's own.
//
// Embeds are followed through the graph alone. Queries are answered by the database, so whoever shows
// a page brings their `Answers`, and `reached` lists every block the page then shows, which is what
// has to be drawn for it.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{HashMap, HashSet};

// Third Party Imports

// Local Imports
use crate::graph::{Graph, Kind, NodeId};
use crate::label;
use crate::markup::{BlockType, Embed};
use crate::query::{Column, Field, Statement, View};

/* === Constants === */

/// How deep embeds show inside each other before one shows nothing.
const NESTING: usize = 6;

/* === Macros === */

/* === Type Aliases === */

/// The answers of query blocks, by the block. A query missing here shows as its source.
pub type Answers = HashMap<NodeId, Answer>;

/* === Structs === */

/// What a query found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Results {
    /// The table's columns, or none for a list.
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
    /// Whether more nodes matched than the rows hold: the query's limit, or the scope's, cut them.
    pub more: bool,
}

/// One result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: NodeId,
    pub kind: Kind,
    /// The page the node is on; a page is on itself.
    pub page: Option<NodeId>,
    /// The group heading, when the query groups.
    pub group: Option<String>,
    /// One text per column, `None` when the node has no value.
    pub values: Vec<Option<String>>,
}

/// A query block's question and what it found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    pub statement: Statement,
    pub results: Results,
}

/// Results shown together under one heading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group<'a> {
    /// The page the results are on, unless the query groups them by something else.
    pub page: Option<NodeId>,
    pub title: String,
    pub rows: Vec<&'a Row>,
}

/* === Enums === */

/// What an embed shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// A block with its children.
    Block(NodeId),

    /// A page's blocks.
    Page(NodeId),
}

/* === Traits === */

/* === Implementations === */

impl Source {
    /// What `embed` shows, with `labelled` naming the block a label is on; `None` when the graph no
    /// longer has it.
    pub fn of(graph: &Graph, embed: &Embed, labelled: &dyn Fn(&str) -> Option<NodeId>) -> Option<Self> {
        let block = match embed {
            Embed::Page(title) => return graph.find_page(title).map(Self::Page),
            Embed::Block(target) => *target,
            Embed::Label(name) => labelled(name)?,
        };
        graph.node(block).filter(|node| node.kind == Kind::Block).map(|_| Self::Block(block))
    }

    /// The page it is on, or is.
    pub fn page(self, graph: &Graph) -> Option<NodeId> {
        match self {
            Self::Block(block) => graph.page_of(block),
            Self::Page(page) => Some(page),
        }
    }

    /// The blocks that stand in the embed's place, each shown with its children.
    pub fn blocks(self, graph: &Graph) -> Vec<NodeId> {
        match self {
            Self::Block(block) => vec![block],
            Self::Page(page) => graph.node(page).map(|page| page.children.clone()).unwrap_or_default(),
        }
    }
}

impl Row {
    /// The text of the table cell at `index`, of `column`: a title with its references read, a page by
    /// its whole title and anything else as it is kept. `None` when the node has no value.
    pub fn cell(&self, graph: &Graph, index: usize, column: &Column, labelled: &dyn Fn(&str) -> Option<NodeId>) -> Option<String> {
        match (&column.field.value, self.kind) {
            (Field::Title, Kind::Page) => Some(graph.display_title(self.id)),
            (Field::Title, Kind::Block) => graph.ref_text_by(self.id, labelled),
            (Field::Page, _) => self.page.map(|page| graph.display_title(page)),
            _ => self.values.get(index).cloned().flatten(),
        }
    }
}

/* === Public Functions === */

/// Whether the embed or query `block` shows its blocks inside `hosts`, the embeds and queries it is in.
/// One never shows inside itself, and a query not among another's results: a few that find each other
/// would repeat their pages without end.
pub fn opens(graph: &Graph, block: NodeId, hosts: &[NodeId]) -> bool {
    let query = |id: NodeId| graph.node(id).is_some_and(|node| matches!(BlockType::of(&node.content), BlockType::Query(_)));
    !hosts.contains(&block) && hosts.len() < NESTING && !(query(block) && hosts.iter().any(|host| query(*host)))
}

/// `rows` under their headings, in their order: the group a query sorts them in, or else their page.
pub fn groups<'a>(graph: &Graph, statement: &Statement, rows: impl IntoIterator<Item = &'a Row>) -> Vec<Group<'a>> {
    let mut groups: Vec<Group<'a>> = Vec::new();
    for row in rows {
        let (page, title) = match statement.group {
            Some(_) => (None, row.group.clone().unwrap_or_else(|| "None".into())),
            None => (row.page, row.page.map(|page| graph.display_title(page)).unwrap_or_default()),
        };
        match groups.last_mut().filter(|group| group.page == page && group.title == title) {
            Some(group) => group.rows.push(row),
            None => groups.push(Group { page, title, rows: vec![row] }),
        }
    }
    groups
}

/// Every block `pages` show, each once: their own, and through embeds and the queries in `answers`
/// the ones of other pages, as far as `shown` says the reader may see those.
pub fn reached(graph: &Graph, pages: &[NodeId], answers: &Answers, shown: &dyn Fn(NodeId) -> bool) -> Vec<NodeId> {
    let labels = label::labels(graph);
    let labelled = |name: &str| labels.get(name).copied();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut stack: Vec<NodeId> = Vec::new();
    for page in pages.iter().rev() {
        stack.extend(graph.node(*page).into_iter().flat_map(|node| node.children.iter().rev()));
    }
    while let Some(block) = stack.pop() {
        let Some(node) = graph.node(block).filter(|_| seen.insert(block)) else { continue };
        out.push(block);
        stack.extend(node.children.iter().rev());
        match BlockType::of(&node.content) {
            BlockType::Embed(embed) => {
                let source = Source::of(graph, &embed, &labelled).filter(|source| source.page(graph).is_some_and(shown));
                stack.extend(source.into_iter().flat_map(|source| source.blocks(graph).into_iter().rev()));
            }
            BlockType::Query(_) => {
                let listed = answers.get(&block).filter(|answer| answer.statement.view != View::Table);
                let rows = listed.into_iter().flat_map(|answer| answer.results.rows.iter().rev());
                stack.extend(rows.filter(|row| row.kind == Kind::Block && row.page.is_some_and(shown)).map(|row| row.id));
            }
            _ => {}
        }
    }
    out
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::Node;
    use crate::markup;
    use crate::query;

    fn page(graph: &mut Graph, title: &str, blocks: &[&str]) -> (NodeId, Vec<NodeId>) {
        let page = NodeId::generate();
        let mut node = Node::page(title, None);
        for text in blocks {
            let block = NodeId::generate();
            graph.nodes.insert(block, Node::block(page, *text));
            node.children.push(block);
        }
        let children = node.children.clone();
        graph.nodes.insert(page, node);
        (page, children)
    }

    fn row(id: NodeId, page: NodeId, group: Option<&str>) -> Row {
        Row {
            id,
            kind: Kind::Block,
            page: Some(page),
            group: group.map(str::to_owned),
            values: Vec::new(),
        }
    }

    #[test]
    fn a_page_reaches_what_its_embeds_and_queries_show() {
        let mut graph = Graph::default();
        let (ideas, idea) = page(&mut graph, "Ideas", &["A", &markup::page_embed("Home")]);
        let (tasks, task) = page(&mut graph, "Tasks", &["B", "C"]);
        let (home, own) = page(&mut graph, "Home", &[&markup::page_embed("Ideas"), "```query\nlist\n```", &markup::page_embed("Gone")]);
        let found = Answer {
            results: Results {
                rows: vec![row(task[1], tasks, None)],
                ..Results::default()
            },
            ..Answer::default()
        };
        let mut answers = Answers::from([(own[1], found)]);
        let all = reached(&graph, &[home], &answers, &|_| true);
        assert_eq!(all.len(), 6, "each block once, though the two pages embed each other: {all:?}");
        for block in own.iter().chain(&idea).chain([&task[1]]) {
            assert!(all.contains(block));
        }
        assert_eq!(reached(&graph, &[home], &answers, &|page| page != tasks && page != ideas), own);
        assert!(opens(&graph, own[1], &[own[0]]) && opens(&graph, own[0], &[own[1]]));
        assert!(!opens(&graph, own[0], &[own[0]]) && !opens(&graph, own[1], &[own[1], own[0]]), "no query among a query's results");
        answers.get_mut(&own[1]).unwrap().statement.view = View::Table;
        assert!(!reached(&graph, &[home], &answers, &|_| true).contains(&task[1]), "a table shows only texts");
    }

    #[test]
    fn results_are_grouped_by_page_or_as_the_query_says() {
        let mut graph = Graph::default();
        let (one, a) = page(&mut graph, "One", &["A", "B"]);
        let (two, b) = page(&mut graph, "Two", &["C"]);
        let rows = [row(a[0], one, None), row(a[1], one, Some("High")), row(b[0], two, Some("High"))];
        let titles = |text: &str| {
            let statement = query::parse(text).statement;
            groups(&graph, &statement, &rows).into_iter().map(|group| (group.title, group.page, group.rows.len())).collect::<Vec<_>>()
        };
        assert_eq!(titles("list"), [("One".into(), Some(one), 2), ("Two".into(), Some(two), 1)]);
        assert_eq!(titles("list\ngroup by priority"), [("None".into(), None, 1), ("High".into(), None, 2)]);
    }
}
