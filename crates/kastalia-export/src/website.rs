/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Exports pages as a website: a folder of HTML files that any host serves and a browser also opens
// from disk. Each page is one file, in folders by namespace, with its formulas and diagrams drawn,
// its attached files beside it and the pages that link to it listed below. `index.html` lists every
// page, and `search.js` holds the words the search field looks through.
//
// The site shows the pages it is given and nothing else. A link to any other page is plain text, a
// reference to a block on one reads Private Block, and an embed of one and what a query finds there are
// left out, so no words of a page nobody published are in any file. What was left out is counted in
// `Site::problems`.
//
// A browser never runs what a person typed: all text is escaped, links keep only web, mail and phone
// addresses, D2 diagrams and attached SVGs are images, and only SVG made here is written into a page.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Cursor;
use std::path::PathBuf;

// Third Party Imports
use kastalia_bibliography::{Bibliography, Citation, DEFAULT_STYLE, Run};
use kastalia_domain::file_block::{self, InlineFile};
use kastalia_domain::markup::{self, BlockType, Embed, Inline, InlineKind, LayoutKind, PrefixKind, ReferenceKind, Script};
use kastalia_domain::query::{Column, Field, View};
use kastalia_domain::reading::{self, Answer, Answers, Row, Source};
use kastalia_domain::task::{Priority, Status, Task, Workflow};
use kastalia_domain::{Graph, Kind, Node, NodeId, Property, PropertyKind, alias, label, layout, metadata, query};
use kastalia_ink::{Drawing, Layer};
use kastalia_math::Outline;
use kastalia_math::snippet::Snippet;
use serde::Serialize;

// Local Imports
use crate::document::{Diagrams, shown_properties, size_text, snippet_source};
use crate::error::{Error, Result};
use crate::markdown::{ASSETS, Assets};

/* === Constants === */

/// The text size formulas and snippets are set at. The page scales them with its own text.
pub const TEXT_SIZE: f32 = 16.;

/// Device pixels per logical pixel in snippet images, sharp on dense screens.
pub const SCALE: f32 = 3.;

/// The colours snippets are set in, one image for each, as the page's text is in its light and dark
/// theme.
pub const INKS: [[u8; 4]; 2] = [[0x16, 0x16, 0x16, 0xff], [0xdd, 0xd9, 0xc8, 0xff]];

/// How much larger than the text formulas are set, as in the app.
const FORMULA_SCALE: f32 = 1.2;

/// The folder journal days go in.
const JOURNALS: &str = "journals";

/// The folder drawn diagrams and snippets go in.
const FIGURES: &str = "figures";

const STYLE: &str = include_str!("website/site.css");
const SCRIPT: &str = include_str!("website/site.js");

/// What stands for a block on a page the site does not show.
const PRIVATE: &str = "Private Block";

/// What stands for a block the graph no longer has.
const MISSING: &str = "Missing Block";

/// How deep references inside referenced text are followed.
const REFERENCE_DEPTH: usize = 3;

/// The longest part of a path made from one title, in bytes.
const SEGMENT: usize = 80;

/// Names Windows keeps for devices, which no file can have.
const DEVICES: [&str; 4] = ["con", "prn", "aux", "nul"];

/* === Structs === */

/// A website's files, ready to write under a folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Site {
    /// Each written file's path under the folder, with its bytes.
    pub files: Vec<(PathBuf, Vec<u8>)>,

    /// Each attached file's path under the folder, and the blob it copies.
    pub assets: Vec<(PathBuf, String)>,

    /// What the site does not show as the app does, as sentences.
    pub problems: Vec<String>,
}

/// What the site shows that the graph alone does not say: the answers of its queries, the works it
/// cites and what was drawn for it, by source: D2 diagrams, formulas as typed between their dollar signs
/// (see [`formula_sources`]) and Typst snippets (see [`crate::document::snippet_sources`]). A query or
/// source missing here shows as code.
#[derive(Clone, Debug, Default)]
pub struct Figures {
    pub answers: Answers,
    pub bibliography: Bibliography,
    pub diagrams: Diagrams,
    pub formulas: HashMap<String, Outline>,
    pub snippets: HashMap<String, Picture>,
}

/// A typeset snippet as PNG images for the light and the dark theme, with its size in logical pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    images: [Vec<u8>; 2],
    width: f32,
    height: f32,
    baseline: f32,
}

/// What every page of the site reads, and the files they add to it.
struct Builder<'a> {
    graph: &'a Graph,
    figures: &'a Figures,

    /// The site's name.
    title: &'a str,

    /// The path of each page shown, from the site's root.
    paths: HashMap<NodeId, String>,

    /// The pages shown, by every title and alias they answer to.
    names: HashMap<String, NodeId>,

    /// The pages shown above each page and right under it.
    above: HashMap<NodeId, Vec<NodeId>>,
    below: HashMap<NodeId, Vec<NodeId>>,

    /// The blocks that link to each page, by the page they are on.
    linked: HashMap<NodeId, Vec<(NodeId, Vec<NodeId>)>>,

    /// Every label of the graph with the block it names.
    labels: HashMap<String, NodeId>,

    /// Blocks other blocks point to by id, which need an anchor.
    anchors: HashSet<NodeId>,

    workflow: Workflow,
    assets: Assets,

    /// The path of each figure written so far, by source.
    drawn: HashMap<String, String>,
    files: Vec<(PathBuf, Vec<u8>)>,

    /// References, embeds and properties that would have shown something of a page not shown.
    private: usize,

    /// What queries found on pages not shown.
    hidden: usize,

    /// Names that are both a block's label and a source's key, which mean neither.
    clashes: BTreeSet<String>,
}

/// One page being written.
struct Writer<'b, 'a> {
    site: &'b mut Builder<'a>,

    /// What leads from the page's folder to the site's root.
    up: String,

    /// The embeds and queries being written, so one that shows itself stops.
    embedding: Vec<NodeId>,
    html: String,

    /// The page's words, for search.
    words: String,

    /// The citations of the page, in order, written once all are known.
    cited: Vec<Cited>,
}

/// A citation that belongs at the byte `at` of the page's HTML.
struct Cited {
    at: usize,
    key: String,
    supplement: Option<String>,
}

/// One page as the search field finds it.
#[derive(Serialize)]
struct Entry {
    title: String,
    path: String,
    text: String,
}

/* === Implementations === */

impl Picture {
    /// The images of one snippet set in each of [`INKS`]; `None` when it has no pixels.
    pub fn new(light: &Snippet, dark: &Snippet) -> Option<Self> {
        Some(Self {
            images: [png(light)?, png(dark)?],
            width: light.width,
            height: light.height,
            baseline: light.baseline,
        })
    }
}

impl<'a> Builder<'a> {
    fn new(graph: &'a Graph, pages: &[(NodeId, usize)], title: &'a str, figures: &'a Figures) -> Self {
        let paths = paths(graph, pages);
        let mut names = HashMap::new();
        for &(page, _) in pages {
            names.insert(markup::normalize(&graph.page_title(page)), page);
        }
        for &(page, _) in pages {
            for name in graph.node(page).map(alias::aliases).unwrap_or_default() {
                // An Alias Another Page Has as Its Title Belongs to That Page, Shown or Not.
                if graph.find_titled(&name).is_none() {
                    names.entry(markup::normalize(&name)).or_insert(page);
                }
            }
        }
        let (mut above, mut below) = (HashMap::new(), HashMap::<NodeId, Vec<NodeId>>::new());
        let mut trail: Vec<NodeId> = Vec::new();
        for &(page, depth) in pages {
            trail.truncate(depth);
            if let Some(&parent) = trail.last() {
                below.entry(parent).or_default().push(page);
            }
            above.insert(page, trail.clone());
            trail.push(page);
        }
        let mut site = Self {
            graph,
            figures,
            title,
            paths,
            names,
            above,
            below,
            linked: HashMap::new(),
            labels: label::labels(graph),
            anchors: HashSet::new(),
            workflow: graph.workflow(),
            assets: Assets::default(),
            drawn: HashMap::new(),
            files: Vec::new(),
            private: 0,
            hidden: 0,
            clashes: BTreeSet::new(),
        };
        for &(page, _) in pages {
            site.link(page);
        }
        // A Table's Titles Lead to the Blocks It Found.
        let tables = figures.answers.values().filter(|answer| answer.statement.view == View::Table);
        site.anchors.extend(tables.flat_map(|answer| &answer.results.rows).filter(|row| row.kind == Kind::Block).map(|row| row.id));
        site
    }

    /// Records what the blocks of `page` point to.
    fn link(&mut self, page: NodeId) {
        let Some(node) = self.graph.node(page) else { return };
        for tag in metadata::tags(node) {
            self.link_from(&tag, page, None);
        }
        let mut stack: Vec<NodeId> = node.children.iter().rev().copied().collect();
        while let Some(block) = stack.pop() {
            let Some(node) = self.graph.node(block) else { continue };
            stack.extend(node.children.iter().rev());
            for (member, property) in metadata::property_tags(node) {
                let tag = if property.value.trim().is_empty() { member } else { property.value.trim() };
                self.link_from(tag, page, Some(block));
            }
            for reference in markup::references(&node.content) {
                self.link_from(&reference.title, page, Some(block));
            }
            self.anchors.extend(markup::block_refs(&node.content).into_iter().map(|reference| reference.id));
        }
    }

    fn link_from(&mut self, title: &str, page: NodeId, block: Option<NodeId>) {
        let Some(target) = self.named(title).filter(|target| *target != page) else { return };
        let groups = self.linked.entry(target).or_default();
        // Pages Are Read One After Another, So This Page's Group Is the Last One if It Has One.
        if groups.last().is_none_or(|(source, _)| *source != page) {
            groups.push((page, Vec::new()));
        }
        if let (Some(block), Some((_, blocks))) = (block, groups.last_mut())
            && blocks.last() != Some(&block)
        {
            blocks.push(block);
        }
    }

    /// The page shown that `title` names.
    fn named(&self, title: &str) -> Option<NodeId> {
        self.names.get(&markup::normalize(title)).copied()
    }

    /// The path of the page `block` is on, when the site shows it.
    fn path_of(&self, block: NodeId) -> Option<&String> {
        self.paths.get(&self.graph.page_of(block)?)
    }

    /// The text of the block `id` as a reference shows it, with the blocks it references in turn;
    /// `None` when the graph has no such block. A block the site does not show reads as private.
    fn reference_text(&self, id: NodeId, depth: usize) -> Option<String> {
        let node = self.graph.node(id).filter(|node| node.kind == Kind::Block)?;
        if self.path_of(id).is_none() {
            return Some(PRIVATE.to_owned());
        }
        let mut out = String::new();
        for inline in markup::parse(&file_block::text(node)) {
            let inner = match &inline.kind {
                InlineKind::BlockRef(inner) => Some(*inner),
                InlineKind::Label { name, custom: false } => self.labels.get(name).copied(),
                _ => None,
            };
            match inner {
                Some(inner) if depth > 0 && inner != id => {
                    out.push_str(&self.reference_text(inner, depth - 1).unwrap_or_else(|| MISSING.to_owned()));
                }
                Some(_) => out.push('…'),
                None => out.push_str(&inline.text),
            }
        }
        Some(out.split_whitespace().collect::<Vec<_>>().join(" "))
    }

    /// The path of the figure `source` draws, writing its file the first time.
    fn figure(&mut self, source: &str, extension: &str, bytes: impl FnOnce() -> Vec<u8>) -> String {
        if let Some(path) = self.drawn.get(source) {
            return path.clone();
        }
        let path = format!("{FIGURES}/{}.{extension}", self.drawn.len() + 1);
        self.files.push((PathBuf::from(&path), bytes()));
        self.drawn.insert(source.to_owned(), path.clone());
        path
    }

    /// Writes the file of `page` and returns what search finds it by.
    fn page(&mut self, page: NodeId) -> Result<Entry> {
        let graph = self.graph;
        let node = graph.node(page).ok_or(Error::NoPage)?;
        let path = self.paths.get(&page).cloned().ok_or(Error::NoPage)?;
        let title = graph.short_title(page);
        let description = node.properties.get(metadata::DESCRIPTION).map(|property| property.value.trim().to_owned());
        let description = description.filter(|text| !text.is_empty());
        let mut writer = Writer::new(self, &path);
        writer.head(node, page, &title, description.as_deref());
        let _ = write!(writer.html, "<div class=\"{}\">", if layout::is_document(node) { "document" } else { "outline" });
        writer.children(&node.children);
        for file in file_block::loose(node) {
            writer.html.push_str("<div class=\"text\">");
            writer.file(&InlineFile::new(file));
            writer.html.push_str("</div>");
        }
        writer.html.push_str("</div>");
        writer.citations();
        writer.foot(page);
        let Writer { html, words, up, .. } = writer;
        let shell = shell(&format!("{title} · {}", self.title), self.title, description.as_deref(), &up, &html);
        self.files.push((PathBuf::from(&path), shell.into_bytes()));
        let trail: Vec<String> = self.above[&page].iter().chain([&page]).map(|page| graph.short_title(*page)).collect();
        Ok(Entry {
            title: trail.join(" / "),
            path: encoded(&path),
            text: words.split_whitespace().collect::<Vec<_>>().join(" "),
        })
    }

    /// The first page of the site: every page as the tree, then the journals, newest first.
    fn index(&mut self, pages: &[(NodeId, usize)]) {
        let is_journal = |page: NodeId| self.graph.node(page).is_some_and(|node| node.journal.is_some());
        let link = |page: NodeId, out: &mut String| {
            let _ = write!(out, "<a href=\"{}\">", encoded(&self.paths[&page]));
            escape(&self.graph.short_title(page), out);
            out.push_str("</a>");
        };
        let mut html = String::from("<h1>");
        escape(self.title, &mut html);
        html.push_str("</h1>");
        let named: Vec<(NodeId, usize)> = pages.iter().filter(|(page, _)| !is_journal(*page)).copied().collect();
        if !named.is_empty() {
            html.push_str("<nav class=\"pages\" aria-label=\"Pages\">");
            let mut open = 0;
            for (page, depth) in named {
                if depth >= open {
                    html.push_str("<ul>");
                    open += 1;
                } else {
                    html.push_str("</li>");
                    while open > depth + 1 {
                        html.push_str("</ul></li>");
                        open -= 1;
                    }
                }
                html.push_str("<li>");
                link(page, &mut html);
            }
            html.push_str(&"</li></ul>".repeat(open));
            html.push_str("</nav>");
        }
        let journals: Vec<NodeId> = pages.iter().rev().map(|(page, _)| *page).filter(|page| is_journal(*page)).collect();
        if !journals.is_empty() {
            html.push_str("<nav class=\"pages\" aria-label=\"Journals\"><h2>Journals</h2><ul>");
            for page in journals {
                html.push_str("<li>");
                link(page, &mut html);
                html.push_str("</li>");
            }
            html.push_str("</ul></nav>");
        }
        let shell = shell(self.title, self.title, None, "", &html);
        self.files.insert(0, (PathBuf::from("index.html"), shell.into_bytes()));
    }
}

impl<'b, 'a> Writer<'b, 'a> {
    fn new(site: &'b mut Builder<'a>, path: &str) -> Self {
        Self {
            site,
            up: "../".repeat(path.matches('/').count()),
            embedding: Vec::new(),
            html: String::new(),
            words: String::new(),
            cited: Vec::new(),
        }
    }

    /// The address of `path`, given from the site's root, as this page links to it.
    fn href(&self, path: &str) -> String {
        format!("{}{}", self.up, encoded(path))
    }

    /// Text a reader sees, which search finds too.
    fn say(&mut self, text: &str) {
        escape(text, &mut self.html);
        self.words.push_str(text);
        self.words.push(' ');
    }

    fn page_link(&mut self, page: NodeId, text: &str) {
        let href = self.href(&self.site.paths[&page]);
        let _ = write!(self.html, "<a href=\"{href}\">");
        escape(text, &mut self.html);
        self.html.push_str("</a>");
    }

    /// What stands above the page's blocks: the pages above it, its title, description, tags and
    /// properties.
    fn head(&mut self, node: &Node, page: NodeId, title: &str, description: Option<&str>) {
        let graph = self.site.graph;
        let above = self.site.above[&page].clone();
        if !above.is_empty() {
            self.html.push_str("<nav class=\"crumbs\" aria-label=\"Pages Above\">");
            for parent in above {
                self.page_link(parent, &graph.short_title(parent));
                self.html.push_str("<span>/</span>");
            }
            self.html.push_str("</nav>");
        }
        self.html.push_str("<h1>");
        escape(title, &mut self.html);
        self.html.push_str("</h1>");
        if let Some(description) = description {
            self.html.push_str("<p class=\"description\">");
            self.say(description);
            self.html.push_str("</p>");
        }
        let tags = metadata::tags(node);
        if !tags.is_empty() {
            self.html.push_str("<p class=\"tags\">");
            for tag in tags {
                self.tag(&tag);
                self.html.push(' ');
            }
            self.html.push_str("</p>");
        }
        let mut rows = String::new();
        for (name, properties) in shown_properties(node) {
            if name == metadata::DESCRIPTION {
                continue;
            }
            let values: Vec<String> = properties.into_iter().filter_map(|property| self.value(property)).collect();
            if !values.is_empty() {
                rows.push_str("<dt>");
                escape(name, &mut rows);
                let _ = write!(rows, "</dt><dd>{}</dd>", values.join(", "));
            }
        }
        if !rows.is_empty() {
            let _ = write!(self.html, "<dl>{rows}</dl>");
        }
    }

    /// What stands below the page's blocks: the pages filed under it and the ones linking to it.
    fn foot(&mut self, page: NodeId) {
        let graph = self.site.graph;
        if let Some(children) = self.site.below.get(&page).cloned() {
            self.html.push_str("<section class=\"below\"><h2>Child Pages</h2><ul>");
            for child in children {
                self.html.push_str("<li>");
                self.page_link(child, &graph.short_title(child));
                self.html.push_str("</li>");
            }
            self.html.push_str("</ul></section>");
        }
        let Some(groups) = self.site.linked.get(&page).cloned() else { return };
        self.html.push_str("<section class=\"linked\"><h2>Linked References</h2><ul>");
        for (source, blocks) in groups {
            self.html.push_str("<li>");
            self.page_link(source, &graph.short_title(source));
            let texts = blocks.into_iter().filter_map(|block| self.site.reference_text(block, REFERENCE_DEPTH));
            let texts: Vec<String> = texts.filter(|text| !text.is_empty()).collect();
            if !texts.is_empty() {
                self.html.push_str("<ul>");
                for text in texts {
                    self.html.push_str("<li>");
                    escape(&text, &mut self.html);
                    self.html.push_str("</li>");
                }
                self.html.push_str("</ul>");
            }
            self.html.push_str("</li>");
        }
        self.html.push_str("</ul></section>");
    }

    fn tag(&mut self, tag: &str) {
        let page = self.site.named(tag).map(|page| self.href(&self.site.paths[&page]));
        match &page {
            Some(href) => {
                let _ = write!(self.html, "<a class=\"tag\" href=\"{href}\">");
            }
            None => self.html.push_str("<span class=\"tag\">"),
        }
        self.say(&format!("#{tag}"));
        self.html.push_str(if page.is_some() { "</a>" } else { "</span>" });
    }

    /// A page property's value, or `None` when it names something the site does not show.
    fn value(&mut self, property: &Property) -> Option<String> {
        let mut out = String::new();
        let value = property.value.trim();
        match property.kind {
            PropertyKind::Checkbox => out.push_str(if value == "true" { "Yes" } else { "No" }),
            PropertyKind::Node => {
                let id = NodeId::parse(value).filter(|id| self.site.graph.node(*id).is_some())?;
                let Some(path) = self.site.path_of(id).cloned() else {
                    self.site.private += 1;
                    return None;
                };
                let text = match self.site.paths.contains_key(&id) {
                    true => self.site.graph.short_title(id),
                    false => self.site.reference_text(id, REFERENCE_DEPTH)?,
                };
                let _ = write!(out, "<a href=\"{}\">", self.href(&path));
                escape(&text, &mut out);
                out.push_str("</a>");
            }
            _ => match web_address(value) {
                Some(url) => {
                    out.push_str("<a href=\"");
                    escape(url, &mut out);
                    out.push_str("\">");
                    escape(value, &mut out);
                    out.push_str("</a>");
                }
                None => escape(value, &mut out),
            },
        }
        Some(out)
    }

    /// Sibling blocks as a list, numbering each run of numbered items from one.
    fn children(&mut self, children: &[NodeId]) {
        self.list(children, true);
    }

    /// Blocks as a list, each with its own children when it is `whole`.
    fn list(&mut self, children: &[NodeId], whole: bool) {
        if children.is_empty() {
            return;
        }
        self.html.push_str("<ul>");
        let mut number = 0;
        for &child in children {
            let Some(node) = self.site.graph.node(child) else { continue };
            let numbered = markup::prefix(&node.content).is_some_and(|prefix| prefix.kind == PrefixKind::Numbered);
            number = if numbered { number + 1 } else { 0 };
            self.block(child, node, number, whole);
        }
        self.html.push_str("</ul>");
    }

    fn block(&mut self, id: NodeId, node: &Node, number: usize, whole: bool) {
        let (graph, figures) = (self.site.graph, self.site.figures);
        if let Some(embed) = markup::embed(&node.content) {
            return self.embed(id, node, &embed);
        }
        if let Some(layout) = markup::layout(&node.content) {
            let kind = match layout.kind {
                LayoutKind::Columns => "columns",
                LayoutKind::Grid => "grid",
            };
            let _ = write!(self.html, "<li class=\"layout\"><div class=\"{kind}\" style=\"--tracks:{}\">", layout.tracks.max(1));
            for &child in &node.children {
                self.html.push_str("<div>");
                self.children(&[child]);
                self.html.push_str("</div>");
            }
            self.html.push_str("</div></li>");
            return;
        }
        let content = file_block::text(node);
        let loose = file_block::loose(node);
        // An Empty Block Is a Spacer in the App.
        if content.trim().is_empty() && loose.is_empty() && node.children.is_empty() {
            return;
        }
        if let BlockType::Query(_) = BlockType::of(&content)
            && let Some(answer) = figures.answers.get(&id)
            && reading::opens(graph, id, &self.embedding)
        {
            return self.answer(id, node, answer);
        }
        self.html.push_str("<li");
        self.identify(id, node);
        self.html.push('>');
        self.content(node, &content, number);
        for file in loose {
            self.html.push_str("<div class=\"text\">");
            self.file(&InlineFile::new(file));
            self.html.push_str("</div>");
        }
        if whole {
            self.children(&node.children);
        }
        self.html.push_str("</li>");
    }

    /// Writes the name references find the block by into its tag.
    fn identify(&mut self, id: NodeId, node: &Node) {
        // An Embedded Copy Has No Anchor, So Each Is on a Page Once.
        if self.embedding.is_empty()
            && let Some(anchor) = self.anchor(id, node)
        {
            self.html.push_str(" id=\"");
            escape(&anchor, &mut self.html);
            self.html.push('"');
        }
    }

    /// What the query block `id` found on the pages shown, as the app shows it: a table, or the blocks
    /// themselves under their headings.
    fn answer(&mut self, id: NodeId, node: &Node, answer: &Answer) {
        let graph = self.site.graph;
        let (statement, results) = (&answer.statement, &answer.results);
        let found = results.rows.iter().filter(|row| self.site.path_of(row.id).is_some());
        let found: Vec<&Row> = found.collect();
        self.site.hidden += results.rows.len() - found.len();
        self.html.push_str("<li class=\"query\"");
        self.identify(id, node);
        self.html.push('>');
        self.embedding.push(id);
        if found.is_empty() {
            self.html.push_str("<p class=\"note\">Nothing Matches</p>");
        } else if statement.view == View::Table {
            self.table(&results.columns, statement.group.as_ref().map(|group| &group.value), &reading::groups(graph, statement, found));
        } else {
            for group in reading::groups(graph, statement, found) {
                self.html.push_str("<p class=\"group\">");
                self.heading(statement.group.as_ref().map(|group| &group.value), &group);
                self.html.push_str("</p>");
                for row in group.rows {
                    match row.kind {
                        // Its Page Is the Heading Already.
                        Kind::Page if statement.group.is_none() => {}
                        Kind::Page => {
                            self.html.push_str("<p>");
                            self.page_link(row.id, &graph.short_title(row.id));
                            self.html.push_str("</p>");
                        }
                        Kind::Block => self.list(&[row.id], statement.view == View::List),
                    }
                }
            }
        }
        if results.more && statement.limit.is_none() {
            self.html.push_str("<p class=\"note\">More Results Are Not Shown</p>");
        }
        self.embedding.pop();
        self.children(&node.children);
        self.html.push_str("</li>");
    }

    /// The results of a query as a table, with a heading over each group when they are grouped `by` a field.
    fn table(&mut self, columns: &[Column], by: Option<&Field>, groups: &[reading::Group]) {
        self.html.push_str("<div class=\"scroll\"><table><thead><tr>");
        for column in columns {
            self.html.push_str("<th>");
            self.say(&column.label.clone().unwrap_or_else(|| column.field.value.label()));
            self.html.push_str("</th>");
        }
        self.html.push_str("</tr></thead><tbody>");
        for group in groups {
            if by.is_some() {
                let _ = write!(self.html, "<tr class=\"group\"><th colspan=\"{}\">", columns.len());
                self.heading(by, group);
                self.html.push_str("</th></tr>");
            }
            for row in &group.rows {
                self.html.push_str("<tr>");
                for (index, column) in columns.iter().enumerate() {
                    let text = row.values.get(index).cloned().flatten();
                    self.html.push_str("<td>");
                    self.cell(row, &column.field.value, text.as_deref());
                    self.html.push_str("</td>");
                }
                self.html.push_str("</tr>");
            }
        }
        self.html.push_str("</tbody></table></div>");
    }

    /// The heading of `group`: its page, or the value of the field the query groups `by`.
    fn heading(&mut self, by: Option<&Field>, group: &reading::Group) {
        match (by, group.page, group.rows.first()) {
            (Some(_), _, Some(row)) if row.group.is_none() => self.say("None"),
            (Some(field), _, Some(row)) => self.cell(row, field, Some(&group.title)),
            (_, Some(page), _) => self.page_link(page, &self.site.graph.short_title(page)),
            _ => self.say(&group.title),
        }
    }

    /// The `field` of a query's result, of which the database says `text`. What names another page is
    /// read from the graph again, so a page not shown is not named.
    fn cell(&mut self, row: &Row, field: &Field, text: Option<&str>) {
        let graph = self.site.graph;
        let shown = match field {
            Field::Title if row.kind == Kind::Block => {
                let (text, href) = self.reference(row.id, None);
                let _ = write!(self.html, "<a href=\"{}\">", href.unwrap_or_default());
                self.say(&text);
                return self.html.push_str("</a>");
            }
            Field::Title => Some(row.id),
            Field::Page => graph.page_of(row.id),
            Field::Namespace => graph.page_of(row.id).and_then(|page| graph.page_ancestors(page).last().copied()),
            Field::Property(key) => {
                let name = |kept: &str| kept == key || kept.strip_prefix(key.as_str()).is_some_and(|rest| rest.starts_with('/'));
                let kept = graph.node(row.id).into_iter().flat_map(|node| node.properties.iter());
                let kept: Vec<&Property> = kept.filter(|(kept, _)| name(kept)).map(|(_, property)| property).collect();
                let values: Vec<String> = kept.into_iter().filter_map(|property| self.value(property)).collect();
                let values = values.join(", ");
                return self.html.push_str(if values.is_empty() { "—" } else { &values });
            }
            Field::Created | Field::Updated | Field::Tags | Field::Kind => return self.say(text.unwrap_or("—")),
        };
        match shown.filter(|page| self.site.paths.contains_key(page)) {
            Some(page) => self.page_link(page, &graph.short_title(page)),
            None => {
                self.site.private += usize::from(shown.is_some());
                self.html.push('—');
            }
        }
    }

    /// Writes the page's citations where they belong, each told from the others as the style asks, and the
    /// works cited under the page.
    fn citations(&mut self) {
        let cited = std::mem::take(&mut self.cited);
        if cited.is_empty() {
            return;
        }
        let asked: Vec<Citation> = cited
            .iter()
            .map(|cited| Citation {
                key: &cited.key,
                supplement: cited.supplement.as_deref(),
                ..Citation::default()
            })
            .collect();
        let written = self.site.figures.bibliography.cited(&asked, DEFAULT_STYLE);
        // The Last One First, So the Places of Those Before It Stay Right.
        for (cited, runs) in cited.iter().zip(&written.texts).rev() {
            let text: String = match runs {
                Some(runs) => runs.iter().map(|run| run.text.as_str()).collect(),
                None => format!("@{}", cited.key),
            };
            let link = format!("<a class=\"cite\" href=\"#source:{}\">{}</a>", encoded(&cited.key), escaped(&text));
            self.html.insert_str(cited.at, &link);
        }
        if written.references.is_empty() {
            return;
        }
        self.html.push_str("<section class=\"sources\"><h2>Bibliography</h2><ul>");
        for work in &written.references {
            let _ = write!(self.html, "<li id=\"source:{}\">", escaped(&work.key));
            for run in &work.runs {
                self.run(run);
            }
            self.words.push(' ');
            self.html.push_str("</li>");
        }
        self.html.push_str("</ul></section>");
    }

    /// A stretch of a work's reference.
    fn run(&mut self, run: &Run) {
        let link = run.link.as_deref().and_then(web_address);
        let tags = [(run.italic, "em"), (run.bold, "strong")];
        if let Some(url) = link {
            let _ = write!(self.html, "<a href=\"{}\">", escaped(url));
        }
        for (_, tag) in tags.iter().filter(|(on, _)| *on) {
            let _ = write!(self.html, "<{tag}>");
        }
        escape(&run.text, &mut self.html);
        self.words.push_str(&run.text);
        for (_, tag) in tags.iter().rev().filter(|(on, _)| *on) {
            let _ = write!(self.html, "</{tag}>");
        }
        if link.is_some() {
            self.html.push_str("</a>");
        }
    }

    /// The name references find the block by, if any block has reason to.
    fn anchor(&self, id: NodeId, node: &Node) -> Option<String> {
        label::label_of(node).map(str::to_owned).or_else(|| self.site.anchors.contains(&id).then(|| id.to_string()))
    }

    /// The embedded block or page in the place of the block `id`.
    fn embed(&mut self, id: NodeId, node: &Node, embed: &Embed) {
        let graph = self.site.graph;
        let source = Source::of(graph, embed, &|name| self.site.labels.get(name).copied());
        let shown = source.is_none_or(|source| source.page(graph).is_some_and(|page| self.site.paths.contains_key(&page)));
        let mut targets: Vec<NodeId> = Vec::new();
        if !shown {
            self.site.private += 1;
        } else if reading::opens(graph, id, &self.embedding) {
            targets.extend(source.into_iter().flat_map(|source| source.blocks(graph)));
        }
        if targets.is_empty() && node.children.is_empty() {
            return;
        }
        self.html.push_str("<li class=\"embed\">");
        self.embedding.push(id);
        self.children(&targets);
        self.embedding.pop();
        self.children(&node.children);
        self.html.push_str("</li>");
    }

    fn code_block(&mut self, language: &str, body: &str) {
        self.html.push_str("<pre><code");
        if !language.is_empty() {
            self.html.push_str(" class=\"language-");
            escape(language, &mut self.html);
            self.html.push('"');
        }
        self.html.push('>');
        self.say(body);
        self.html.push_str("</code></pre>");
    }

    /// A block's own text, with its task, heading or callout around it.
    fn content(&mut self, node: &Node, content: &str, number: usize) {
        let figures = self.site.figures;
        let task = Task::of_in(node, &self.site.workflow);
        let kind = BlockType::of(content);
        let heading = markup::prefix(content).filter(|_| !kind.is_fence()).and_then(|prefix| match prefix.kind {
            // The Page's Title Is the First Heading.
            PrefixKind::Heading(level) => Some(level.saturating_add(1).min(6)),
            PrefixKind::Numbered => None,
        });
        let callout = markup::callout(content);
        if let Some(callout) = &callout {
            let _ = write!(self.html, "<aside class=\"callout {}\"><p class=\"title\">", callout.kind.function());
            self.say(callout.title.as_deref().unwrap_or(callout.kind.title()));
            self.html.push_str("</p>");
        }
        let element = heading.map_or_else(|| "div".to_owned(), |level| format!("h{level}"));
        let mut classes = vec!["text"];
        if kind.is_fence() || file_block::is_file_block(content) {
            classes.push("figure");
        }
        if task.as_ref().is_some_and(|task| matches!(task.status, Status::Done | Status::Canceled)) {
            classes.push("finished");
        }
        let _ = write!(self.html, "<{element} class=\"{}\">", classes.join(" "));
        if let Some(task) = &task {
            self.task_mark(task);
        }
        if number > 0 {
            let _ = write!(self.html, "<span class=\"number\">{number}.</span> ");
        }
        match kind {
            BlockType::Drawing(body) => self.drawing(&Drawing::parse(body), "Drawing", true),
            BlockType::Diagram(source) => match figures.diagrams.get(source) {
                Some(diagram) => {
                    let path = self.site.figure(source, "svg", || diagram.svg.clone().into_bytes());
                    let href = self.href(&path);
                    let _ = write!(
                        self.html,
                        "<img class=\"diagram\" src=\"{href}\" alt=\"Diagram\" loading=\"lazy\" style=\"width:{:.0}px\">",
                        diagram.width
                    );
                }
                None => self.code_block(markup::DIAGRAM, source),
            },
            BlockType::Query(body) => self.code_block(query::LANGUAGE, body),
            BlockType::Code(fence) => self.code_block(fence.language, fence.body),
            BlockType::Embed(_) | BlockType::Layout(_) | BlockType::Text => {
                for inline in markup::parse(content) {
                    self.inline(inline, content);
                }
            }
        }
        if let Some(task) = &task {
            self.task_dates(task);
        }
        let _ = write!(self.html, "</{element}>");
        self.words.push(' ');
        if callout.is_some() {
            self.html.push_str("</aside>");
        }
    }

    fn task_mark(&mut self, task: &Task) {
        let _ = write!(self.html, "<span class=\"mark {}\" role=\"img\" aria-label=\"", task.status.as_str());
        escape(&task.label, &mut self.html);
        self.html.push_str("\"></span>");
        // The Mark Alone Says a Built-In Status.
        if task.label != task.status.label() {
            self.html.push_str("<span class=\"state\">");
            self.say(&task.label);
            self.html.push_str("</span>");
        }
        if let Some(priority) = task.priority {
            let urgent = matches!(priority, Priority::Urgent | Priority::High);
            let _ = write!(self.html, "<span class=\"state{}\">", if urgent { " urgent" } else { "" });
            self.say(priority.label());
            self.html.push_str("</span>");
        }
    }

    fn task_dates(&mut self, task: &Task) {
        let repeat = task.repeat.map(|repeat| repeat.label());
        let dates = [
            ("Scheduled", task.scheduled.as_deref()),
            ("Due", task.deadline.as_deref()),
            ("Repeats", repeat.as_deref()),
            ("Done", task.completed.as_deref()),
        ];
        for (name, value) in dates {
            if let Some(value) = value {
                let _ = write!(self.html, " <span class=\"date\">{name} ");
                self.say(value);
                self.html.push_str("</span>");
            }
        }
    }

    /// One styled run of a block's text, which is `content`.
    fn inline(&mut self, mut inline: Inline, content: &str) {
        let figures = self.site.figures;
        if let Some(source) = snippet_source(&inline) {
            return match figures.snippets.get(&source) {
                Some(picture) => self.snippet(&source, picture),
                None => self.code(if inline.style.math { &source } else { &inline.text }),
            };
        }
        if inline.style.math {
            return match figures.formulas.get(&inline.text) {
                Some(formula) => self.formula(&inline.text, formula),
                None => self.code(&format!("${}$", inline.text)),
            };
        }
        let mut href = None;
        let mut class = "";
        let mut citation = None;
        match &inline.kind {
            InlineKind::File(file) => return self.file(file),
            InlineKind::Reference { title, kind } => {
                href = self.site.named(title).map(|page| self.href(&self.site.paths[&page]));
                if *kind == ReferenceKind::Tag {
                    class = "tag";
                }
            }
            InlineKind::Url(url) | InlineKind::Link(url) => href = web_address(url).map(escaped),
            InlineKind::BlockRef(target) => {
                class = "ref";
                (inline.text, href) = self.reference(*target, None);
            }
            InlineKind::Label { name, custom } => {
                let written = &content[inline.source.clone()];
                // Only a Name Written With Its `@` May Be a Source's.
                let source = written.starts_with('@') && figures.bibliography.get(name).is_some();
                match (self.site.labels.get(name).copied(), source) {
                    (Some(_), true) => {
                        self.site.clashes.insert(name.clone());
                        inline.text = written.to_owned();
                    }
                    (Some(target), false) => {
                        class = "ref";
                        let text = custom.then(|| inline.text.clone());
                        (inline.text, href) = self.reference(target, text);
                    }
                    (None, true) => {
                        let supplement = custom.then(|| std::mem::take(&mut inline.text));
                        inline.text.clear();
                        citation = Some((name.clone(), supplement));
                    }
                    (None, false) if written.starts_with('@') => inline.text = written.to_owned(),
                    (None, false) => inline.text = MISSING.to_owned(),
                }
            }
            InlineKind::Plain | InlineKind::Typst | InlineKind::Timestamp { .. } | InlineKind::Variable(_) => {}
        }
        let mut close: Vec<&str> = Vec::new();
        match (&href, class) {
            (Some(href), class) => {
                let class = if class.is_empty() { String::new() } else { format!(" class=\"{class}\"") };
                let _ = write!(self.html, "<a{class} href=\"{href}\">");
                close.push("</a>");
            }
            (None, "") => {}
            (None, class) => {
                let _ = write!(self.html, "<span class=\"{class}\">");
                close.push("</span>");
            }
        }
        let style = inline.style;
        let mut open = |html: &mut String, before: &str, after: &'static str| {
            html.push_str(before);
            close.push(after);
        };
        if style.strong {
            open(&mut self.html, "<strong>", "</strong>");
        }
        if style.emph {
            open(&mut self.html, "<em>", "</em>");
        }
        match style.highlight {
            Some(colour) if colour == markup::HIGHLIGHT => open(&mut self.html, "<mark>", "</mark>"),
            Some(colour) => open(&mut self.html, &format!("<mark style=\"background:{}\">", css(colour)), "</mark>"),
            None => {}
        }
        if style.underline {
            open(&mut self.html, "<u>", "</u>");
        }
        if style.strike {
            open(&mut self.html, "<s>", "</s>");
        }
        if let Some(colour) = style.fill {
            open(&mut self.html, &format!("<span style=\"color:{}\">", css(colour)), "</span>");
        }
        match style.script {
            Some(Script::Sub) => open(&mut self.html, "<sub>", "</sub>"),
            Some(Script::Super) => open(&mut self.html, "<sup>", "</sup>"),
            None => {}
        }
        if style.raw {
            open(&mut self.html, "<code>", "</code>");
        }
        if let Some((key, supplement)) = citation {
            self.cited.push(Cited { at: self.html.len(), key, supplement });
        }
        for (index, line) in inline.text.split('\n').enumerate() {
            if index > 0 {
                self.html.push_str("<br>");
                self.words.push(' ');
            }
            escape(line, &mut self.html);
            // No Space Is Added Here: One Word May Be Several Runs.
            self.words.push_str(line);
        }
        for tag in close.iter().rev() {
            self.html.push_str(tag);
        }
    }

    /// What a reference to the block `target` shows, `text` when it is written with its own, and
    /// where it leads.
    fn reference(&mut self, target: NodeId, text: Option<String>) -> (String, Option<String>) {
        let Some(node) = self.site.graph.node(target) else {
            return (text.unwrap_or_else(|| MISSING.to_owned()), None);
        };
        let Some(path) = self.site.path_of(target).cloned() else {
            if text.is_none() {
                self.site.private += 1;
            }
            return (text.unwrap_or_else(|| PRIVATE.to_owned()), None);
        };
        let shown = text.or_else(|| self.site.reference_text(target, REFERENCE_DEPTH)).unwrap_or_else(|| MISSING.to_owned());
        let anchor = self.anchor(target, node).map(|anchor| format!("#{}", encoded(&anchor))).unwrap_or_default();
        (shown, Some(format!("{}{anchor}", self.href(&path))))
    }

    fn code(&mut self, text: &str) {
        self.html.push_str("<code>");
        self.say(text);
        self.html.push_str("</code>");
    }

    fn formula(&mut self, source: &str, formula: &Outline) {
        self.html.push_str(if formula.display { "<span class=\"formula display\"" } else { "<span class=\"formula\"" });
        self.html.push_str(" role=\"img\" aria-label=\"");
        escape(source.trim(), &mut self.html);
        let size = set_size(formula.width, formula.height, formula.baseline, FORMULA_SCALE);
        let _ = write!(self.html, "\" style=\"{size}\">{}</span>", formula.svg);
        self.words.push_str(source);
        self.words.push(' ');
    }

    fn snippet(&mut self, source: &str, picture: &Picture) {
        let [light, dark] = [("light", &picture.images[0]), ("dark", &picture.images[1])]
            .map(|(theme, image)| self.site.figure(&format!("{theme} {source}"), "png", || image.clone()));
        let (light, dark) = (self.href(&light), self.href(&dark));
        let _ = write!(
            self.html,
            "<picture class=\"snippet\"><source srcset=\"{dark}\" media=\"(prefers-color-scheme: dark)\"><img src=\"{light}\" alt=\""
        );
        escape(source, &mut self.html);
        let _ = write!(self.html, "\" style=\"{}\"></picture>", set_size(picture.width, picture.height, picture.baseline, 1.));
    }

    /// An attached file: images, sound and films in place, anything else as a link to it.
    fn file(&mut self, held: &InlineFile) {
        let file = &held.file;
        let path = self.site.assets.link(&file.hash, &file.name);
        let href = self.href(&path);
        let media = file.media_type();
        let kind = media.split('/').next().unwrap_or_default();
        let overlay = held.drawing.as_deref().and_then(Drawing::overlay);
        match (kind, overlay) {
            ("image", Some(overlay)) if shows(media) => self.drawing(&overlay.over(&file.hash), &file.name, false),
            ("image", None) if shows(media) => {
                let _ = write!(self.html, "<img src=\"{href}\" loading=\"lazy\" alt=\"");
                escape(held.caption.as_deref().unwrap_or(&file.name), &mut self.html);
                self.html.push_str("\">");
            }
            ("audio" | "video", _) => {
                let _ = write!(self.html, "<{kind} controls preload=\"metadata\" src=\"{href}\"></{kind}>");
            }
            _ => {
                let _ = write!(self.html, "<a class=\"file\" href=\"{href}\" download>");
                self.say(&file.name);
                let _ = write!(self.html, "<small>{}</small></a>", size_text(file.size));
            }
        }
        if let Some(caption) = &held.caption {
            self.html.push_str("<span class=\"caption\">");
            self.say(caption);
            self.html.push_str("</span>");
        }
    }

    /// A drawing in its stacking order: its pictures, and each run of ink between them as SVG. It is as
    /// wide as the column when it `fills` it, and else its own size.
    fn drawing(&mut self, drawing: &Drawing, name: &str, fills: bool) {
        let (width, height) = (drawing.width, drawing.height);
        let wide = if fills { "100%".to_owned() } else { format!("{width:.0}px") };
        self.html.push_str("<span class=\"ink\" role=\"img\" aria-label=\"");
        escape(name, &mut self.html);
        let _ = write!(self.html, "\" style=\"width:{wide};aspect-ratio:{width:.0}/{height:.0}\">");
        for layer in drawing.layers() {
            match layer {
                Layer::Picture(picture) => {
                    let path = self.site.assets.link(&picture.hash, "picture");
                    let href = self.href(&path);
                    let share = |length: f32, whole: f32| length / whole * 100.;
                    let _ = write!(
                        self.html,
                        "<img src=\"{href}\" alt=\"\" loading=\"lazy\" style=\"left:{:.3}%;top:{:.3}%;width:{:.3}%;height:{:.3}%\">",
                        share(picture.x, width),
                        share(picture.y, height),
                        share(picture.width, width),
                        share(picture.height, height)
                    );
                }
                Layer::Ink(items) => self.html.push_str(&kastalia_ink::svg(drawing, &items)),
            }
        }
        self.html.push_str("</span>");
    }
}

/* === Public Functions === */

/// `pages` as a website called `title`, each given with its depth in the exported tree (0 for a page
/// whose parent is not exported), parents before their children. The caller picks the pages the
/// graph makes public (see [`kastalia_domain::website`]); no other page's text is in any file.
pub fn folder(graph: &Graph, pages: &[(NodeId, usize)], title: &str, figures: &Figures) -> Result<Site> {
    let pages: Vec<(NodeId, usize)> = pages.iter().copied().filter(|(page, _)| !graph.is_project(*page)).collect();
    if pages.is_empty() || pages.iter().any(|(page, _)| graph.node(*page).is_none()) {
        return Err(Error::NoPage);
    }
    let mut site = Builder::new(graph, &pages, title, figures);
    let entries = pages.iter().map(|(page, _)| site.page(*page)).collect::<Result<Vec<Entry>>>()?;
    site.index(&pages);
    let entries = serde_json::to_string(&entries).map_err(|error| Error::Write(error.to_string()))?;
    let mut problems = Vec::new();
    match site.private {
        0 => {}
        1 => problems.push("One reference to a page that is not public was left out.".to_owned()),
        count => problems.push(format!("{count} references to pages that are not public were left out.")),
    }
    match site.hidden {
        0 => {}
        1 => problems.push("One query result on a page that is not public was left out.".to_owned()),
        count => problems.push(format!("{count} query results on pages that are not public were left out.")),
    }
    problems.extend(crate::source_problems(&figures.bibliography));
    problems.extend(site.clashes.iter().map(|name| crate::clash(name)));
    let mut files = site.files;
    files.push((PathBuf::from("site.css"), STYLE.into()));
    files.push((PathBuf::from("site.js"), SCRIPT.into()));
    files.push((PathBuf::from("search.js"), format!("window.KASTALIA_PAGES = {entries};\n").into_bytes()));
    Ok(Site { files, assets: site.assets.out, problems })
}

/// The formulas in `blocks` that run no code, in order without repeats, as typed between their dollar
/// signs. `blocks` are all the site shows (see [`reading::reached`]).
pub fn formula_sources(graph: &Graph, blocks: &[NodeId]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for node in blocks.iter().filter_map(|block| graph.node(*block)) {
        if !node.content.contains('$') || markup::fence(&node.content).is_some() {
            continue;
        }
        for inline in markup::parse(&node.content) {
            let formula = inline.style.math && snippet_source(&inline).is_none() && !inline.text.trim().is_empty();
            if formula && seen.insert(inline.text.clone()) {
                out.push(inline.text);
            }
        }
    }
    out
}

/* === Private Functions === */

/// The file of each page, from the site's root: its title and those of the pages shown above it, in
/// lowercase words joined by hyphens, and a journal by its date.
fn paths(graph: &Graph, pages: &[(NodeId, usize)]) -> HashMap<NodeId, String> {
    let shown: HashSet<NodeId> = pages.iter().map(|(page, _)| *page).collect();
    let mut taken = HashSet::from(["index".to_owned()]);
    let mut out = HashMap::new();
    for &(page, _) in pages {
        let stem = match graph.node(page).and_then(|node| node.journal) {
            Some(day) => format!("{JOURNALS}/{:04}-{:02}-{:02}", day / 10_000, day / 100 % 100, day % 100),
            None => {
                let above = graph.page_ancestors(page).into_iter().filter(|above| shown.contains(above));
                let parts: Vec<String> = above.chain([page]).map(|page| segment(&graph.short_title(page))).collect();
                match parts.join("/") {
                    // Attached Files Have That Folder to Themselves.
                    stem if parts[0] == ASSETS => stem.replacen(ASSETS, "assets-page", 1),
                    stem => stem,
                }
            }
        };
        let mut chosen = stem.clone();
        let mut counter = 2;
        while !taken.insert(chosen.clone()) {
            chosen = format!("{stem}-{counter}");
            counter += 1;
        }
        out.insert(page, format!("{chosen}.html"));
    }
    out
}

/// `title` as one part of a path, which every system can name a file.
fn segment(title: &str) -> String {
    let mut slug = metadata::slug(title).replace('/', "-");
    while slug.len() > SEGMENT {
        slug.pop();
    }
    let slug = slug.trim_end_matches('-');
    let port = |name: &str| slug.strip_prefix(name).is_some_and(|rest| rest.len() == 1 && rest.bytes().all(|b| b.is_ascii_digit()));
    match slug {
        "" => "page".to_owned(),
        slug if DEVICES.contains(&slug) || port("com") || port("lpt") => format!("{slug}-page"),
        slug => slug.to_owned(),
    }
}

/// A whole HTML file around `body`. `up` leads from its folder to the site's root.
fn shell(title: &str, site: &str, description: Option<&str>, up: &str, body: &str) -> String {
    let description = description.map(|text| format!("<meta name=\"description\" content=\"{}\">\n", escaped(text))).unwrap_or_default();
    format!(
        "<!doctype html>\n\
         <html>\n\
         <head>\n\
         <meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"color-scheme\" content=\"light dark\">\n\
         <title>{}</title>\n\
         {description}\
         <link rel=\"stylesheet\" href=\"{up}site.css\">\n\
         <script src=\"{up}site.js\" data-root=\"{up}\" defer></script>\n\
         </head>\n\
         <body>\n\
         <header><a class=\"site\" href=\"{up}index.html\">{}</a>\
         <div class=\"search\" hidden><input type=\"search\" placeholder=\"Search\" aria-label=\"Search\"><ul></ul></div></header>\n\
         <main>{body}</main>\n\
         </body>\n\
         </html>\n",
        escaped(title),
        escaped(site)
    )
}

/// A figure's size in the text's own unit and how far it hangs below the line, so it grows with the
/// text around it.
fn set_size(width: f32, height: f32, baseline: f32, scale: f32) -> String {
    let em = |length: f32| length / TEXT_SIZE * scale;
    format!("width:{:.3}em;height:{:.3}em;vertical-align:{:.3}em", em(width), em(height), em(baseline - height))
}

fn css(colour: markup::Color) -> String {
    let [red, green, blue, alpha] = colour.0;
    format!("#{red:02x}{green:02x}{blue:02x}{alpha:02x}")
}

/// Whether browsers show images of this media type.
fn shows(media: &str) -> bool {
    matches!(media, "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/svg+xml" | "image/avif" | "image/bmp")
}

/// `url` when a link may lead there: a web page, or an address to write to or call.
fn web_address(url: &str) -> Option<&str> {
    let url = url.trim();
    let (scheme, rest) = url.split_once(':')?;
    let allowed = ["http", "https", "mailto", "tel"].iter().any(|allowed| scheme.eq_ignore_ascii_case(allowed));
    (allowed && !rest.is_empty() && !url.contains(char::is_whitespace)).then_some(url)
}

/// `text` with the characters HTML reads as markup written as entities, for text and for quoted
/// attributes.
fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
}

fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    escape(text, &mut out);
    out
}

/// A path as an address, with `/` kept.
fn encoded(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => out.push(byte as char),
            byte => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn png(snippet: &Snippet) -> Option<Vec<u8>> {
    let image = image::RgbaImage::from_raw(snippet.pixel_width, snippet.pixel_height, snippet.rgba.clone())?;
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Diagram;
    use kastalia_domain::{FileId, namespace};

    fn add(graph: &mut Graph, node: Node) -> NodeId {
        let id = NodeId::generate();
        if let Some(parent) = node.parent {
            graph.nodes.get_mut(&parent).unwrap().children.push(id);
        }
        graph.nodes.insert(id, node);
        id
    }

    fn block(graph: &mut Graph, parent: NodeId, content: &str) -> NodeId {
        add(graph, Node::block(parent, content))
    }

    fn under(graph: &mut Graph, title: &str, parent: NodeId) -> NodeId {
        let mut node = Node::page(title, None);
        node.properties.insert(namespace::PARENT.into(), namespace::parent_property(parent));
        add(graph, node)
    }

    fn site(graph: &Graph, pages: &[(NodeId, usize)]) -> Site {
        folder(graph, pages, "Notes", &Figures::default()).unwrap()
    }

    fn text(site: &Site, path: &str) -> String {
        let file = site.files.iter().find(|(found, _)| found == &PathBuf::from(path));
        String::from_utf8(file.unwrap_or_else(|| panic!("no {path}")).1.clone()).unwrap()
    }

    fn all(site: &Site) -> String {
        site.files.iter().map(|(path, bytes)| format!("{}\n{}\n", path.display(), String::from_utf8_lossy(bytes))).collect()
    }

    #[test]
    fn nothing_of_a_page_that_is_not_shown_is_in_any_file() {
        let mut graph = Graph::default();
        let secret = add(&mut graph, Node::page("Payroll", None));
        let hidden = block(&mut graph, secret, "Ada earns 90");
        let named = Property {
            kind: PropertyKind::Text,
            value: "pay".into(),
        };
        graph.nodes.get_mut(&hidden).unwrap().properties.insert(label::LABEL.into(), named);
        let child = under(&mut graph, "Open", secret);
        let page = add(&mut graph, Node::page("Home", None));
        block(&mut graph, page, &markup::id_ref(hidden));
        block(&mut graph, page, &markup::block_ref("pay"));
        block(&mut graph, page, &markup::block_embed("pay"));
        block(&mut graph, page, &markup::page_embed("Payroll"));
        block(&mut graph, page, "[[Payroll]] stays as typed");
        let boss = Property {
            kind: PropertyKind::Node,
            value: secret.to_string(),
        };
        graph.nodes.get_mut(&page).unwrap().properties.insert("source".into(), boss);
        let site = site(&graph, &[(page, 0), (child, 0)]);
        let all = all(&site);
        assert!(!all.contains("earns"), "no words of the page");
        assert!(!all.contains(&secret.to_string()) && !all.contains(&hidden.to_string()), "nor its ids");
        assert!(!all.contains("payroll"), "nor an address with its name: the page under it is at the root");
        let home = text(&site, "home.html");
        assert!(home.contains("<span class=\"ref\">Private Block</span>"));
        assert!(!home.contains("<dt>source"));
        assert!(home.contains("Payroll") && !home.contains(">Payroll</a>"), "a link the person typed is plain text");
        assert!(text(&site, "open.html").contains("<h1>Open</h1>"));
        assert_eq!(site.problems.len(), 1);
    }

    #[test]
    fn what_a_person_typed_never_becomes_markup() {
        let mut graph = Graph::default();
        let page = add(&mut graph, Node::page("<script>alert(1)</script>", None));
        block(&mut graph, page, "<img src=x onerror=alert(1)> & \"quotes\"");
        block(&mut graph, page, "```\"><b>\n</code><script>\n```");
        block(&mut graph, page, "#link(\"javascript:alert(1)\")[Click] #link(\"https://example.org/?a=1&b=2\")[Web]");
        let site = site(&graph, &[(page, 0)]);
        let path = site.files.iter().map(|(path, _)| path.to_string_lossy()).find(|path| path.contains("alert")).unwrap();
        for html in [text(&site, &path), text(&site, "index.html")] {
            assert!(!html.contains("<script>") && !html.contains("<img") && !html.contains("<b>"), "{html}");
            assert!(!html.contains("javascript:"), "{html}");
        }
        assert!(text(&site, &path).contains("href=\"https://example.org/?a=1&amp;b=2\">Web</a>"));
    }

    #[test]
    fn pages_go_in_folders_by_namespace_and_link_to_each_other() {
        let mut graph = Graph::default();
        let work = add(&mut graph, Node::page("Work & Play", None));
        let plan = under(&mut graph, "Plan", work);
        let index = add(&mut graph, Node::page("Index", None));
        let assets = add(&mut graph, Node::page("Assets", None));
        let twin = add(&mut graph, Node::page("Work -- Play", None));
        let day = add(&mut graph, Node::page("Dec 13th, 2026", Some(20_261_213)));
        let target = block(&mut graph, index, "The point");
        block(&mut graph, plan, &format!("See [[Index]] and {}", markup::id_ref(target)));
        block(&mut graph, day, "Worked on [[Work & Play/Plan]]");
        let site = site(&graph, &[(work, 0), (plan, 1), (index, 0), (assets, 0), (twin, 0), (day, 0)]);
        let html = text(&site, "work-play/plan.html");
        assert!(html.contains("href=\"../site.css\"") && html.contains("data-root=\"../\""));
        assert!(html.contains("<a href=\"../work-play.html\">Work &amp; Play</a>"), "the page above it: {html}");
        assert!(html.contains("<a href=\"../index-2.html\">"), "a page called Index leaves the first page alone: {html}");
        assert!(html.contains(&format!("<a class=\"ref\" href=\"../index-2.html#{target}\">The point</a>")), "{html}");
        assert!(html.contains("<a href=\"../journals/2026-12-13.html\">"), "the journal links here");
        assert!(text(&site, "index-2.html").contains(&format!("<li id=\"{target}\">")));
        assert!(text(&site, "work-play.html").contains("<a href=\"work-play/plan.html\">Plan</a>"));
        text(&site, "assets-page.html");
        text(&site, "work-play-2.html");
        let front = text(&site, "index.html");
        assert!(
            front.contains(
                "<ul><li><a href=\"work-play.html\">Work &amp; Play</a>\
                 <ul><li><a href=\"work-play/plan.html\">Plan</a></li></ul></li>\
                 <li><a href=\"index-2.html\">Index</a></li>"
            ),
            "{front}"
        );
        assert!(front.contains("<h2>Journals</h2><ul><li><a href=\"journals/2026-12-13.html\">"));
    }

    #[test]
    fn tasks_callouts_headings_and_figures_show_as_in_the_app() {
        let mut graph = Graph::default();
        let page = add(&mut graph, Node::page("Home", None));
        let task = block(&mut graph, page, "Ship it");
        let status = Property {
            kind: PropertyKind::Text,
            value: "done".into(),
        };
        graph.nodes.get_mut(&task).unwrap().properties.insert("status".into(), status);
        block(&mut graph, page, "= Heading");
        block(&mut graph, page, "a *b* `c` $x^2$ $y$");
        block(&mut graph, page, "```d2\na -> b\n```");
        block(&mut graph, page, "```query\n(task todo)\n```");
        let mut held = Node::block(page, "");
        held.files.push(kastalia_domain::File {
            id: FileId::generate(),
            hash: "ab".repeat(32),
            name: "report.pdf".into(),
            mime: "application/pdf".into(),
            size: 2048,
        });
        add(&mut graph, held);
        let sources = formula_sources(&graph, &graph.node(page).unwrap().children);
        assert_eq!(sources.len(), 2);
        let mut figures = Figures::default();
        figures.diagrams.insert("a -> b".into(), Diagram { svg: "<svg/>".into(), width: 120. });
        let outline = Outline {
            svg: "<svg id=\"x\"/>".into(),
            width: 16.,
            height: 32.,
            baseline: 24.,
            display: false,
        };
        figures.formulas.insert(sources[0].clone(), outline);
        let site = folder(&graph, &[(page, 0)], "Notes", &figures).unwrap();
        let html = text(&site, "home.html");
        for shown in [
            "<span class=\"mark done\"",
            "<h2 class=\"text\">Heading</h2>",
            "<strong>b</strong>",
            "<code>c</code>",
            "style=\"width:1.200em;height:2.400em;vertical-align:-0.600em\"><svg id=\"x\"/></span>",
            "<code>$y$</code>",
            "<pre><code class=\"language-query\">(task todo)</code></pre>",
            "<img class=\"diagram\" src=\"figures/1.svg\"",
            "href=\"assets/report.pdf\" download>report.pdf<small>2.0 KB</small></a>",
        ] {
            assert!(html.contains(shown), "{shown} in {html}");
        }
        assert_eq!(text(&site, "figures/1.svg"), "<svg/>");
        assert_eq!(site.assets, [(PathBuf::from("assets/report.pdf"), "ab".repeat(32))]);
        assert!(site.problems.is_empty(), "{:?}", site.problems);
        assert!(text(&site, "search.js").contains("{\"title\":\"Home\",\"path\":\"home.html\",\"text\":\"Ship it Heading a b c"));
    }

    #[test]
    fn queries_show_what_they_found_on_public_pages() {
        use kastalia_domain::reading::Results;
        let mut graph = Graph::default();
        let home = add(&mut graph, Node::page("Home", None));
        let plans = add(&mut graph, Node::page("Plans", None));
        let secret = add(&mut graph, Node::page("Secret", None));
        let tent = block(&mut graph, plans, "Pack the *tent*");
        block(&mut graph, tent, "With pegs");
        let hidden = block(&mut graph, secret, "Buy the ring");
        let about = Property {
            kind: PropertyKind::Node,
            value: secret.to_string(),
        };
        graph.nodes.get_mut(&tent).unwrap().properties.insert("about".into(), about);
        let list = block(&mut graph, home, "```query\nlist\n```");
        let table = block(&mut graph, home, "```query\ntable title, page, about\n```");
        let grouped = block(&mut graph, home, "```query\nlist\ngroup by about\n```");
        let answer = |text: &str, found: &[NodeId]| {
            let statement = query::parse(text).statement;
            let columns = if statement.view == View::Table { statement.table_columns() } else { Vec::new() };
            let row = |id: &NodeId| Row {
                id: *id,
                kind: Kind::Block,
                page: graph.page_of(*id),
                group: Some("Secret".into()),
                values: columns.iter().map(|_| Some("Secret".into())).collect(),
            };
            let results = Results {
                rows: found.iter().map(row).collect(),
                columns: columns.clone(),
                more: false,
            };
            Answer { statement, results }
        };
        let figures = Figures {
            answers: Answers::from([
                (list, answer("list", &[tent, hidden])),
                (table, answer("table title, page, about", &[tent])),
                (grouped, answer("list\ngroup by about", &[tent])),
            ]),
            ..Figures::default()
        };
        let site = folder(&graph, &[(home, 0), (plans, 0)], "Notes", &figures).unwrap();
        let html = text(&site, "home.html");
        for shown in [
            "<p class=\"group\"><a href=\"plans.html\">Plans</a></p><ul><li>".to_owned(),
            "<strong>tent</strong>".to_owned(),
            "With pegs".to_owned(),
            format!("<td><a href=\"plans.html#{tent}\">Pack the tent</a></td><td><a href=\"plans.html\">Plans</a></td><td>—</td>"),
        ] {
            assert!(html.contains(&shown), "{shown} in {html}");
        }
        assert!(text(&site, "plans.html").contains(&format!("id=\"{tent}\"")), "the table's title leads somewhere");
        for (path, _) in &site.files {
            let written = text(&site, &path.to_string_lossy().replace('\\', "/"));
            assert!(!written.contains("Secret") && !written.contains("the ring"), "{path:?} names a page that is not public");
        }
        assert!(site.problems.contains(&"One query result on a page that is not public was left out.".to_owned()), "{:?}", site.problems);
    }

    #[test]
    fn citations_are_written_and_their_works_listed() {
        let mut graph = Graph::default();
        let page = add(&mut graph, Node::page("Home", None));
        block(&mut graph, page, "As @lexicon and @lexicon[p. 7] say, not @nobody");
        let both = block(&mut graph, page, "See @atlas");
        graph.nodes.get_mut(&both).unwrap().properties.insert(label::LABEL.into(), label::set(both, "atlas").value.unwrap());
        let source = |key: &str, title: &str| format!("{key}:\n  type: book\n  title: {title}\n  author: Liddell, Henry\n  date: 1843\n");
        let bibliography = Bibliography::read(&(source("lexicon", "A Lexicon") + &source("atlas", "An Atlas")));
        let figures = Figures { bibliography, ..Figures::default() };
        let site = folder(&graph, &[(page, 0)], "Notes", &figures).unwrap();
        let html = text(&site, "home.html");
        assert_eq!(html.matches("<a class=\"cite\" href=\"#source:lexicon\">").count(), 2, "{html}");
        assert!(html.contains("Liddell 1843") && !html.contains("@lexicon") && html.contains("@nobody"), "{html}");
        assert!(html.contains("<section class=\"sources\"><h2>Bibliography</h2><ul><li id=\"source:lexicon\">"), "{html}");
        assert_eq!(site.problems, ["@atlas names both a block and a bibliography entry"]);
    }

    #[test]
    fn an_embed_that_holds_itself_ends() {
        let mut graph = Graph::default();
        let page = add(&mut graph, Node::page("Loop", None));
        block(&mut graph, page, "Once");
        block(&mut graph, page, &markup::page_embed("Loop"));
        let html = text(&site(&graph, &[(page, 0)]), "loop.html");
        assert_eq!(html.matches("Once").count(), 2, "the block and its one copy");
    }
}
