/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Writes a page as a Typst document: the built-in helpers and the chosen template, the template
// applied to the title and the page's properties, then each block as a paragraph (nested blocks
// indented) with its inline markup, formulas and attached files.
//
// Block text is written as Typst string literals inside `#` expressions, never as markup, so no
// character a person typed can turn into Typst syntax. Formulas and Typst function calls are the
// exceptions, written as Typst. A formula or call that runs Typst code is written only when the
// caller typeset it in the sandbox first and passes it in `Snippets` (see [`snippet_sources`]);
// otherwise it prints as its source. Formulas, calls and attached images may still fail to
// compile, so each records a fallback that the exporter swaps in when compiling reports an error
// inside it.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::ops::Range;

// Third Party Imports
use typst::syntax::{LinkedNode, SyntaxKind, ast};

// Local Imports
use kastalia_domain::file_block::{self, InlineFile};
use kastalia_domain::graph::FAVORITE;
use kastalia_domain::highlight::BOOKKEEPING;
use kastalia_domain::layout::MAX_GROWTH;
use kastalia_domain::markup::{self, BlockType, DIAGRAM, Inline, InlineKind, Layout, LayoutKind, PrefixKind, ReferenceKind, prefix};
use kastalia_domain::metadata::{self, DESCRIPTION};
use kastalia_domain::query::{Field, View};
use kastalia_domain::reading::{self, Answer, Answers, Source};
use kastalia_domain::task::{Task, Workflow};
use kastalia_domain::{Graph, Kind, NodeId, Property, PropertyKind, layout};

/* === Constants === */

/// Library and template imports follow the helpers when the PDF worker receives the project.
const PREAMBLE: &str = "#import \"/kastalia.typ\": *\n";

/// Page properties that are app bookkeeping, not content, so exports leave them out.
const HIDDEN: [&str; 2] = [FAVORITE, kastalia_domain::namespace::PARENT];

/* === Macros === */

/* === Type Aliases === */

/// Drawn diagrams by their D2 source. The exporter cannot draw D2 itself (it may end the process),
/// so the caller draws the page's diagrams, named by [`diagram_sources`], and passes them in.
pub type Diagrams = HashMap<String, Diagram>;

/// Typst snippets, as [`snippet_sources`] names them, that typeset in the sandbox within its
/// limits, so the export may run them.
pub type Snippets = HashSet<String>;

/* === Structs === */

/// A page written as Typst, with what the exporter needs to compile it.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Document {
    pub source: String,

    /// The attached images the document reads, by blob hash, served at `/files/<hash>`.
    pub images: Vec<String>,

    /// Parts that may fail to compile, with what replaces each.
    pub fallbacks: Vec<Fallback>,

    /// References whose final meaning depends on the project supplied at export.
    pub(crate) labels: Vec<Label>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub(crate) struct Label {
    range: Range<usize>,
    name: String,
    block: bool,
    literal: String,
    citation: String,
}

/// A drawn diagram: SVG with its text already outlined, so no fonts are needed, and its width in
/// pixels (a pixel is 0.75 pt, as on screen at 96 dpi).
#[derive(Clone, Debug, PartialEq)]
pub struct Diagram {
    pub svg: String,
    pub width: f32,
}

/// A span of the source that may not compile, and the plain text that replaces it if it does not.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Fallback {
    pub range: Range<usize>,
    pub text: String,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Document {
    /// Resolve against the same snapshot as the template. Keep a literal fallback
    /// for each citation and move the existing formula and image ranges with it.
    pub(crate) fn resolve_labels(&mut self, sources: &kastalia_bibliography::Bibliography, problems: &mut Vec<String>) {
        let mut before = 0;
        let mut output = String::new();
        let mut fallbacks = std::mem::take(&mut self.fallbacks).into_iter().peekable();
        for label in std::mem::take(&mut self.labels) {
            if sources.get(&label.name).is_none() {
                continue;
            }
            while fallbacks.peek().is_some_and(|f| f.range.end <= label.range.start) {
                let mut fallback = fallbacks.next().unwrap();
                let start = output.len() + (fallback.range.start - before);
                fallback.range = start..start + fallback.range.len();
                self.fallbacks.push(fallback);
            }
            output.push_str(&self.source[before..label.range.start]);
            if label.block {
                problems.push(crate::clash(&label.name));
                output.push_str(&label.literal);
            } else {
                let start = output.len();
                output.push_str(&label.citation);
                self.fallbacks.push(Fallback {
                    range: start..output.len(),
                    text: label.literal,
                });
            }
            before = label.range.end;
        }
        for mut fallback in fallbacks {
            let start = output.len() + (fallback.range.start - before);
            fallback.range = start..start + fallback.range.len();
            self.fallbacks.push(fallback);
        }
        if before > 0 {
            output.push_str(&self.source[before..]);
            self.source = output;
        }
    }

    /// A snippet has its own label space in the app. Give definitions that collide
    /// with sources a private name here, so the same key can still be cited outside it.
    pub(crate) fn scope_labels(&mut self, sources: &kastalia_bibliography::Bibliography) {
        let prefix = (0..)
            .map(|i| format!("kastalia-{i}-"))
            .find(|prefix| !self.source.contains(prefix) && !sources.keys().any(|key| key.starts_with(prefix)))
            .unwrap();
        self.edit_snippets(|index, snippet| {
            if !snippet.contains('<') {
                return Vec::new();
            }
            let tree = typst::syntax::parse(snippet);
            let mut stack = vec![LinkedNode::new(&tree)];
            let mut local = HashSet::new();
            let mut targets = Vec::new();
            while let Some(node) = stack.pop() {
                if let Some(label) = node.cast::<ast::Label>() {
                    let key = label.get();
                    if node.parent_kind() == Some(SyntaxKind::Markup) && sources.get(key).is_some() {
                        local.insert(key.to_owned());
                    }
                    targets.push((node.offset() + 1, key.to_owned()));
                } else if let Some(reference) = node.cast::<ast::Ref>() {
                    targets.push((node.offset() + 1, reference.target().to_owned()));
                }
                stack.extend(node.children().rev());
            }
            targets.into_iter().filter(|(_, key)| local.contains(key)).map(|(at, _)| (at..at, format!("{prefix}{index}-"))).collect()
        });
    }

    /// Keep working citations in the same content block as a rejected source.
    /// Top-level calls already have their own literal fallback.
    pub(crate) fn literal_citations(&mut self, failed: &HashSet<&str>) {
        self.edit_snippets(|_, snippet| {
            let tree = typst::syntax::parse(snippet);
            let mut stack = vec![LinkedNode::new(&tree)];
            let mut edits = Vec::new();
            while let Some(node) = stack.pop() {
                let range = node.range();
                let range = if node.cast::<ast::Ref>().is_some_and(|r| failed.contains(r.target())) {
                    range
                } else if node.kind() == SyntaxKind::FuncCall
                    && range.start > 1
                    && node.parent_kind() == Some(SyntaxKind::Markup)
                    && snippet.as_bytes()[range.start - 1] == b'#'
                    && snippet[range.clone()].starts_with("cite(")
                    && kastalia_bibliography::cited_keys(&snippet[range.start - 1..range.end])
                        .first()
                        .is_some_and(|key| failed.contains(key.as_str()))
                {
                    range.start - 1..range.end
                } else {
                    stack.extend(node.children().rev());
                    continue;
                };
                let raw = format!("#raw({})", string(&snippet[range.clone()]));
                edits.push((range, raw));
            }
            edits
        });
    }

    /// Apply edits in source order and keep each original fallback around its rewritten snippet.
    fn edit_snippets(&mut self, edits: impl Fn(usize, &str) -> Vec<(Range<usize>, String)>) {
        let mut output = String::new();
        let mut before = 0;
        for (index, fallback) in self.fallbacks.iter_mut().enumerate() {
            let start = output.len() + (fallback.range.start - before);
            for (range, replacement) in edits(index, &self.source[fallback.range.clone()]) {
                output.push_str(&self.source[before..fallback.range.start + range.start]);
                output.push_str(&replacement);
                before = fallback.range.start + range.end;
            }
            fallback.range = start..output.len() + (fallback.range.end - before);
        }
        if before > 0 {
            output.push_str(&self.source[before..]);
            self.source = output;
        }
    }

    /// Keep the entry at its project path so Typst resolves sibling imports there.
    pub(crate) fn import_project(&mut self, files: &kastalia_typst::Files, entry: Option<&str>) {
        let mut imports = String::from("#set bibliography(style: \"chicago-author-date\")\n");
        imports.push_str(&kastalia_typst::imports(files));
        if let Some(path) = entry {
            let _ = writeln!(imports, "#import {}: *", string(&format!("/{path}")));
        }
        self.source.insert_str(PREAMBLE.len(), &imports);
        for fallback in &mut self.fallbacks {
            fallback.range.start += imports.len();
            fallback.range.end += imports.len();
        }
    }

    /// The document with the fallbacks at `failed` (indices into `fallbacks`) swapped in.
    pub fn with_fallbacks(&self, failed: &[usize]) -> Self {
        let mut chosen: Vec<&Fallback> = failed.iter().filter_map(|&index| self.fallbacks.get(index)).collect();
        chosen.sort_by_key(|fallback| std::cmp::Reverse(fallback.range.start));
        let mut source = self.source.clone();
        for fallback in &chosen {
            source.replace_range(fallback.range.clone(), &fallback.text);
        }
        // The Remaining Fallbacks Move With the Text Swapped in Before Them.
        let mut fallbacks = Vec::new();
        for (index, fallback) in self.fallbacks.iter().enumerate() {
            if failed.contains(&index) {
                continue;
            }
            let shift: isize = chosen
                .iter()
                .filter(|swapped| swapped.range.end <= fallback.range.start)
                .map(|swapped| swapped.text.len() as isize - swapped.range.len() as isize)
                .sum();
            let start = (fallback.range.start as isize + shift) as usize;
            fallbacks.push(Fallback {
                range: start..start + fallback.range.len(),
                text: fallback.text.clone(),
            });
        }
        Self {
            source,
            images: self.images.clone(),
            labels: Vec::new(),
            fallbacks,
        }
    }
}

/* === Public Functions === */

/// The Typst document for `page`, or `None` when the graph has no such page. Diagrams are written
/// as their source, as code.
pub fn write(graph: &Graph, page: NodeId) -> Option<Document> {
    write_with(graph, page, &Diagrams::new())
}

/// The Typst document for `page` with the drawn `diagrams` in place of their source, or `None`
/// when the graph has no such page. A diagram missing from `diagrams` is written as code.
pub fn write_with(graph: &Graph, page: NodeId, diagrams: &Diagrams) -> Option<Document> {
    write_pages(graph, &[(page, 0)], &Answers::new(), diagrams, &Snippets::new())
}

/// One Typst document for several pages, each given with its depth in the exported tree (0 for a
/// page whose parent is not exported). The first page titles the document through the template;
/// each later one starts with the `section` helper, its title set by its depth, then its blocks.
/// `None` when the graph has none of the pages. A query prints what it found in `answers`, or its
/// source when it is missing there. Typst code runs only in the `snippets` given.
pub fn write_pages(
    graph: &Graph, pages: &[(NodeId, usize)], answers: &Answers, diagrams: &Diagrams, snippets: &Snippets,
) -> Option<Document> {
    let pages: Vec<_> = pages
        .iter()
        .filter_map(|&(page, depth)| Some((graph.node(page).filter(|_| !graph.is_project(page))?, depth, graph.display_title(page))))
        .collect();
    let (first, _, first_title) = pages.first()?;
    let mut out = Document {
        source: PREAMBLE.to_owned(),
        ..Document::default()
    };
    let _ = writeln!(out.source, "#set document(title: {})", string(first_title));
    let _ = writeln!(
        out.source,
        "#show: template.with(title: {}, properties: {})
",
        string(first_title),
        properties(graph, first)
    );
    let labels = kastalia_domain::label::labels(graph);
    let workflow = graph.workflow();
    for (index, (node, depth, title)) in pages.iter().enumerate() {
        if index > 0 {
            let _ = writeln!(
                out.source,
                "#section(title: {}, properties: {}, depth: {depth})
",
                string(title),
                properties(graph, node)
            );
        }
        tags(node, &mut out.source);
        let mut writer = Writer {
            graph,
            labels: &labels,
            workflow: &workflow,
            answers,
            diagrams,
            snippets,
            embedding: Vec::new(),
            out: &mut out,
        };
        writer.children(&node.children, 0);
    }
    Some(out)
}

/// A page's properties as a Typst array of (name, value) string pairs, as the app shows them:
/// checkboxes as Yes or No, a page by its title and the members of a multi-valued property together
/// under its name. Tags are written apart, by [`tags`].
fn properties(graph: &Graph, node: &kastalia_domain::Node) -> String {
    let value = |property: &Property| match property.kind {
        PropertyKind::Checkbox if property.value == "true" => "Yes".to_owned(),
        PropertyKind::Checkbox => "No".to_owned(),
        PropertyKind::Node => NodeId::parse(property.value.trim())
            .filter(|id| graph.node(*id).is_some())
            .map_or_else(|| property.value.clone(), |id| graph.display_title(id)),
        _ => property.value.clone(),
    };
    let mut out = String::from("(");
    for (name, properties) in shown_properties(node) {
        let values: Vec<String> = properties.into_iter().map(value).collect();
        let _ = write!(out, "({}, {}), ", string(name), string(&values.join(", ")));
    }
    out.push(')');
    out
}

/// The properties of a page that exports show, by name, the members of a multi-valued one together:
/// all but its tags, the app's own bookkeeping and settings.
pub(crate) fn shown_properties(node: &kastalia_domain::Node) -> Vec<(&str, Vec<&Property>)> {
    let mut rows: Vec<(&str, Vec<&Property>)> = Vec::new();
    for (key, property) in node.visible_properties() {
        let shown = key == DESCRIPTION || !metadata::is_reserved(key);
        if !shown || layout::is_setting(key) || HIDDEN.contains(&key.as_str()) || BOOKKEEPING.contains(&key.as_str()) {
            continue;
        }
        let name = key.split_once('/').map_or(key.as_str(), |(name, _)| name);
        match rows.last_mut().filter(|(last, _)| *last == name) {
            Some((_, values)) => values.push(property),
            None => rows.push((name, vec![property])),
        }
    }
    rows
}

/// A page's tags as a line of `tag` calls above its text, kept on the text's sheet.
fn tags(node: &kastalia_domain::Node, out: &mut String) {
    let tags = metadata::tags(node);
    if tags.is_empty() {
        return;
    }
    let calls: Vec<String> = tags.iter().map(|tag| format!("#tag({})", string(&format!("#{tag}")))).collect();
    let _ = writeln!(out, "#block(below: 1.4em, sticky: true)[{}]\n", calls.join(" #h(0.4em) "));
}

/// Opens the `task-line` helper around a block's text, which the caller writes and closes with a
/// bracket. Every argument is given, so a template's own `task-line` always gets the same ones.
fn task_line(task: &Task) -> String {
    let optional = |text: Option<&str>| text.map_or_else(|| "none".to_owned(), string);
    format!(
        "#task-line(status: {}, label: {}, priority: {}, scheduled: {}, deadline: {}, repeat: {}, completed: {})[",
        string(task.status.as_str()),
        // The Mark Alone Says a Built-In Status.
        optional(Some(task.label.as_str()).filter(|label| *label != task.status.label())),
        optional(task.priority.map(|priority| priority.label())),
        optional(task.scheduled.as_deref()),
        optional(task.deadline.as_deref()),
        optional(task.repeat.map(|repeat| repeat.label()).as_deref()),
        optional(task.completed.as_deref()),
    )
}

/// The D2 sources of the diagrams among `blocks`, in order without repeats: what to draw before
/// [`write_pages`]. `blocks` are all the pages show (see [`reading::reached`]).
pub fn diagram_sources(graph: &Graph, blocks: &[NodeId]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for node in blocks.iter().filter_map(|block| graph.node(*block)) {
        if let BlockType::Diagram(source) = BlockType::of(&node.content)
            && !source.trim().is_empty()
            && !out.iter().any(|held| held == source)
        {
            out.push(source.to_owned());
        }
    }
    out
}

/// The Typst snippets in `blocks` that run code, in order without repeats: each Typst function call
/// this does not write as styled text, as written, and each formula that uses code, between its
/// dollar signs. Typeset them in the sandbox before [`write_pages`] and pass the ones that worked.
pub fn snippet_sources(graph: &Graph, blocks: &[NodeId]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for node in blocks.iter().filter_map(|block| graph.node(*block)) {
        if BlockType::of(&node.content) != BlockType::Text {
            continue;
        }
        for source in markup::parse(&node.content).iter().filter_map(snippet_source) {
            if !out.contains(&source) {
                out.push(source);
            }
        }
    }
    out
}

/// The snippet `inline` runs in the sandbox, if it runs Typst code.
pub fn snippet_source(inline: &Inline) -> Option<String> {
    match inline.kind {
        InlineKind::Typst => Some(inline.text.clone()),
        _ if inline.style.math && has_code(&inline.text) => Some(format!("${}$", inline.text)),
        _ => None,
    }
}

/* === Private Functions === */

/// What writing the blocks of a document reads.
struct Writer<'a> {
    graph: &'a Graph,

    /// Every label of the graph with the block it names.
    labels: &'a HashMap<String, NodeId>,

    /// The graph's task statuses.
    workflow: &'a Workflow,
    answers: &'a Answers,
    diagrams: &'a Diagrams,
    snippets: &'a Snippets,

    /// The embeds and queries being written, so one that shows itself stops.
    embedding: Vec<NodeId>,
    out: &'a mut Document,
}

impl Writer<'_> {
    /// Sibling blocks in order, numbering each run of numbered items from one.
    fn children(&mut self, children: &[NodeId], depth: usize) {
        let mut number = 0;
        for &child in children {
            let numbered =
                self.graph.node(child).and_then(|node| prefix(&node.content)).is_some_and(|prefix| prefix.kind == PrefixKind::Numbered);
            number = if numbered { number + 1 } else { 0 };
            block(self, child, depth, number, true);
        }
    }

    /// What a query found, as the app shows it: a table, or the blocks themselves under their headings.
    fn answer(&mut self, answer: &Answer, depth: usize) {
        let (graph, labels) = (self.graph, self.labels);
        let (statement, results) = (&answer.statement, &answer.results);
        if depth > 0 {
            let _ = writeln!(self.out.source, "#nested({depth})[");
        }
        if results.rows.is_empty() {
            self.out.source.push_str("#text(fill: muted)[Nothing Matches]\n\n");
        } else if statement.view == View::Table {
            let labelled = |name: &str| labels.get(name).copied();
            let list = |parts: Vec<String>| format!("({},)", parts.join(", "));
            let (widths, headings) = results
                .columns
                .iter()
                .map(|column| {
                    let width = if column.field.value == Field::Title { "2fr" } else { "1fr" };
                    (width.to_owned(), string(&column.label.clone().unwrap_or_else(|| column.field.value.label())))
                })
                .unzip();
            let _ = write!(self.out.source, "#query-table({}, {}", list(widths), list(headings));
            for group in reading::groups(graph, statement, &results.rows) {
                if statement.group.is_some() {
                    let _ = write!(self.out.source, ", {}", string(&group.title));
                }
                for row in group.rows {
                    let cells = results.columns.iter().enumerate();
                    let cells = cells.map(|(index, column)| string(row.cell(graph, index, column, &labelled).as_deref().unwrap_or("—")));
                    let _ = write!(self.out.source, ", {}", list(cells.collect()));
                }
            }
            self.out.source.push_str(")\n\n");
        } else {
            for group in reading::groups(graph, statement, &results.rows) {
                let _ = writeln!(self.out.source, "#query-heading({})\n", string(&group.title));
                for row in group.rows {
                    match row.kind {
                        // Its Page Is the Heading Already.
                        Kind::Page if statement.group.is_none() => {}
                        Kind::Page => {
                            let _ = writeln!(self.out.source, "#reference({})\n", string(&graph.display_title(row.id)));
                        }
                        Kind::Block => block(self, row.id, 0, 0, statement.view == View::List),
                    }
                }
            }
        }
        if results.more && statement.limit.is_none() {
            self.out.source.push_str("#text(fill: muted)[More Results Are Not Shown]\n\n");
        }
        if depth > 0 {
            self.out.source.push_str("]\n\n");
        }
    }
}

/// One block as a paragraph, indented by `depth` when nested, then its files and children under it.
/// Blocks are a way of writing, not part of the text, so paper shows no bullets or guides.
/// A block reference shows the referenced block's text, and an embed the embedded block or page in
/// its place, and a query what it found. The children follow when it is `whole`.
fn block(writer: &mut Writer, id: NodeId, depth: usize, number: usize, whole: bool) {
    let (graph, diagrams, snippets) = (writer.graph, writer.diagrams, writer.snippets);
    let Some(node) = graph.node(id) else { return };
    if let Some(embed) = markup::embed(&node.content) {
        if reading::opens(graph, id, &writer.embedding) {
            let source = Source::of(graph, &embed, &|name| writer.labels.get(name).copied());
            writer.embedding.push(id);
            let targets = source.map(|source| source.blocks(graph)).unwrap_or_default();
            writer.children(&targets, depth);
            writer.embedding.pop();
        }
        writer.children(&node.children, depth + 1);
        return;
    }
    if let BlockType::Query(_) = BlockType::of(&node.content)
        && let Some(answer) = writer.answers.get(&id)
        && reading::opens(graph, id, &writer.embedding)
    {
        writer.embedding.push(id);
        writer.answer(answer, depth);
        writer.embedding.pop();
        writer.children(&node.children, depth + 1);
        return;
    }
    if let Some(layout) = markup::layout(&node.content) {
        self::layout(writer, &layout, &node.children, depth);
        return;
    }
    let out = &mut *writer.out;
    // Files Print Below the Text; One Among Its Words Is Named There Too.
    let held = file_block::text(node);
    let files: Vec<InlineFile> = file_block::spans(&held)
        .into_iter()
        .map(|(_, file)| file)
        .chain(file_block::loose(node).into_iter().map(InlineFile::new))
        .collect();
    let content = file_block::words(&held);
    let empty = content.trim().is_empty();
    // An Empty Block Is a Spacer in the App; on Paper the Paragraph Spacing Already Separates Blocks.
    if !empty || !files.is_empty() {
        let kind = BlockType::of(&content);
        let fenced = kind.is_fence();
        let heading = prefix(&content).filter(|_| !fenced).and_then(|prefix| match prefix.kind {
            PrefixKind::Heading(level) => Some(level),
            PrefixKind::Numbered => None,
        });
        // A Heading Stays on the Sheet of the Text Under It, Also From Inside a Nested Block.
        let sticky = heading.is_some() && depth > 0;
        if sticky {
            out.source.push_str("#[#set block(sticky: true)\n");
        }
        if depth > 0 {
            let _ = writeln!(out.source, "#nested({depth})[");
        }
        let task = Task::of_in(node, writer.workflow);
        // Code, a Figure or a File Has No Text for the Mark to Sit Before, So Its Task Line Goes Above It.
        if let Some(task) = task.as_ref().filter(|_| empty || fenced) {
            let _ = writeln!(out.source, "{}]\n", task_line(task));
        }
        if !empty {
            match kind {
                BlockType::Drawing(body) => drawing(body, out),
                BlockType::Diagram(source) => match diagrams.get(source) {
                    Some(diagram) => self::diagram(diagram, source, out),
                    None => out.source.push_str(&code(DIAGRAM, source)),
                },
                BlockType::Query(body) => out.source.push_str(&code(kastalia_domain::query::LANGUAGE, body)),
                BlockType::Code(fence) => out.source.push_str(&code(fence.language, fence.body)),
                BlockType::Embed(_) | BlockType::Layout(_) | BlockType::Text => {
                    // A Callout Prints as the Helper Call It Is Written As, Around Its Body Written as Text.
                    let callout = markup::callout(&content);
                    if let Some(callout) = &callout {
                        let args = callout.args.map(|args| format!("({args})")).unwrap_or_default();
                        let _ = write!(out.source, "#{}{args}[", callout.kind.function());
                    }
                    if let Some(level) = heading {
                        let _ = write!(out.source, "#heading(level: {level}, outlined: false)[");
                    }
                    if let Some(task) = &task {
                        out.source.push_str(&task_line(task));
                    }
                    if number > 0 {
                        let _ = write!(out.source, "#{}", string(&format!("{number}. ")));
                    }
                    for mut inline in markup::parse(&content) {
                        let labelled = |name: &str| writer.labels.get(name).copied();
                        match &inline.kind {
                            InlineKind::BlockRef(target) => {
                                inline.text = graph.ref_text_by(*target, &labelled).unwrap_or_else(|| "Missing Block".to_owned());
                            }
                            InlineKind::Label { name, custom } if content[inline.source.clone()].starts_with('@') => {
                                let target = labelled(name);
                                let written = &content[inline.source.clone()];
                                let literal = styled(inline.style, string(written));
                                let supplement = if *custom { format!(", supplement: {}", string(&inline.text)) } else { String::new() };
                                let citation = styled(inline.style, format!("cite(label({}){supplement})", string(name)));
                                let start = out.source.len();
                                if let Some(target) = target {
                                    if !custom {
                                        inline.text = graph.ref_text_by(target, &labelled).unwrap_or_else(|| "Missing Block".to_owned());
                                    }
                                    self::inline(&inline, snippets, out);
                                } else {
                                    out.source.push_str(&literal);
                                }
                                out.labels.push(Label {
                                    range: start..out.source.len(),
                                    name: name.clone(),
                                    block: target.is_some(),
                                    literal,
                                    citation,
                                });
                                continue;
                            }
                            InlineKind::Label { name, custom: false } => {
                                inline.text = labelled(name)
                                    .and_then(|target| graph.ref_text_by(target, &labelled))
                                    .unwrap_or_else(|| "Missing Block".to_owned());
                            }
                            _ => {}
                        }
                        self::inline(&inline, snippets, out);
                    }
                    if task.is_some() {
                        out.source.push(']');
                    }
                    if heading.is_some() {
                        out.source.push(']');
                    }
                    if callout.is_some() {
                        out.source.push(']');
                    }
                }
            }
            out.source.push_str("\n\n");
        }
        for InlineFile { file, drawing, .. } in &files {
            let attachment = format!("#attachment({}, {:?})\n\n", string(&file.name), size_text(file.size));
            if is_image(file.media_type()) {
                let start = out.source.len();
                // Written Out at the Call, Not in a Helper, So a Failure Points Here and Its Fallback Applies.
                let path = format!("\"/files/{}\"", file.hash);
                let overlay = drawing.as_deref().and_then(kastalia_ink::Drawing::overlay);
                // Notes Beside the Image Share the Room It Has, So It Is Made Smaller by as Much as They Take.
                let (left, top, right, bottom) = overlay.as_ref().map_or((0., 0., 0., 0.), kastalia_ink::Drawing::frame);
                let share = |image: f32, frame: f32| if image == frame { String::new() } else { format!(" * {}", image / frame) };
                let (across, down) = overlay
                    .as_ref()
                    .map(|drawing| (share(drawing.width, right - left), share(drawing.height, bottom - top)))
                    .unwrap_or_default();
                // It Fills the Column as on Screen. Typst Crops an Image Taller Than the Page, So It Is Made
                // Narrower Until It Fits.
                let image = format!(
                    "{{ let natural = measure(image({path})); image({path}, width: calc.min(natural.width * {MAX_GROWTH}, size.width{across}, \
                     size.height{down} * (natural.width / natural.height))) }}"
                );
                if !out.images.contains(&file.hash) {
                    out.images.push(file.hash.clone());
                }
                let _ = write!(out.source, "#layout(size => block(above: 0.6em, below: 0.6em, align(center, ");
                if let Some(drawing) = overlay {
                    // Measure the Sized Image, Keeping Its DPI and the Column's Limits.
                    let _ = write!(
                        out.source,
                        "{{ let photo = {image}; let area = measure(photo, width: size.width, height: size.height); \
                         let sx = area.width / {}; let sy = area.height / {}; \
                         block(width: {} * sx, height: {} * sy, inset: 0pt, breakable: false, clip: true, \
                         {{ place(top + left, dx: {} * sx, dy: {} * sy, photo); ",
                        drawing.width,
                        drawing.height,
                        right - left,
                        bottom - top,
                        0. - left,
                        0. - top
                    );
                    layers(&drawing.framed(), true, out);
                    out.source.push_str("}) }");
                } else {
                    out.source.push_str(&image);
                }
                out.source.push_str(")))\n\n");
                out.fallbacks.push(Fallback {
                    range: start..out.source.len(),
                    text: attachment,
                });
            } else {
                out.source.push_str(&attachment);
            }
        }
        if depth > 0 {
            out.source.push_str(if sticky { "]]\n\n" } else { "]\n\n" });
        }
    }
    if whole {
        writer.children(&node.children, depth + 1);
    }
}

/// A layout block as the Typst call it is written as, with its children as the body: one column
/// each for `#columns`, split by column breaks, and one cell each for `#grid`.
fn layout(writer: &mut Writer, layout: &Layout, children: &[NodeId], depth: usize) {
    if depth > 0 {
        let _ = writeln!(writer.out.source, "#nested({depth})[");
    }
    match layout.kind {
        LayoutKind::Columns => {
            let _ = writeln!(writer.out.source, "#columns({})[", layout.args);
            for (index, &child) in children.iter().enumerate() {
                if index > 0 {
                    writer.out.source.push_str("#colbreak()\n\n");
                }
                writer.children(&[child], 0);
            }
            writer.out.source.push_str("]\n\n");
        }
        LayoutKind::Grid => {
            let _ = write!(writer.out.source, "#grid({}", layout.args);
            for &child in children {
                writer.out.source.push_str(", [\n");
                writer.children(&[child], 0);
                writer.out.source.push(']');
            }
            writer.out.source.push_str(")\n\n");
        }
    }
    if depth > 0 {
        writer.out.source.push_str("]\n\n");
    }
}

/// A drawing block in its stacking order: its pictures, and each run of ink between them as
/// vector SVG in the light theme's colours, as wide as the column unless that makes it taller than the
/// page (a canvas pixel is 0.75 pt, as on screen at 96 dpi).
fn drawing(body: &str, out: &mut Document) {
    let drawing = kastalia_ink::Drawing::parse(body);
    let start = out.source.len();
    let pt = |pixels: f32| format!("{:.1}pt", pixels * 0.75);
    let _ = write!(
        out.source,
        "#layout(size => {{ let s = calc.min(size.width / {}, size.height / {}); align(center, block(above: 0.6em, below: 0.6em, width: {} * s, height: {} * s, {{",
        pt(drawing.width),
        pt(drawing.height),
        pt(drawing.width),
        pt(drawing.height)
    );
    layers(&drawing, false, out);
    out.source.push_str("})) })");
    out.fallbacks.push(Fallback {
        range: start..out.source.len(),
        text: "#text(fill: muted)[Drawing]".to_owned(),
    });
}

/// Paints the layers in order, scaling each axis to the measured image for an overlay.
fn layers(drawing: &kastalia_ink::Drawing, overlay: bool, out: &mut Document) {
    let length = |pixels: f32, axis: &str| {
        if overlay { format!("{pixels} * {axis}") } else { format!("{:.1}pt * s", pixels * 0.75) }
    };
    let origin = if overlay { "top + left, " } else { "" };
    // A Template Can Give `place` an Offset, Which Must Not Move the Ink off Its Image.
    let still = if overlay { "top + left, dx: 0pt, dy: 0pt, " } else { "" };
    let stretch = if overlay { ", height: 100%, fit: \"stretch\"" } else { "" };
    for layer in drawing.layers() {
        match layer {
            kastalia_ink::Layer::Picture(picture) => {
                let _ = write!(
                    out.source,
                    "place({origin}dx: {}, dy: {}, image(\"/files/{}\", width: {}, height: {}, fit: \"stretch\")); ",
                    length(picture.x, "sx"),
                    length(picture.y, "sy"),
                    picture.hash,
                    length(picture.width, "sx"),
                    length(picture.height, "sy")
                );
                if !out.images.contains(&picture.hash) {
                    out.images.push(picture.hash.clone());
                }
            }
            kastalia_ink::Layer::Ink(items) => {
                let _ = write!(
                    out.source,
                    "place({still}image(bytes({}), format: \"svg\", width: 100%{stretch})); ",
                    string(&kastalia_ink::svg(drawing, &items))
                );
            }
        }
    }
}

/// A drawn D2 diagram as vector SVG, enlarged to fill the column as on screen, but not past the height of
/// the page, falling back to its source as code.
fn diagram(diagram: &Diagram, source: &str, out: &mut Document) {
    let start = out.source.len();
    let own = diagram.width * 0.75;
    let _ = write!(
        out.source,
        "#layout(size => block(above: 0.6em, below: 0.6em, align(center, {{ let picture = image.with(bytes({}), format: \"svg\"); \
         let natural = measure(picture()); picture(width: calc.min({:.1}pt, size.width, \
         calc.max({own:.1}pt, size.height * (natural.width / natural.height)))) }})))",
        string(&diagram.svg),
        own * MAX_GROWTH
    );
    out.fallbacks.push(Fallback {
        range: start..out.source.len(),
        text: code(DIAGRAM, source),
    });
}

/// A fenced block's body as a code block, highlighted where Typst knows `language`.
fn code(language: &str, body: &str) -> String {
    match language {
        "" => format!("#raw({}, block: true)", string(body)),
        language => format!("#raw({}, block: true, lang: {})", string(body), string(language)),
    }
}

/// One styled run of block text.
fn inline(inline: &Inline, snippets: &Snippets, out: &mut Document) {
    if let Some(snippet) = snippet_source(inline) {
        let raw = format!("#raw({})", string(if inline.style.math { &snippet } else { &inline.text }));
        if !snippets.contains(&snippet) {
            out.source.push_str(&raw);
            return;
        }
        let start = out.source.len();
        out.source.push_str(&snippet);
        out.fallbacks.push(Fallback {
            range: start..out.source.len(),
            text: raw,
        });
        return;
    }
    if inline.style.math {
        let raw = format!("#raw({})", string(&format!("${}$", inline.text)));
        if inline.text.trim().is_empty() {
            out.source.push_str(&raw);
            return;
        }
        let start = out.source.len();
        let _ = write!(out.source, "${}$", inline.text);
        out.fallbacks.push(Fallback {
            range: start..out.source.len(),
            text: raw,
        });
        return;
    }
    if inline.style.raw {
        let _ = write!(out.source, "#raw({})", string(&inline.text));
        return;
    }
    let lines: Vec<&str> = inline.text.split('\n').collect();
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            out.source.push_str("#linebreak()");
        }
        if line.is_empty() {
            continue;
        }
        let expression = match &inline.kind {
            InlineKind::Reference { kind: ReferenceKind::Tag, .. } => format!("tag({})", string(line)),
            InlineKind::Reference { kind: ReferenceKind::Link, .. } => format!("reference({})", string(line)),
            InlineKind::Url(url) | InlineKind::Link(url) => format!("link({}, {})", string(url), string(line)),
            InlineKind::BlockRef(_) | InlineKind::Label { .. } => format!("reference({})", string(line)),
            InlineKind::Plain | InlineKind::Typst | InlineKind::Timestamp { .. } | InlineKind::Variable(_) | InlineKind::File(_) => {
                string(line)
            }
        };
        out.source.push_str(&styled(inline.style, expression));
    }
}

fn styled(style: markup::Style, mut expression: String) -> String {
    if let Some(script) = style.script {
        expression = format!("{}({expression})", script.function());
    }
    if let Some(color) = style.fill {
        expression = format!("text(fill: {}, {expression})", color.typst());
    }
    if style.strike {
        expression = format!("strike({expression})");
    }
    if style.underline {
        expression = format!("underline({expression})");
    }
    if let Some(color) = style.highlight {
        expression = format!("highlight(fill: {}, {expression})", color.typst());
    }
    if style.emph {
        expression = format!("emph({expression})");
    }
    if style.strong {
        expression = format!("strong({expression})");
    }
    format!("#{expression}")
}

/// `text` as a Typst string literal.
pub(crate) fn string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{{{:x}}}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Whether a formula enters Typst code mode with an unescaped `#`.
fn has_code(source: &str) -> bool {
    let mut chars = source.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '#' => return true,
            _ => {}
        }
    }
    false
}

/// Whether Typst can place an image of this media type.
fn is_image(mime: &str) -> bool {
    matches!(mime, "image/png" | "image/jpeg" | "image/gif" | "image/svg+xml" | "image/webp")
}

pub(crate) fn size_text(size: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if size < 1024 {
        return format!("{size} B");
    }
    let mut value = size as f64 / 1024.;
    let mut unit = 0;
    while value >= 1024. && unit + 1 < UNITS.len() {
        value /= 1024.;
        unit += 1;
    }
    match value < 10. {
        true => format!("{value:.1} {}", UNITS[unit]),
        false => format!("{value:.0} {}", UNITS[unit]),
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn references_show_their_text_and_embeds_their_blocks() {
        use kastalia_domain::{Node, label};
        let mut graph = Graph::default();
        let add = |graph: &mut Graph, node: Node| {
            let id = NodeId::generate();
            if let Some(parent) = node.parent {
                graph.nodes.get_mut(&parent).unwrap().children.push(id);
            }
            graph.nodes.insert(id, node);
            id
        };
        let page = add(&mut graph, Node::page("Notes", None));
        let target = add(&mut graph, Node::block(page, "The *decision*"));
        add(&mut graph, Node::block(target, "Its reason"));
        graph.nodes.get_mut(&target).unwrap().properties.insert(label::LABEL.into(), label::set(target, "decision").value.unwrap());
        add(&mut graph, Node::block(page, format!("Quote: {} and {}", markup::block_ref("decision"), markup::id_ref(target))));
        let embed = add(&mut graph, Node::block(page, markup::block_embed("decision")));
        let looped = add(&mut graph, Node::block(page, markup::block_embed("looped")));
        graph.nodes.get_mut(&looped).unwrap().properties.insert(label::LABEL.into(), label::set(looped, "looped").value.unwrap());
        add(&mut graph, Node::block(page, markup::timestamp(42_500, Some("decision"))));
        assert!(snippet_sources(&graph, &reading::reached(&graph, &[page], &Answers::new(), &|_| true)).is_empty());
        let source = write(&graph, page).unwrap().source;
        assert!(source.contains("\"0:42.500\""), "{source}");
        assert_eq!(source.matches("#reference(\"The decision\")").count(), 2, "{source}");
        assert_eq!(source.matches("Its reason").count(), 2, "the embed writes the block's children too");
        assert!(!source.contains(&embed.to_string()));
    }

    #[::core::prelude::v1::test]
    fn callouts_print_as_their_helper_around_their_body() {
        use kastalia_domain::Node;
        let mut graph = Graph::default();
        let page = NodeId::generate();
        graph.nodes.insert(page, Node::page("Notes", None));
        for text in ["#warning(title: \"Careful\")[Mind [[Notes]] and *this*]", "#tip[$x$ #box[y]]"] {
            let id = NodeId::generate();
            graph.nodes.get_mut(&page).unwrap().children.push(id);
            graph.nodes.insert(id, Node::block(page, text));
        }
        assert_eq!(
            snippet_sources(&graph, &reading::reached(&graph, &[page], &Answers::new(), &|_| true)),
            ["#box[y]"],
            "only the body's snippets run in the sandbox"
        );
        let source = write(&graph, page).unwrap().source;
        assert!(source.contains("#warning(title: \"Careful\")["), "{source}");
        assert!(source.contains("#reference(\"Notes\")"), "{source}");
        assert!(source.contains("#tip["), "{source}");
        assert!(!source.contains("#warning(title: \"Careful\")[Mind [[Notes]]"), "{source}");
    }

    #[test]
    fn attribution_calls_stay_inside_the_quote() {
        let quote = "#quote(block: true, attribution: [#cite(<k>)])[Words]";
        let text = format!("Before {quote} after");
        let runs = markup::parse(&text);
        assert_eq!(runs.len(), 3);
        assert_eq!(snippet_source(&runs[1]).as_deref(), Some(quote));
        assert_eq!(&text[runs[1].source.clone()], quote);
        assert_eq!(runs[2].text, " after");
        assert!(markup::parse(&format!("‘\x60{quote}\x60’")).iter().all(|run| snippet_source(run).is_none()));
    }

    #[test]
    fn template_choice_is_not_a_printed_property() {
        let mut node = kastalia_domain::Node::page("Draft", None);
        node.properties.insert(
            kastalia_domain::layout::EXPORT_TEMPLATE.into(),
            kastalia_domain::Property {
                kind: PropertyKind::Text,
                value: "Letter".into(),
            },
        );
        assert!(!properties(&Graph::default(), &node).contains("Letter"));
    }

    #[test]
    fn page_properties_and_tags_print_as_the_app_shows_them() {
        let mut graph = Graph::default();
        let (page, friend) = (NodeId::generate(), NodeId::generate());
        graph.nodes.insert(friend, kastalia_domain::Node::page("Mira", None));
        let mut node = kastalia_domain::Node::page("Notes", None);
        for (key, kind, value) in [
            ("authors/a", PropertyKind::Text, "Ada".to_owned()),
            ("authors/b", PropertyKind::Text, "Bo".to_owned()),
            ("contact", PropertyKind::Node, friend.to_string()),
            ("description", PropertyKind::Text, "Short".to_owned()),
            ("open", PropertyKind::Checkbox, "true".to_owned()),
            ("tag", PropertyKind::Checkbox, "true".to_owned()),
            ("tags/field-work", PropertyKind::Text, "Field Work".to_owned()),
            ("tags/project", PropertyKind::Text, String::new()),
        ] {
            node.properties.insert(key.into(), kastalia_domain::Property { kind, value });
        }
        graph.nodes.insert(page, node);
        let source = write(&graph, page).unwrap().source;
        assert!(
            source.contains(r#"properties: (("authors", "Ada, Bo"), ("contact", "Mira"), ("description", "Short"), ("open", "Yes"), ))"#),
            "{source}"
        );
        assert!(source.contains(r##"[#tag("#Field Work") #h(0.4em) #tag("#project")]"##), "{source}");
        assert!(!source.contains("tags/") && !source.contains("\"tag\""), "{source}");
    }

    #[test]
    fn tasks_print_their_state_priority_dates_and_repeat() {
        use kastalia_domain::{Node, task};
        let mut graph = Graph::default();
        let page = NodeId::generate();
        graph.nodes.insert(page, Node::page("Work", None));
        graph.nodes.insert(task::STATUSES_PAGE, {
            let mut statuses = Node::page(task::STATUSES_TITLE, None);
            let text = |value: &str| kastalia_domain::Property {
                kind: PropertyKind::Text,
                value: value.into(),
            };
            statuses.properties.insert(task::STATUSES.into(), text("To-Do, Waiting, Doing: active, Done: done, Canceled: canceled"));
            statuses
        });
        let mut add = |content: &str, properties: &[(&str, &str)]| {
            let id = NodeId::generate();
            let mut node = Node::block(page, content);
            for (key, value) in properties {
                node.properties.insert(
                    (*key).into(),
                    kastalia_domain::Property {
                        kind: PropertyKind::Text,
                        value: (*value).into(),
                    },
                );
            }
            graph.nodes.get_mut(&page).unwrap().children.push(id);
            graph.nodes.insert(id, node);
        };
        add("Plain", &[("priority", "high")]);
        add("Swap *it*", &[("status", "todo"), ("priority", "high"), ("deadline", "2026-12-20")]);
        add("+ Check", &[("status", "waiting"), ("scheduled", "2026-12-18"), ("repeat", ".+1w")]);
        add("== Ship", &[("status", "done"), ("completed", "2026-12-14")]);
        add("```\ncode\n```", &[("status", "doing")]);
        add("", &[("status", "todo")]);
        let source = write(&graph, page).unwrap().source;
        let line = |status: &str, rest: &str| format!("#task-line(status: \"{status}\", {rest})[");
        assert!(source.contains("\n#\"Plain\"\n"), "a priority alone makes no task: {source}");
        for expected in [
            line("todo", r#"label: none, priority: "High", scheduled: none, deadline: "2026-12-20", repeat: none, completed: none"#)
                + r##"#"Swap "#strong("it")]"##,
            line(
                "todo",
                r#"label: "Waiting", priority: none, scheduled: "2026-12-18", deadline: none, repeat: "Every Week", completed: none"#,
            ) + r##"#"1. "#"Check"]"##,
            "#heading(level: 2, outlined: false)[".to_owned()
                + &line("done", r#"label: none, priority: none, scheduled: none, deadline: none, repeat: none, completed: "2026-12-14""#)
                + r##"#"Ship"]]"##,
            line("doing", "label: none, priority: none, scheduled: none, deadline: none, repeat: none, completed: none")
                + "]\n\n#raw(\"code\", block: true)",
        ] {
            assert!(source.contains(&expected), "{expected}\n---\n{source}");
        }
        assert_eq!(source.matches("#task-line(").count(), 4, "an empty task prints nothing: {source}");
    }

    #[::core::prelude::v1::test]
    fn strings_cannot_escape_their_literal() {
        assert_eq!(string(r#"a "b" \ #c"#), r#""a \"b\" \\ #c""#);
        assert_eq!(string("x\u{7}"), "\"x\\u{7}\"");
    }

    #[::core::prelude::v1::test]
    fn fallbacks_swap_in_and_keep_the_rest_in_place() {
        let document = Document {
            source: "aa $x$ bb $y$ cc".into(),
            labels: Vec::new(),
            images: Vec::new(),
            fallbacks: vec![Fallback { range: 3..6, text: "#raw(\"x\")".into() }, Fallback { range: 10..13, text: "Y".into() }],
        };
        let swapped = document.with_fallbacks(&[0]);
        assert_eq!(swapped.source, "aa #raw(\"x\") bb $y$ cc");
        assert_eq!(&swapped.source[swapped.fallbacks[0].range.clone()], "$y$");
    }
}
