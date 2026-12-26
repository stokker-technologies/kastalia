/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Deterministic generated graphs for benchmarks and tests: pages of nested blocks with links, tags and markup.
// The same shape always yields the same ids and text, so benchmark baselines compare like with like.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use crate::graph::{Graph, Kind, Node, NodeId, Property, PropertyKind};
use crate::task::{DEADLINE, Day, PRIORITY, STATUS};

/* === Constants === */

/// Words block text is drawn from; page titles reuse them, so unlinked mentions occur naturally.
const WORDS: [&str; 24] = [
    "graph",
    "outline",
    "journal",
    "rust",
    "storage",
    "query",
    "index",
    "render",
    "editor",
    "sync",
    "harmos",
    "block",
    "page",
    "link",
    "history",
    "undo",
    "theme",
    "layout",
    "cursor",
    "schema",
    "property",
    "search",
    "tag",
    "reference",
];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The size of a generated graph.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub pages: usize,
    pub blocks_per_page: usize,
    /// The deepest nesting level below a page's top-level blocks.
    pub depth: usize,
}

/// A generated graph and the ids benchmarks act on.
pub struct Fixture {
    pub graph: Graph,
    pub pages: Vec<NodeId>,
    /// A page many blocks reference, for backlink queries.
    pub popular: NodeId,
}

/// A small deterministic xorshift generator, so fixtures need no random-number dependency.
struct Sequence(u64);

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Shape {
    /// About 20,000 blocks over 1,000 pages.
    pub const LARGE: Self = Self {
        pages: 1_000,
        blocks_per_page: 20,
        depth: 3,
    };

    /// About 100,000 blocks over 5,000 pages, the size query refreshes are measured at.
    pub const HUGE: Self = Self {
        pages: 5_000,
        blocks_per_page: 20,
        depth: 3,
    };

    /// About 2,000 blocks over 100 pages.
    pub const SMALL: Self = Self {
        pages: 100,
        blocks_per_page: 20,
        depth: 3,
    };

    pub fn blocks(&self) -> usize {
        self.pages * self.blocks_per_page
    }
}

impl Sequence {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound.max(1) as u64) as usize
    }

    /// A fresh UUIDv7-shaped id: a time-ordered high half and a generated low half.
    fn id(&mut self, index: usize) -> NodeId {
        let time = 0x0190_0000_0000_u128 + index as u128;
        NodeId((time << 80) | (0x7 << 76) | (u128::from(self.next()) & 0x0FFF_FFFF_FFFF_FFFF))
    }
}

/* === Public Functions === */

/// Generates a graph of `shape`: titled pages whose blocks nest up to `shape.depth` levels and carry
/// markup, page links, tags and plain mentions of other titles.
pub fn generate(shape: Shape) -> Fixture {
    let mut sequence = Sequence(0x5EED_5EED_5EED_5EED);
    let mut graph = Graph::default();
    let mut index = 0;
    let titles: Vec<String> = (0..shape.pages).map(title).collect();
    let mut pages = Vec::with_capacity(shape.pages);
    for page_title in &titles {
        let page = sequence.id(index);
        index += 1;
        graph.nodes.insert(page, Node::page(page_title.clone(), None));
        pages.push(page);
    }
    let popular = pages[0];
    for &page in &pages {
        // The Chain of Open Ancestors at Each Depth; a Block Hangs Under One of Them.
        let mut chain = vec![page];
        for _ in 0..shape.blocks_per_page {
            let depth = sequence.below(chain.len().min(shape.depth + 1));
            chain.truncate(depth + 1);
            let parent = chain[depth];
            let block = sequence.id(index);
            index += 1;
            let text = content(&mut sequence, &titles);
            let order = graph.order_at(parent, graph.nodes[&parent].children.len(), None);
            graph.nodes.insert(block, Node { order, ..Node::block(parent, text) });
            graph.nodes.get_mut(&parent).expect("parent exists").children.push(block);
            chain.push(block);
        }
    }
    Fixture { graph, pages, popular }
}

/// Gives the graph what queries look for: every tenth page becomes a journal day, about one block
/// in ten becomes a task with a status, a deadline and, for some, a priority, and one in fifty says
/// "follow up".
pub fn add_tasks(fixture: &mut Fixture) {
    let mut sequence = Sequence(0x7A5C_7A5C_7A5C_7A5C);
    let first = Day { year: 2026, month: 1, day: 1 };
    for (index, page) in fixture.pages.iter().enumerate().filter(|(index, _)| index % 10 == 5) {
        let day = first.add_days(i64::try_from(index / 10).unwrap_or(0));
        let node = fixture.graph.nodes.get_mut(page).expect("page exists");
        node.name = day.to_text();
        node.journal = Some(u32::try_from(day.year).unwrap_or(0) * 10_000 + day.month * 100 + day.day);
    }
    let text = |value: &str| Property {
        kind: PropertyKind::Text,
        value: value.to_owned(),
    };
    for node in fixture.graph.nodes.values_mut().filter(|node| node.kind == Kind::Block) {
        if sequence.below(50) == 0 {
            node.content.push_str(" follow up");
        }
        if sequence.below(10) != 0 {
            continue;
        }
        let status = ["todo", "todo", "doing", "done", "done", "canceled"][sequence.below(6)];
        node.properties.insert(STATUS.into(), text(status));
        let deadline = first.add_days(i64::try_from(sequence.below(730)).unwrap_or(0));
        node.properties.insert(
            DEADLINE.into(),
            Property {
                kind: PropertyKind::Date,
                value: deadline.to_text(),
            },
        );
        if sequence.below(3) == 0 {
            node.properties.insert(PRIORITY.into(), text(["urgent", "high", "medium", "low"][sequence.below(4)]));
        }
    }
}

/* === Private Functions === */

fn title(page: usize) -> String {
    format!("{} {}", capitalize(WORDS[page % WORDS.len()]), page)
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|first| first.to_ascii_uppercase().to_string() + chars.as_str()).unwrap_or_default()
}

/// Ten or so words with, at the usual rates of a real outline, a link, a tag, emphasis and code.
fn content(sequence: &mut Sequence, titles: &[String]) -> String {
    let mut text = String::new();
    for word in 0..8 + sequence.below(8) {
        if word > 0 {
            text.push(' ');
        }
        match sequence.below(20) {
            0 => text.push_str(&format!("[[{}]]", titles[0])),
            1 => text.push_str(&format!("[[{}]]", titles[sequence.below(titles.len())])),
            2 => text.push_str(&format!("#{}", WORDS[sequence.below(WORDS.len())])),
            3 => text.push_str(&format!("*{}*", WORDS[sequence.below(WORDS.len())])),
            4 => text.push_str(&format!("`{}`", WORDS[sequence.below(WORDS.len())])),
            5 => text.push_str(&titles[sequence.below(titles.len())]),
            _ => text.push_str(WORDS[sequence.below(WORDS.len())]),
        }
    }
    text
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generation_is_deterministic_and_well_formed() {
        let first = generate(Shape::SMALL);
        let second = generate(Shape::SMALL);
        assert_eq!(first.graph, second.graph);
        assert_eq!(first.graph.nodes.len(), Shape::SMALL.pages + Shape::SMALL.blocks());
        for (id, node) in &first.graph.nodes {
            for child in &node.children {
                assert_eq!(first.graph.nodes[child].parent, Some(*id));
            }
        }
        assert!(!first.graph.backlinks(first.popular).is_empty(), "the popular page is referenced");
    }
}
