/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Outlines as plain text, the way outliners copy, paste and store them: one `- ` bullet per block,
// children indented beneath it, a block's further lines indented to its text, and Logseq-style
// `key:: value` lines right after a bullet as its properties. Reading also takes `*`, `+` and `1.`
// bullets, tabs or spaces, and text with no bullets at all, where each paragraph becomes a block.
// Block text is carried as written; converting markup between dialects is the caller's business.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use crate::edits::{Entry, ImportedBlock, JoinBlock, MoveBlock, PasteBlocks};
use crate::error::Error;
use crate::graph::{Graph, NodeId, Property, PropertyKind};
use crate::order;

/* === Constants === */

/// The property that folds a block, as Logseq writes it.
const COLLAPSED: &str = "collapsed";

/* === Structs === */

/// One block of a text outline, with the blocks beneath it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextBlock {
    pub content: String,
    pub properties: Vec<(String, String)>,
    pub collapsed: bool,
    pub children: Vec<TextBlock>,
}

/// A bullet line being read: its indentation, the column its text starts at and the block.
struct Open {
    indent: usize,
    column: usize,
    block: TextBlock,
    /// Whether a further line that is not a property has been read, so later `key:: value` lines
    /// are text.
    texted: bool,
}

/* === Implementations === */

impl TextBlock {
    pub fn new(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            ..Self::default()
        }
    }

    /// How many blocks this is, counting every block beneath it.
    pub fn count(&self) -> usize {
        1 + self.children.iter().map(Self::count).sum::<usize>()
    }
}

/* === Public Functions === */

/// Reads `text` as an outline. Text with bullets is read by its indentation; text without any is
/// read as paragraphs, one block per run of lines between blank lines.
pub fn parse(text: &str) -> Vec<TextBlock> {
    read(text, false)
}

/// Reads `text` as [`parse`] does, for text in Kastalia's own markup, where a line that opens with
/// `+ ` is an item of a numbered list and keeps its mark.
pub fn parse_markup(text: &str) -> Vec<TextBlock> {
    read(text, true)
}

fn read(text: &str, numbered: bool) -> Vec<TextBlock> {
    let text = text.replace("\r\n", "\n");
    let has_bullets = text.lines().any(|line| bullet(line).is_some());
    if !has_bullets {
        return paragraphs(&text);
    }
    let mut roots: Vec<TextBlock> = Vec::new();
    let mut stack: Vec<Open> = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        let indent = indent_width(line);
        // Inside a Fence Every Line Is Text of the Open Block, Bullets Included.
        if !fenced && let Some((marker, rest)) = bullet(line) {
            while stack.last().is_some_and(|open| open.indent >= indent) {
                close(&mut stack, &mut roots);
            }
            let column = indent + marker;
            let is_item = numbered && line.trim_start().starts_with("+ ");
            stack.push(Open {
                indent,
                column,
                block: TextBlock::new(if is_item { format!("+ {rest}") } else { rest.to_owned() }),
                texted: false,
            });
            fenced = toggles_fence(rest, false);
            continue;
        }
        let Some(open) = stack.last_mut() else {
            // Text Before the First Bullet Is a Block of Its Own.
            if !line.trim().is_empty() {
                roots.push(TextBlock::new(line.trim()));
            }
            continue;
        };
        let body = strip_columns(line, open.column);
        if !fenced
            && !open.texted
            && let Some((key, value)) = property(body)
        {
            if key == COLLAPSED {
                open.block.collapsed = value == "true";
            } else {
                open.block.properties.push((key.to_owned(), value.to_owned()));
            }
            continue;
        }
        if !fenced && line.trim().is_empty() {
            continue;
        }
        if !open.block.content.is_empty() {
            open.block.content.push('\n');
        }
        open.block.content.push_str(body);
        open.texted = true;
        fenced = toggles_fence(body, fenced);
    }
    while !stack.is_empty() {
        close(&mut stack, &mut roots);
    }
    roots
}

/// Writes `blocks` as a bulleted outline, children indented by two spaces and a block's further
/// lines indented to its text.
pub fn write(blocks: &[TextBlock]) -> String {
    let mut out = String::new();
    for block in blocks {
        write_block(block, 0, &mut out);
    }
    out
}

/// The outline of `roots` in `graph`, each with every block beneath it.
pub fn of_blocks(graph: &Graph, roots: &[NodeId]) -> Vec<TextBlock> {
    roots.iter().filter_map(|root| text_block(graph, *root)).collect()
}

/// The edit that pastes `blocks` at `target`, whose text is split at the caret into `before` and
/// `after`: the first block's text goes in at the caret and its children beneath the target, and the
/// other blocks follow the target as siblings, all as one `PasteBlocks`.
pub fn paste(
    graph: &Graph, target: NodeId, before: &str, after: &str, blocks: &[TextBlock], mut allocate: impl FnMut() -> NodeId,
) -> Result<PasteBlocks, Error> {
    let node = graph.require_block(target)?;
    let Some((first, rest)) = blocks.split_first() else {
        return Ok(PasteBlocks {
            block: target,
            content: format!("{before}{after}"),
            properties: Vec::new(),
            blocks: Vec::new(),
        });
    };
    let mut paste = PasteBlocks {
        block: target,
        content: format!("{before}{}{after}", first.content),
        properties: if before.trim().is_empty() && after.trim().is_empty() { entries(first) } else { Vec::new() },
        blocks: Vec::new(),
    };
    let mut last = node.children.last().and_then(|child| graph.node(*child)).map(|child| child.order.clone());
    for child in &first.children {
        let order = order::between(last.as_deref(), None);
        place(child, target, order.clone(), &mut allocate, &mut paste.blocks);
        last = Some(order);
    }
    if let Some(parent) = node.parent {
        let next = graph.position(target).and_then(|(parent, index)| graph.node(parent)?.children.get(index + 1).copied());
        let next = next.and_then(|next| graph.node(next)).map(|next| next.order.clone());
        let mut before = node.order.clone();
        for block in rest {
            let order = order::between(Some(&before), next.as_deref());
            place(block, parent, order.clone(), &mut allocate, &mut paste.blocks);
            before = order;
        }
    }
    Ok(paste)
}

/// The edit that joins `block` into `into`, the block shown above it, as Backspace at the start of a
/// block does: `into` takes `content`, and the block's children stay where they were seen. Under its
/// own parent they take the block's place; under any other block they follow its children.
pub fn join(graph: &Graph, block: NodeId, into: NodeId, content: String) -> Result<JoinBlock, Error> {
    let node = graph.require_block(block)?;
    graph.require_block(into)?;
    let (before, after) = match node.parent == Some(into) {
        true => {
            let (parent, index) = graph.position(block).ok_or(Error::NotMergeable(block))?;
            let siblings = &graph.require(parent)?.children;
            let order_of =
                |at: Option<usize>| at.and_then(|at| siblings.get(at)).and_then(|id| graph.node(*id)).map(|node| node.order.clone());
            (order_of(index.checked_sub(1)), order_of(Some(index + 1)))
        }
        false => {
            let last = graph.require(into)?.children.last().and_then(|id| graph.node(*id)).map(|node| node.order.clone());
            (last, None)
        }
    };
    let mut previous = before;
    let moves = node
        .children
        .iter()
        .map(|child| {
            let key = order::between(previous.as_deref(), after.as_deref());
            previous = Some(key.clone());
            MoveBlock { block: *child, parent: into, order: key }
        })
        .collect();
    Ok(JoinBlock { block, into, content, moves })
}

/// Whether pasting `text` should make blocks rather than go into the edited block as text: it holds
/// more than one block, or a block with children.
pub fn is_outline(blocks: &[TextBlock]) -> bool {
    blocks.len() > 1 || blocks.iter().any(|block| !block.children.is_empty() || !block.properties.is_empty())
}

/// A `key:: value` property line.
pub fn property(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once(":: ")?;
    let key = key.trim();
    let valid = !key.is_empty() && key.chars().all(|letter| letter.is_alphanumeric() || matches!(letter, '-' | '_' | '/' | '.'));
    valid.then(|| (key, value.trim()))
}

/* === Private Functions === */

fn text_block(graph: &Graph, id: NodeId) -> Option<TextBlock> {
    let node = graph.node(id)?;
    Some(TextBlock {
        content: node.content.clone(),
        properties: Vec::new(),
        collapsed: false,
        children: node.children.iter().filter_map(|child| text_block(graph, *child)).collect(),
    })
}

fn write_block(block: &TextBlock, depth: usize, out: &mut String) {
    let pad = "  ".repeat(depth);
    let mut lines = block.content.split('\n');
    out.push_str(&pad);
    out.push_str("- ");
    out.push_str(lines.next().unwrap_or_default());
    out.push('\n');
    let write_line = |line: &str, out: &mut String| {
        if !line.is_empty() {
            out.push_str(&pad);
            out.push_str("  ");
            out.push_str(line);
        }
        out.push('\n');
    };
    for (key, value) in &block.properties {
        write_line(&format!("{key}:: {value}"), out);
    }
    if block.collapsed && !block.children.is_empty() {
        write_line(&format!("{COLLAPSED}:: true"), out);
    }
    for line in lines {
        write_line(line, out);
    }
    for child in &block.children {
        write_block(child, depth + 1, out);
    }
}

/// Places `block` under `parent` at `order`, its children after it, parents first.
fn place(block: &TextBlock, parent: NodeId, order: String, allocate: &mut impl FnMut() -> NodeId, out: &mut Vec<ImportedBlock>) {
    let id = allocate();
    out.push(ImportedBlock {
        id,
        parent,
        order,
        content: block.content.clone(),
        collapsed: block.collapsed && !block.children.is_empty(),
        properties: entries(block),
    });
    let mut before: Option<String> = None;
    for child in &block.children {
        let order = order::between(before.as_deref(), None);
        place(child, id, order.clone(), allocate, out);
        before = Some(order);
    }
}

/// A block's text properties as typed entries.
fn entries(block: &TextBlock) -> Vec<Entry> {
    block
        .properties
        .iter()
        .filter(|(key, _)| !key.is_empty())
        .map(|(key, value)| Entry {
            key: key.to_lowercase(),
            value: Property {
                kind: kind_of(value),
                value: value.clone(),
            },
        })
        .collect()
}

/// The property kind a written value reads as.
pub fn kind_of(value: &str) -> PropertyKind {
    let bytes = value.as_bytes();
    if matches!(value, "true" | "false") {
        PropertyKind::Checkbox
    } else if value.parse::<f64>().is_ok() {
        PropertyKind::Number
    } else if bytes.len() == 10 && bytes[4] == b'-' && bytes[7] == b'-' && value.chars().filter(char::is_ascii_digit).count() == 8 {
        PropertyKind::Date
    } else {
        PropertyKind::Text
    }
}

fn close(stack: &mut Vec<Open>, roots: &mut Vec<TextBlock>) {
    let Some(mut open) = stack.pop() else { return };
    // A Block's Text Ends at Its Last Line of Text, Not at Blank Lines Inside a Fence's Tail.
    let trimmed = open.block.content.trim_end_matches('\n').len();
    open.block.content.truncate(trimmed);
    match stack.last_mut() {
        Some(parent) => parent.block.children.push(open.block),
        None => roots.push(open.block),
    }
}

/// Paragraphs of text with no bullets, each a block, keeping fenced code whole.
fn paragraphs(text: &str) -> Vec<TextBlock> {
    let mut out = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        if !fenced && line.trim().is_empty() {
            if !current.is_empty() {
                out.push(TextBlock::new(current.join("\n")));
                current.clear();
            }
            continue;
        }
        current.push(line);
        fenced = toggles_fence(line.trim_start(), fenced);
    }
    if !current.is_empty() {
        out.push(TextBlock::new(current.join("\n")));
    }
    out
}

/// The width of a bullet's marker and the text after it, when `line` is a bullet line.
fn bullet(line: &str) -> Option<(usize, &str)> {
    let trimmed = line.trim_start_matches([' ', '\t']);
    for marker in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(marker) {
            return Some((marker.len(), rest));
        }
    }
    if matches!(trimmed, "-" | "*" | "+") {
        return Some((trimmed.len(), ""));
    }
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    let rest = &trimmed[digits..];
    if (1..=9).contains(&digits)
        && let Some(rest) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") "))
    {
        return Some((digits + 2, rest));
    }
    None
}

/// How far `line` is indented, a tab counting as four spaces.
fn indent_width(line: &str) -> usize {
    line.chars().take_while(|letter| matches!(letter, ' ' | '\t')).map(|letter| if letter == '\t' { 4 } else { 1 }).sum()
}

/// `line` with up to `columns` columns of indentation removed.
fn strip_columns(line: &str, columns: usize) -> &str {
    let mut width = 0;
    for (index, letter) in line.char_indices() {
        if width >= columns || !matches!(letter, ' ' | '\t') {
            return &line[index..];
        }
        width += if letter == '\t' { 4 } else { 1 };
    }
    ""
}

/// Whether a fence is open after `line`, given whether one was open before it.
fn toggles_fence(line: &str, open: bool) -> bool {
    if line.trim_start().starts_with("```") { !open } else { open }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edits::{CreatePage, Edit, EditBlock};

    fn block(content: &str, children: Vec<TextBlock>) -> TextBlock {
        TextBlock {
            content: content.into(),
            children,
            ..TextBlock::default()
        }
    }

    #[test]
    fn bullets_nest_by_indentation_and_keep_further_lines_and_properties() {
        let text = "- first\n  more of first\n  - child\n    status:: done\n  - second child\n- ```rust\n  fn main() {}\n  - not a bullet\n  ```\n";
        let blocks = parse(text);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].content, "first\nmore of first");
        assert_eq!(blocks[0].children[0].content, "child");
        assert_eq!(blocks[0].children[0].properties, [("status".to_owned(), "done".to_owned())]);
        assert_eq!(blocks[0].children[1].content, "second child");
        assert_eq!(parse("- a\n\t- b\n\t\t- c\n\t- d"), [block("a", vec![block("b", vec![block("c", vec![])]), block("d", vec![])])]);
        assert_eq!(blocks[1].content, "```rust\nfn main() {}\n- not a bullet\n```");
        assert_eq!(parse("1. one\n2. two\n   * nested"), [block("one", vec![]), block("two", vec![block("nested", vec![])])]);
    }

    #[test]
    fn joining_a_block_keeps_its_children_where_they_were_seen() {
        use crate::edits::InsertBlock;
        use harmos_runtime::state::Transaction as _;
        let mut graph = Graph::default();
        let (page, a, b, c, d) = (NodeId::generate(), NodeId::generate(), NodeId::generate(), NodeId::generate(), NodeId::generate());
        Edit::from(CreatePage {
            page,
            title: "Joins".into(),
            journal: None,
            block: a,
        })
        .commit_to(&mut graph)
        .unwrap();
        // a, then b with children c and d.
        for (id, parent) in [(b, page), (c, b), (d, b)] {
            let len = graph.node(parent).unwrap().children.len();
            let order = graph.order_at(parent, len, None);
            Edit::from(InsertBlock {
                block: id,
                parent,
                order,
                content: "x".into(),
            })
            .commit_to(&mut graph)
            .unwrap();
        }
        // Joining c Into Its Parent b: c Has No Children, b Takes the Text.
        Edit::from(join(&graph, c, b, "xx".into()).unwrap()).commit_to(&mut graph).unwrap();
        assert_eq!(graph.node(b).unwrap().children, [d]);
        assert_eq!(graph.node(b).unwrap().content, "xx");
        // Joining b Into a, the Block Above: b's Child d Follows Under a.
        Edit::from(join(&graph, b, a, "axx".into()).unwrap()).commit_to(&mut graph).unwrap();
        assert!(graph.node(b).is_none());
        assert_eq!(graph.node(a).unwrap().children, [d]);
        assert_eq!(graph.node(page).unwrap().children, [a]);
        assert!(join(&graph, a, d, String::new()).and_then(|edit| Edit::from(edit).check(&graph)).is_err(), "never into its own child");
    }

    #[test]
    fn text_without_bullets_is_one_block_per_paragraph() {
        assert_eq!(parse("one line"), [block("one line", vec![])]);
        assert_eq!(parse("first\nstill first\n\nsecond\n"), [block("first\nstill first", vec![]), block("second", vec![])]);
        assert!(!is_outline(&parse("just text")));
        assert!(is_outline(&parse("a\n\nb")));
    }

    #[test]
    fn writing_then_reading_keeps_the_outline() {
        let blocks = vec![
            block("first\nsecond line", vec![block("child", vec![block("grandchild", vec![])])]),
            TextBlock {
                content: "folded".into(),
                collapsed: true,
                children: vec![block("inside", vec![])],
                ..TextBlock::default()
            },
        ];
        let text = write(&blocks);
        assert_eq!(text, "- first\n  second line\n  - child\n    - grandchild\n- folded\n  collapsed:: true\n  - inside\n");
        assert_eq!(parse(&text), blocks);
    }

    #[test]
    fn pasting_puts_the_first_block_at_the_caret_and_the_rest_after() {
        let mut graph = Graph::default();
        let (page, target) = (NodeId::generate(), NodeId::generate());
        Edit::from(CreatePage {
            page,
            block: target,
            title: "Page".into(),
            journal: None,
        })
        .commit_to(&mut graph)
        .unwrap();
        Edit::from(EditBlock { block: target, content: "ab".into() }).commit_to(&mut graph).unwrap();
        let blocks = parse("- one\n  - one child\n- two");
        let edit = paste(&graph, target, "a", "b", &blocks, NodeId::generate).unwrap();
        Edit::from(edit).commit_to(&mut graph).unwrap();
        let text = |id: NodeId| graph.node(id).unwrap().content.clone();
        let page_children = graph.node(page).unwrap().children.clone();
        assert_eq!(page_children.iter().map(|id| text(*id)).collect::<Vec<_>>(), ["aoneb", "two"]);
        let child = graph.node(target).unwrap().children[0];
        assert_eq!(text(child), "one child");
        assert_eq!(write(&of_blocks(&graph, &page_children)), "- aoneb\n  - one child\n- two\n");
    }
}
