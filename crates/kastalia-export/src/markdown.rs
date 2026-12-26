/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Exports pages as Markdown that Logseq and Obsidian both open. Each page is a bulleted outline,
// one `- ` bullet per block with its children indented beneath it, as `kastalia_domain::outline`
// writes it. Inline markup turns from Kastalia's Typst style into Markdown: `*strong*` becomes
// `**strong**`, `_emphasis_` becomes `*emphasis*`, `#strike[…]` `~~…~~`, `#highlight[…]` `==…==`,
// `#link("url")[…]` `[…](url)`, underline, sub and super their HTML tags, and a heading or numbered
// item its Markdown prefix; links, tags, raw and math spans keep their form, and any other Typst
// call is kept as written in a code span.
//
// Block properties are written as Logseq's `key:: value` lines, which Obsidian's Dataview also
// reads, tasks as Logseq's `TODO`, `[#A]`, `SCHEDULED:` and `:LOGBOOK:` syntax, and page properties
// as YAML front matter. Attached files are copied into an `assets` folder and linked from their
// block, images as `![name](…)` so both apps show them inline.
//
// A graph exports as a folder: `pages/` with one file per page, nested in folders by namespace,
// `journals/` with one `YYYY_MM_DD.md` file per day as Logseq names them, and `assets/`.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

// Third Party Imports
use kastalia_blobs::BlobStore;
use kastalia_domain::file_block::{self, InlineFile};
use kastalia_domain::highlight::BOOKKEEPING;
use kastalia_domain::label;
use kastalia_domain::markup::{self, InlineKind, PrefixKind, ReferenceKind, Script, Style};
use kastalia_domain::metadata::TAGS;
use kastalia_domain::outline::{self, TextBlock};
use kastalia_domain::task::{Clock, DEADLINE, LOGBOOK, PRIORITY, Priority, REPEAT, Repeat, SCHEDULED, STATUS, Status};
use kastalia_domain::{File, Graph, Kind, Node, NodeId, Property, PropertyKind};
use time::OffsetDateTime;
use time::macros::format_description;

// Local Imports
use crate::error::{Error, Result};

/* === Constants === */

/// The folder pages go in when a graph exports as a folder.
const PAGES: &str = "pages";

/// The folder journal days go in.
const JOURNALS: &str = "journals";

/// The folder attached files are copied to.
pub const ASSETS: &str = "assets";

/// Characters no file name may hold on some system, replaced by `_`.
const UNSAFE: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];

/* === Structs === */

/// A set of Markdown files and the attached files they link to, ready to write under a folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bundle {
    /// Each Markdown file's path under the folder, and its text.
    pub files: Vec<(PathBuf, String)>,

    /// Each attached file's path under the folder, and the blob it copies.
    pub assets: Vec<(PathBuf, String)>,
}

/// The attached files a bundle links to, each under a unique name in the assets folder.
#[derive(Default)]
pub(crate) struct Assets {
    by_hash: HashMap<String, String>,
    taken: HashSet<String>,
    pub(crate) out: Vec<(PathBuf, String)>,
}

/* === Implementations === */

impl Bundle {
    /// Writes the bundle under `root`, creating folders as needed, with attached files read from
    /// `blobs`. Returns how many Markdown files it wrote.
    pub fn write(&self, root: &Path, blobs: &dyn BlobStore) -> Result<usize> {
        let fail = |path: &Path, error: &dyn std::fmt::Display| Error::Write(format!("{}: {error}", path.display()));
        for (path, text) in &self.files {
            let target = root.join(path);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|error| fail(parent, &error))?;
            }
            std::fs::write(&target, text).map_err(|error| fail(&target, &error))?;
        }
        for (path, hash) in &self.assets {
            let target = root.join(path);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|error| fail(parent, &error))?;
            }
            let bytes = blobs.get(hash).map_err(|error| fail(&target, &error))?;
            std::fs::write(&target, bytes).map_err(|error| fail(&target, &error))?;
        }
        Ok(self.files.len())
    }
}

impl Assets {
    /// The path, from the assets folder's parent, that a link to `hash` named `name` uses.
    pub(crate) fn link(&mut self, hash: &str, name: &str) -> String {
        if let Some(found) = self.by_hash.get(hash) {
            return format!("{ASSETS}/{found}");
        }
        let name = file_name(name);
        let (stem, extension) = match name.rsplit_once('.') {
            Some((stem, extension)) if !stem.is_empty() => (stem.to_owned(), format!(".{extension}")),
            _ => (name.clone(), String::new()),
        };
        let mut chosen = name;
        let mut counter = 2;
        while !self.taken.insert(chosen.to_lowercase()) {
            chosen = format!("{stem}-{counter}{extension}");
            counter += 1;
        }
        self.by_hash.insert(hash.to_owned(), chosen.clone());
        self.out.push((PathBuf::from(ASSETS).join(&chosen), hash.to_owned()));
        format!("{ASSETS}/{chosen}")
    }
}

/* === Public Functions === */

/// One page as a Markdown file named `name`, with its attached files in an `assets` folder beside it.
pub fn page(graph: &Graph, page: NodeId, name: &str) -> Result<Bundle> {
    let mut assets = Assets::default();
    if graph.is_project(page) {
        return Err(Error::NoPage);
    }
    let text = page_text(graph, page, "", &referenced(graph), &mut assets)?;
    Ok(Bundle {
        files: vec![(PathBuf::from(name), text)],
        assets: assets.out,
    })
}

/// `pages` as a folder: pages under `pages/`, nested by namespace, journals under `journals/` and
/// attached files under `assets/`.
pub fn folder(graph: &Graph, pages: &[NodeId]) -> Result<Bundle> {
    let mut assets = Assets::default();
    let referenced = referenced(graph);
    let mut taken = HashSet::new();
    let mut files = Vec::new();
    for &page in pages {
        if graph.is_project(page) {
            continue;
        }
        let node = graph.node(page).ok_or(Error::NoPage)?;
        let path = match node.journal {
            Some(day) => PathBuf::from(JOURNALS).join(format!("{}_{:02}_{:02}.md", day / 10000, day / 100 % 100, day % 100)),
            None => {
                let mut path = PathBuf::from(PAGES);
                for ancestor in graph.page_ancestors(page) {
                    path.push(file_name(&graph.short_title(ancestor)));
                }
                path.push(file_name(&graph.short_title(page)));
                unique(path, &mut taken)
            }
        };
        let depth = path.components().count() - 1;
        let up = "../".repeat(depth);
        files.push((path, page_text(graph, page, &up, &referenced, &mut assets)?));
    }
    Ok(Bundle { files, assets: assets.out })
}

/// Kastalia block text as Markdown.
pub fn to_markdown(text: &str) -> String {
    written(text, &mut |file| escape(&file.file.name, None))
}

/// [`to_markdown`], with `file` writing each file in the text.
fn written(text: &str, file: &mut dyn FnMut(&InlineFile) -> String) -> String {
    if markup::fence(text).is_some() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() + 8);
    match markup::prefix(text).map(|prefix| prefix.kind) {
        Some(PrefixKind::Heading(level)) => {
            out.push_str(&"#".repeat(usize::from(level)));
            out.push(' ');
        }
        Some(PrefixKind::Numbered) => out.push_str("1. "),
        None => {}
    }
    // The Runs of One Labelled Link Are Gathered, Then Written as `[label](url)`.
    let mut link: Option<(String, String)> = None;
    for inline in markup::parse(text) {
        let url = match &inline.kind {
            InlineKind::Link(url) => Some(url.clone()),
            _ => None,
        };
        if link.as_ref().map(|(open, _)| open) != url.as_ref()
            && let Some((open, label)) = link.take()
        {
            out.push_str(&format!("[{label}]({open})"));
        }
        let target = match (&url, &mut link) {
            (Some(_), Some((_, label))) => label,
            (Some(url), None) => &mut link.insert((url.clone(), String::new())).1,
            (None, _) => &mut out,
        };
        let before = target.chars().next_back();
        let body = match &inline.kind {
            // An Embed's Braces Are Markers the Parse Hides; Logseq Writes Them the Same Way.
            InlineKind::Reference { .. } | InlineKind::BlockRef(_)
                if text[..inline.source.start].ends_with("{{embed ") && text[inline.source.end..].starts_with("}}") =>
            {
                format!("{{{{embed {}}}}}", &text[inline.source.clone()])
            }
            // Markdown Notes Apps Write a Tag of Any Title in Brackets.
            InlineKind::Reference { title, kind: ReferenceKind::Tag } if text[inline.source.clone()].starts_with("#tag(") => {
                format!("#[[{title}]]")
            }
            InlineKind::Reference { .. }
            | InlineKind::Url(_)
            | InlineKind::BlockRef(_)
            | InlineKind::Label { .. }
            | InlineKind::Timestamp { .. }
            | InlineKind::Variable(_) => text[inline.source.clone()].to_owned(),
            InlineKind::Typst => raw(&inline.text),
            InlineKind::File(held) => file(held),
            InlineKind::Plain | InlineKind::Link(_) if inline.style.raw => raw(&inline.text),
            InlineKind::Plain | InlineKind::Link(_) if inline.style.math => format!("${}$", inline.text),
            InlineKind::Plain | InlineKind::Link(_) => escape(&inline.text, before),
        };
        wrap(&body, inline.style, target);
    }
    if let Some((open, label)) = link {
        out.push_str(&format!("[{label}]({open})"));
    }
    // A Callout Is the Quote Obsidian and GitHub Draw as One, `> [!WARNING] Title`; Logseq Shows a Quote.
    if let Some(callout) = markup::callout(text) {
        let title = callout.title.map(|title| format!(" {}", escape(&title, None))).unwrap_or_default();
        let body: Vec<String> = out.lines().map(|line| format!("> {line}")).collect();
        return format!("> [!{}]{title}\n{}", callout.kind.function().to_uppercase(), body.join("\n"));
    }
    out
}

/* === Private Functions === */

/// The Markdown file of `page`: front matter for its properties, then its blocks as an outline.
/// `up` leads from the file's folder back to the bundle's root, where `assets` is.
fn page_text(graph: &Graph, page: NodeId, up: &str, referenced: &Referenced, assets: &mut Assets) -> Result<String> {
    let node = graph.node(page).ok_or(Error::NoPage)?;
    let mut out = String::new();
    let mut front = Vec::new();
    if node.journal.is_none() {
        front.push(("title".to_owned(), yaml(&graph.page_title(page))));
    }
    for (key, value) in properties(graph, node) {
        front.push((key, yaml(&value)));
    }
    if !front.is_empty() {
        out.push_str("---\n");
        for (key, value) in front {
            out.push_str(&format!("{key}: {value}\n"));
        }
        out.push_str("---\n\n");
    }
    let mut blocks: Vec<TextBlock> = node.children.iter().filter_map(|child| block(graph, *child, up, referenced, assets)).collect();
    // Files Attached to the Page Itself, as Scripts May Do, Follow Its Blocks.
    blocks.extend(file_block::loose(node).iter().map(|file| TextBlock {
        content: file_link(file, up, assets),
        ..TextBlock::default()
    }));
    match kastalia_domain::layout::is_document(node) {
        true => paragraphs(&blocks, &mut out),
        false => out.push_str(&outline::write(&blocks)),
    }
    Ok(out)
}

/// A document page's blocks as paragraphs separated by blank lines, children after their parent,
/// since indented Markdown would read as code. Property lines stay under their paragraph.
fn paragraphs(blocks: &[TextBlock], out: &mut String) {
    for block in blocks {
        if !block.content.trim().is_empty() || !block.properties.is_empty() {
            if !out.is_empty() && !out.ends_with("\n\n") {
                out.push_str(if out.ends_with('\n') { "\n" } else { "\n\n" });
            }
            out.push_str(block.content.trim_end());
            for (key, value) in &block.properties {
                out.push_str(&format!("\n{key}:: {value}"));
            }
            out.push('\n');
        }
        paragraphs(&block.children, out);
    }
}

/// The blocks some block references or embeds, by id or by label, which carry an `id::` property in
/// Markdown so Logseq finds them, with the graph's labels, which Markdown writes as those ids.
struct Referenced {
    ids: HashSet<NodeId>,
    labels: HashMap<String, NodeId>,
}

fn referenced(graph: &Graph) -> Referenced {
    let labels = label::labels(graph);
    let mut ids: HashSet<NodeId> = HashSet::new();
    for node in graph.nodes.values() {
        ids.extend(markup::block_refs(&node.content).into_iter().map(|reference| reference.id));
        if node.content.contains(['@', '<']) {
            ids.extend(markup::label_refs(&node.content).into_iter().filter_map(|(name, _)| labels.get(&name).copied()));
        }
    }
    Referenced { ids, labels }
}

fn block(graph: &Graph, id: NodeId, up: &str, referenced: &Referenced, assets: &mut Assets) -> Option<TextBlock> {
    let node = graph.node(id)?;
    let mut lines: Vec<String> = Vec::new();
    let mut first = String::new();
    // A Status of the Graph's Own Naming Is Written as the Marker of What It Counts As.
    if let Some(status) = node.properties.contains_key(STATUS).then(|| graph.task(id)).flatten().map(|task| task.status) {
        first.push_str(match status {
            Status::Todo => "TODO ",
            Status::Doing => "DOING ",
            Status::Done => "DONE ",
            Status::Canceled => "CANCELED ",
        });
    }
    if let Some(priority) = node.properties.get(PRIORITY).and_then(|property| Priority::parse(&property.value)) {
        first.push_str(match priority {
            Priority::Urgent | Priority::High => "[#A] ",
            Priority::Medium => "[#B] ",
            Priority::Low => "[#C] ",
        });
    }
    // A File Is Written as a Link to It, Which Logseq Reads as an Embedded File.
    let content = label::to_ids(&file_block::text(node), |name| referenced.labels.get(name).copied());
    first.push_str(&written(&content, &mut |held| file_link(&held.file, up, assets)));
    lines.push(first);
    // A Repeat Rides on Each Date, as Logseq Writes It: `SCHEDULED: <2026-12-19 Sat .+1d>`.
    let repeat =
        node.properties.get(REPEAT).and_then(|property| Repeat::parse(&property.value)).map(|repeat| format!(" {}", repeat.to_text()));
    for (key, marker) in [(SCHEDULED, "SCHEDULED"), (DEADLINE, "DEADLINE")] {
        if let Some(date) = node.properties.get(key).and_then(|property| stamp(&property.value)) {
            lines.push(format!("{marker}: <{date}{}>", repeat.as_deref().unwrap_or_default()));
        }
    }
    let clocks: Vec<String> = node
        .properties
        .iter()
        .filter(|(key, _)| key.strip_prefix(LOGBOOK).is_some_and(|rest| rest.starts_with('/')))
        .filter_map(|(_, property)| Clock::parse(&property.value))
        .filter_map(|clock| clock_line(&clock))
        .collect();
    if !clocks.is_empty() {
        lines.push(":LOGBOOK:".to_owned());
        lines.extend(clocks);
        lines.push(":END:".to_owned());
    }
    lines.extend(file_block::loose(node).iter().map(|file| file_link(file, up, assets)));
    let mut properties: Vec<(String, String)> =
        properties(graph, node).into_iter().filter(|(key, _)| key != STATUS && key != PRIORITY && key != "id").collect();
    if referenced.ids.contains(&id) {
        properties.insert(0, ("id".to_owned(), id.to_string()));
    }
    Some(TextBlock {
        content: lines.join("\n"),
        properties,
        collapsed: node.collapsed,
        children: node.children.iter().filter_map(|child| block(graph, *child, up, referenced, assets)).collect(),
    })
}

/// The link to `file` among the bundle's assets, shown in place when it is an image.
fn file_link(file: &File, up: &str, assets: &mut Assets) -> String {
    let link = format!("{up}{}", assets.link(&file.hash, &file.name)).replace(' ', "%20");
    let bang = if file.media_type().starts_with("image/") { "!" } else { "" };
    format!("{bang}[{}]({link})", file.name.replace(['[', ']'], ""))
}

/// A node's properties as written text, multi-valued ones joined with commas. Task fields are left
/// to the task syntax, and page references are written as links.
fn properties(graph: &Graph, node: &Node) -> Vec<(String, String)> {
    let mut grouped: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (key, property) in node.visible_properties() {
        let (base, member) = key.split_once('/').map_or((key.as_str(), None), |(base, member)| (base, Some(member)));
        if BOOKKEEPING.contains(&key.as_str()) || matches!(base, SCHEDULED | DEADLINE | LOGBOOK | REPEAT) {
            continue;
        }
        let value = match (base, member) {
            (TAGS, Some(member)) => {
                let tag = if property.value.trim().is_empty() { member } else { property.value.trim() };
                format!("[[{tag}]]")
            }
            _ => value(graph, property),
        };
        grouped.entry(base.to_owned()).or_default().push(value);
    }
    grouped.into_iter().map(|(key, values)| (key, values.join(", "))).collect()
}

fn value(graph: &Graph, property: &Property) -> String {
    match property.kind {
        PropertyKind::Node => NodeId::parse(&property.value)
            .and_then(|id| Some((id, graph.node(id)?)))
            .map(|(id, node)| format!("[[{}]]", if node.kind == Kind::Block { node.content.clone() } else { graph.page_title(id) }))
            .unwrap_or_else(|| property.value.clone()),
        _ => property.value.replace('\n', " "),
    }
}

/// A `YYYY-MM-DD` date as an Org stamp's inside, with its weekday: `2026-12-18 Fri`.
fn stamp(date: &str) -> Option<String> {
    let parsed = time::Date::parse(date.trim(), format_description!("[year]-[month]-[day]")).ok()?;
    let weekday = parsed.weekday().to_string();
    Some(format!("{} {}", date.trim(), &weekday[..3]))
}

/// A Logseq `CLOCK:` line for a time log entry, in UTC.
fn clock_line(clock: &Clock) -> Option<String> {
    let at = |ms: i64| -> Option<String> {
        let moment = OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000)).ok()?;
        let weekday = moment.weekday().to_string();
        let text = moment.format(format_description!("[year]-[month]-[day] _ [hour]:[minute]:[second]")).ok()?;
        Some(format!("[{}]", text.replace('_', &weekday[..3])))
    };
    let start = at(clock.start)?;
    Some(match clock.end {
        Some(end) => {
            let seconds = (end - clock.start).max(0) / 1000;
            let spent = format!("{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60);
            format!("CLOCK: {start}--{} =>  {spent}", at(end)?)
        }
        None => format!("CLOCK: {start}"),
    })
}

/// Surrounds `body` with the Markdown markers for `style`, keeping edge spaces outside them, since
/// Markdown does not open emphasis before a space.
fn wrap(body: &str, style: Style, out: &mut String) {
    let mut open = String::new();
    let mut close = String::new();
    let mut pair = |before: &str, after: &str| {
        open.push_str(before);
        close.insert_str(0, after);
    };
    match (style.strong, style.emph) {
        (true, true) => pair("***", "***"),
        (true, false) => pair("**", "**"),
        (false, true) => pair("*", "*"),
        (false, false) => {}
    }
    if style.strike {
        pair("~~", "~~");
    }
    if style.highlight.is_some() {
        pair("==", "==");
    }
    if style.underline {
        pair("<u>", "</u>");
    }
    match style.script {
        Some(Script::Sub) => pair("<sub>", "</sub>"),
        Some(Script::Super) => pair("<sup>", "</sup>"),
        None => {}
    }
    let inner = body.trim();
    if open.is_empty() || inner.is_empty() {
        out.push_str(body);
        return;
    }
    let start = body.len() - body.trim_start().len();
    out.push_str(&body[..start]);
    out.push_str(&open);
    out.push_str(inner);
    out.push_str(&close);
    out.push_str(&body[start + inner.len()..]);
}

/// A raw span in as many backticks as it needs.
fn raw(text: &str) -> String {
    let mut fence = "`".to_owned();
    while text.contains(&fence) {
        fence.push('`');
    }
    let pad = if text.starts_with('`') || text.ends_with('`') { " " } else { "" };
    format!("{fence}{pad}{text}{pad}{fence}")
}

/// Plain text with the characters Markdown would read as markup escaped. `before` is the character
/// written just before it.
fn escape(text: &str, before: Option<char>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut previous = before;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        let starts_line = previous.is_none_or(|previous| previous == '\n');
        let escaped = match c {
            '\\' | '*' | '`' | '$' => true,
            '~' => next == Some(c),
            '=' => starts_line || next == Some(c),
            '_' => previous.is_none_or(|previous| !previous.is_alphanumeric()) || next.is_none_or(|next| !next.is_alphanumeric()),
            '[' => next == Some('['),
            '#' => starts_line || next.is_some_and(|next| !next.is_whitespace()),
            '>' | '+' | '-' => starts_line,
            _ => false,
        };
        if escaped {
            out.push('\\');
        }
        out.push(c);
        previous = Some(c);
    }
    out
}

/// A double-quoted YAML scalar, or the bare text when it reads back the same.
fn yaml(text: &str) -> String {
    let plain = !text.is_empty()
        && text.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '.' | '_' | '/'))
        && !text.starts_with([' ', '-'])
        && !text.ends_with(' ')
        && !matches!(text.to_ascii_lowercase().as_str(), "true" | "false" | "yes" | "no" | "null" | "on" | "off");
    if plain {
        return text.to_owned();
    }
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n"))
}

/// A title as a file name: characters no system allows replaced, at most 120 bytes, never empty.
fn file_name(title: &str) -> String {
    let mut name: String = title.trim().chars().map(|c| if UNSAFE.contains(&c) || c.is_control() { '_' } else { c }).collect();
    while name.len() > 120 {
        name.pop();
    }
    let name = name.trim_end_matches(['.', ' ']).to_owned();
    if name.is_empty() { "Untitled".to_owned() } else { name }
}

/// `path` with `.md` added, made unique ignoring case among the paths already `taken`.
fn unique(path: PathBuf, taken: &mut HashSet<String>) -> PathBuf {
    let stem = path.to_string_lossy().into_owned();
    let mut chosen = format!("{stem}.md");
    let mut counter = 2;
    while !taken.insert(chosen.to_lowercase()) {
        chosen = format!("{stem} ({counter}).md");
        counter += 1;
    }
    PathBuf::from(chosen)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use kastalia_domain::{FileId, Graph, Kind, Node};

    fn add(graph: &mut Graph, node: Node) -> NodeId {
        let id = NodeId::generate();
        if let Some(parent) = node.parent {
            graph.nodes.get_mut(&parent).unwrap().children.push(id);
        }
        graph.nodes.insert(id, node);
        id
    }

    #[test]
    fn inline_markup_turns_into_markdown() {
        assert_eq!(to_markdown("*bold* and _soft_ with `x*y` and $a^2$"), "**bold** and *soft* with `x*y` and $a^2$");
        assert_eq!(to_markdown("see [[Some Page]] #rust #tag(\"Two Words\")"), "see [[Some Page]] #rust #[[Two Words]]");
        assert_eq!(to_markdown("2 \\* 3 = 6, snake_case"), "2 \\* 3 = 6, snake_case");
        assert_eq!(to_markdown("*bold _both_*"), "**bold** ***both***");
        assert_eq!(to_markdown("\\# not a heading"), "\\# not a heading");
        assert_eq!(to_markdown("```rust\nlet a = *b;\n```"), "```rust\nlet a = *b;\n```");
        assert_eq!(
            to_markdown(r#"== Plan #strike[old] #highlight[*key*] #link("https://a.b")[see _it_] H#sub[2]O #box[x]"#),
            "## Plan ~~old~~ **==key==** [see *it*](https://a.b) H<sub>2</sub>O `#box[x]`"
        );
        assert_eq!(to_markdown("+ first"), "1. first");
        assert_eq!(to_markdown("#warning(title: \"Mind\")[the *gap*]"), "> [!WARNING] Mind\n> the **gap**");
    }

    #[test]
    fn highlight_bookkeeping_is_hidden() {
        use kastalia_domain::highlight::{self, Anchor, Color};

        let mut graph = Graph::default();
        let library = add(&mut graph, Node::page("Library", None));
        let source = add(&mut graph, Node::block(library, "Private source text"));
        let anchor = Anchor {
            format: highlight::Format::Pdf,
            start: 0,
            end: 0,
            hash: "ab".repeat(32),
            page: 0,
            quads: vec![[0., 0., 20., 0., 20., 10., 0., 10.]],
            exact: "Quoted passage".into(),
            prefix: "before".into(),
            suffix: "after".into(),
        };
        let (edit, _) = highlight::add(&graph, source, "Essay.pdf", anchor, Color::Pink).unwrap();
        edit.commit_to(&mut graph).unwrap();
        let book = highlight::book_page(&graph, source).unwrap();
        let bundle = page(&graph, book, "Essay.md").unwrap();
        assert_eq!(bundle.files[0].1, "---\ntitle: Essay\n---\n\n- Quoted passage\n  color:: pink\n");
    }

    #[test]
    fn plugin_properties_hidden() {
        let mut graph = Graph::default();
        let page = add(&mut graph, Node::page("Cards", None));
        let block = add(&mut graph, Node::block(page, "question"));
        for id in [page, block] {
            graph.nodes.get_mut(&id).unwrap().properties.insert(
                "plugin/org.notes.member".into(),
                Property {
                    kind: PropertyKind::Text,
                    value: "secret".into(),
                },
            );
        }
        let bundle = self::page(&graph, page, "Cards.md").unwrap();
        for output in [&bundle.files[0].1, &crate::document::write(&graph, page).unwrap().source] {
            assert!(output.contains("question"));
            assert!(!output.contains("secret") && !output.contains("plugin"));
        }
    }

    #[test]
    fn timestamps_keep_the_call_and_mark_their_target() {
        let mut graph = Graph::default();
        let page = add(&mut graph, Node::page("Notes", None));
        let target = add(&mut graph, Node::block(page, "Recording"));
        let call = format!("#time( 00:42.5 , (({target})) )");
        add(&mut graph, Node::block(page, call.clone()));
        let bundle = self::page(&graph, page, "Notes.md").unwrap();
        let text = &bundle.files[0].1;
        assert!(text.contains(&format!("- Recording\n  id:: {target}\n")), "{text}");
        assert!(text.contains(&format!("- {call}\n")), "{text}");
    }

    #[test]
    fn block_references_keep_their_form_and_targets_carry_their_id() {
        let mut graph = Graph::default();
        let page = add(&mut graph, Node::page("Notes", None));
        let target = add(&mut graph, Node::block(page, "Decision"));
        graph.nodes.get_mut(&target).unwrap().properties.insert(label::LABEL.into(), label::set(target, "decision").value.unwrap());
        add(&mut graph, Node::block(page, format!("see {} and {}", markup::block_ref("decision"), markup::block_embed("decision"))));
        add(&mut graph, Node::block(page, format!("old {} and @decision[the call]", markup::id_ref(target))));
        add(&mut graph, Node::block(page, markup::page_embed("Other")));
        let bundle = self::page(&graph, page, "Notes.md").unwrap();
        let text = &bundle.files[0].1;
        assert!(text.contains(&format!("- Decision\n  id:: {target}\n")), "{text}");
        assert!(text.contains(&format!("- see (({target})) and {{{{embed (({target}))}}}}\n")), "{text}");
        assert!(text.contains(&format!("- old (({target})) and [the call]((({target})))\n")), "{text}");
        assert!(text.contains("- {{embed [[Other]]}}"), "{text}");
    }

    #[test]
    fn a_page_exports_as_an_outline_with_tasks_properties_and_files() {
        let mut graph = Graph::default();
        let mut page = Node::page("Plans", None);
        page.properties.insert(
            "description".into(),
            Property {
                kind: PropertyKind::Text,
                value: "What next: soon".into(),
            },
        );
        let page = add(&mut graph, page);
        let mut task = Node::block(page, "Ship *it*");
        task.properties.insert(
            STATUS.into(),
            Property {
                kind: PropertyKind::Text,
                value: "Todo".into(),
            },
        );
        task.properties.insert(
            PRIORITY.into(),
            Property {
                kind: PropertyKind::Text,
                value: "High".into(),
            },
        );
        task.properties.insert(
            SCHEDULED.into(),
            Property {
                kind: PropertyKind::Date,
                value: "2026-12-18".into(),
            },
        );
        task.properties.insert(
            "owner".into(),
            Property {
                kind: PropertyKind::Node,
                value: page.to_string(),
            },
        );
        task.files.push(File {
            id: FileId(1),
            hash: "ab".repeat(32),
            name: "My Shot.png".into(),
            mime: "image/png".into(),
            size: 3,
        });
        let task = add(&mut graph, task);
        add(&mut graph, Node::block(task, "child"));
        let bundle = super::page(&graph, page, "Plans.md").unwrap();
        assert_eq!(
            bundle.files[0].1,
            "---\ntitle: Plans\ndescription: \"What next: soon\"\n---\n\n\
             - TODO [#A] Ship **it**\n  owner:: [[Plans]]\n  ![My Shot.png](assets/My%20Shot.png)\n  SCHEDULED: <2026-12-18 Fri>\n\
             \x20 - child\n"
        );
        assert_eq!(bundle.assets, vec![(PathBuf::from("assets/My Shot.png"), "ab".repeat(32))]);
    }

    #[test]
    fn a_file_attached_to_the_page_follows_its_blocks() {
        let mut graph = Graph::default();
        let mut maps = Node::page("Maps", None);
        maps.files.push(File {
            hash: "ab".repeat(32),
            name: "map.txt".into(),
            mime: "text/plain".into(),
            ..File::default()
        });
        let page = add(&mut graph, maps);
        add(&mut graph, Node::block(page, "Sail home"));
        let bundle = super::page(&graph, page, "Maps.md").unwrap();
        assert_eq!(bundle.files[0].1, "---\ntitle: Maps\n---\n\n- Sail home\n- [map.txt](assets/map.txt)\n");
        assert_eq!(bundle.assets, vec![(PathBuf::from("assets/map.txt"), "ab".repeat(32))]);
    }

    #[test]
    fn annotated_images_link_the_original_file() {
        use kastalia_domain::file_block;

        let mut graph = Graph::default();
        let page = add(&mut graph, Node::page("Maps", None));
        let hash = "ab".repeat(32);
        let map = file_block::InlineFile::new(File {
            hash: hash.clone(),
            name: "map.png".into(),
            mime: "image/png".into(),
            ..File::default()
        });
        let mut block = Node::block(page, map.markup());
        block.content = file_block::annotate(&block, &hash, "size 4000 3000\npen red 12 100,100 200,200").unwrap();
        add(&mut graph, block);
        let bundle = super::page(&graph, page, "Maps.md").unwrap();
        assert_eq!(bundle.files[0].1, "---\ntitle: Maps\n---\n\n- ![map.png](assets/map.png)\n");
        assert_eq!(bundle.assets, vec![(PathBuf::from("assets/map.png"), hash)]);
    }

    #[test]
    fn a_document_page_exports_as_paragraphs() {
        let mut graph = Graph::default();
        let mut page = Node::page("Essay", None);
        page.properties.insert(
            kastalia_domain::layout::LAYOUT.into(),
            Property {
                kind: PropertyKind::Text,
                value: "document".into(),
            },
        );
        let page = add(&mut graph, page);
        let first = add(&mut graph, Node::block(page, "= Opening"));
        add(&mut graph, Node::block(first, "It was *late*."));
        add(&mut graph, Node::block(page, ""));
        add(&mut graph, Node::block(page, "The end."));
        let bundle = super::page(&graph, page, "Essay.md").unwrap();
        assert_eq!(bundle.files[0].1, "---\ntitle: Essay\nlayout: document\n---\n\n# Opening\n\nIt was **late**.\n\nThe end.\n");
    }

    #[test]
    fn a_graph_exports_pages_by_namespace_and_journals_by_day() {
        let mut graph = Graph::default();
        let parent = add(&mut graph, Node::page("Projects", None));
        let mut child = Node::page("Acme: West", None);
        child.properties.insert("parent".into(), kastalia_domain::namespace::parent_property(parent));
        let child = add(&mut graph, child);
        let day = add(
            &mut graph,
            Node {
                kind: Kind::Page,
                name: "Dec 18th, 2026".into(),
                journal: Some(20261218),
                ..Node::default()
            },
        );
        let bundle = folder(&graph, &[parent, child, day]).unwrap();
        let paths: Vec<_> = bundle.files.iter().map(|(path, _)| path.to_string_lossy().replace('\\', "/")).collect();
        assert_eq!(paths, ["pages/Projects.md", "pages/Projects/Acme_ West.md", "journals/2026_12_18.md"]);
    }
}
