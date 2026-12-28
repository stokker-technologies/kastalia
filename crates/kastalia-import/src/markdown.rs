/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Reads folders of Markdown files: Logseq's file graphs (`pages/`, `journals/`, `assets/`) and
// Obsidian vaults, and any folder of notes. Every `.md` file is a page; hidden folders and Logseq's
// own `logseq/` folder are passed over.
//
// A file written as an outline, every top-level line a `- ` bullet as Logseq writes them, keeps its
// shape. Any other file is read as a document: each heading becomes a block holding what follows it
// up to the next heading of its level or above, each paragraph, quote or table a block, each list an
// outline and each fenced code block one block.
//
// A page is titled by its `title` property, else by its file name, where Logseq's `___` and `%2F`
// stand for a namespace `/`. Notes in different folders that would share a title are titled by their
// folder too, `Work/Index`, so they stay pages of their own. A file named as a day, `2026_12_18` or
// `2026-12-18`, is that journal day. YAML front matter and leading `key:: value` lines are page properties; `tags` come
// over as tags, and `alias` or `aliases` as the page's aliases. Links and the files blocks embed are read
// in `links`. Obsidian's `> [!tip]` and Logseq's `#+BEGIN_TIP` blocks become callouts. Files that are not
// notes and that no block names are counted as skipped, so nothing is left behind unsaid.
//
// An outline folder is the same layout written in Kastalia's own markup, such as the showcase graph
// in `assets/showcase`: its block text is taken as written, with only tasks and embeds read as above.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

// Third Party Imports
use kastalia_domain::alias::ALIAS;
use kastalia_domain::edits::Entry;
use kastalia_domain::markup::normalize;
use kastalia_domain::metadata::{TAGS, tag_key};
use kastalia_domain::outline::{self, TextBlock, kind_of};
use kastalia_domain::{Property, PropertyKind};

// Local Imports
use crate::error::{Error, Result};
use crate::links::{self, Files, percent_decode};
use crate::outline::{Block, Outline, Page};
use crate::{markup, task};

/* === Constants === */

/// The origin imported ids derive from.
pub const ORIGIN: &str = "markdown";

/// The origin ids imported from an outline folder derive from.
pub const OUTLINE_ORIGIN: &str = "outline";

/// Logseq's folder of its own settings and backups, which holds no pages.
const LOGSEQ: &str = "logseq";

/// Block properties Logseq writes for its own bookkeeping, which carry nothing over.
const BOOKKEEPING: &[&str] = &["id", "heading", "logseq.order-list-type"];

/* === Enums === */

/// The inline markup a folder's block text is written in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dialect {
    /// Markdown as Logseq and Obsidian write it, converted to Kastalia markup.
    #[default]
    Markdown,

    /// Kastalia's own markup, taken as written.
    Kastalia,
}

/* === Structs === */

/// A note being read: its file, and what its page is called and holds.
struct Note {
    /// The path in the folder, with `/` between its parts.
    relative: String,
    path: PathBuf,
    title: String,
    journal: Option<u32>,
    properties: Vec<Entry>,
    body: String,
}

/// A page file's text split into its properties and body.
struct Split<'a> {
    properties: Vec<(String, String)>,
    body: &'a str,
}

/* === Implementations === */

/* === Public Functions === */

/// Reads the Markdown folder at `path`, or the one Markdown file it names.
pub fn read(path: &Path) -> Result<Outline> {
    read_as(path, Dialect::Markdown)
}

/// Reads the folder or file at `path` with its block text written in `dialect`.
pub fn read_as(path: &Path, dialect: Dialect) -> Result<Outline> {
    let path = &path.canonicalize().map_err(|_| Error::NotMarkdown(path.to_owned()))?;
    let (root, notes) = if path.is_file() {
        (path.parent().map(Path::to_path_buf).unwrap_or_default(), vec![path.to_owned()])
    } else if path.is_dir() {
        let mut all = Vec::new();
        walk(path, path, &mut all);
        (path.to_owned(), all.into_iter().filter(|file| is_markdown(file)).collect())
    } else {
        return Err(Error::NotMarkdown(path.to_owned()));
    };
    if notes.is_empty() {
        return Err(Error::NotMarkdown(path.to_owned()));
    }
    let mut everything = Vec::new();
    if path.is_dir() {
        walk(&root, &root, &mut everything);
    }
    let mut files = Files::new(&root, &everything);
    let mut outline = Outline::default();
    let mut read = Vec::with_capacity(notes.len());
    for path in notes {
        let Ok(text) = std::fs::read_to_string(&path) else {
            *outline.skipped.entry("files that are not UTF-8 text".into()).or_default() += 1;
            continue;
        };
        let relative = path.strip_prefix(&root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        read.push(note(relative, path, &text));
    }
    if dialect == Dialect::Markdown {
        tell_apart(&mut read);
    }
    // Every Title Is Known Before a Link Is Read, So a Link Finds a Note Whatever File Comes First.
    for note in &read {
        files.title(&note.relative, &note.title);
    }
    outline.pages = read.into_iter().map(|note| page(note, &files, dialect, &mut outline.skipped)).collect();
    if dialect == Dialect::Markdown {
        left_behind(&everything, &outline.pages, &mut outline.skipped);
    }
    outline.pages.sort_by(|left, right| (left.journal, &left.title).cmp(&(right.journal, &right.title)));
    Ok(outline)
}

/* === Private Functions === */

/// Every file under `dir`, leaving out hidden folders and Logseq's own folder at the root.
fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = entries.filter_map(|entry| entry.ok().map(|entry| entry.path())).collect();
    entries.sort();
    for entry in entries {
        let name = entry.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        if name.starts_with('.') {
            continue;
        }
        if entry.is_dir() {
            if dir == root && name == LOGSEQ {
                continue;
            }
            walk(root, &entry, out);
        } else if entry.is_file() {
            out.push(entry);
        }
    }
}

fn is_markdown(path: &Path) -> bool {
    path.extension().is_some_and(|extension| links::is_markdown(&extension.to_string_lossy()))
}

/// Reads what the page of the note at `path` is called and holds; its links wait for every title.
fn note(relative: String, path: PathBuf, text: &str) -> Note {
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let split = split(&text);
    let stem = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
    let journal = journal_day(&stem);
    let mut title = journal.and_then(crate::logseq::database::journal_title).unwrap_or_else(|| file_title(&stem));
    let mut properties = Vec::new();
    for (key, value) in split.properties {
        match key.as_str() {
            "title" if journal.is_none() && !value.trim().is_empty() => title = value.trim().trim_matches('"').to_owned(),
            "title" => {}
            _ => properties.extend(entries(&key, &value)),
        }
    }
    Note {
        body: split.body.to_owned(),
        relative,
        path,
        title,
        journal,
        properties,
    }
}

/// Titles notes in different folders that share a title by their folder as well, such as `Work/Index`
/// and `Home/Index`, which would otherwise become one page. One at the root keeps its title.
fn tell_apart(notes: &mut [Note]) {
    let mut count: HashMap<String, usize> = HashMap::new();
    for note in notes.iter().filter(|note| note.journal.is_none()) {
        *count.entry(normalize(&note.title)).or_default() += 1;
    }
    for note in notes.iter_mut().filter(|note| note.journal.is_none()) {
        if count.get(&normalize(&note.title)).is_some_and(|count| *count > 1)
            && let Some((folder, _)) = note.relative.rsplit_once('/')
        {
            note.title = format!("{folder}/{}", note.title);
        }
    }
}

/// Counts the files of the folder that are not notes and that no block names, by their extension.
fn left_behind(everything: &[PathBuf], pages: &[Page], skipped: &mut BTreeMap<String, usize>) {
    fn note<'a>(blocks: &'a [Block], out: &mut HashSet<&'a Path>) {
        for block in blocks {
            out.extend(block.files.iter().map(PathBuf::as_path));
            note(&block.children, out);
        }
    }
    let mut named = HashSet::new();
    pages.iter().for_each(|page| note(&page.blocks, &mut named));
    for file in everything.iter().filter(|file| !is_markdown(file) && !named.contains(file.as_path())) {
        let kind = match file.extension() {
            Some(extension) => format!(".{} files no note names", extension.to_string_lossy().to_lowercase()),
            None => "files without an extension".to_owned(),
        };
        *skipped.entry(kind).or_default() += 1;
    }
}

fn page(note: Note, files: &Files, dialect: Dialect, skipped: &mut BTreeMap<String, usize>) -> Page {
    let read = match dialect {
        Dialect::Markdown => outline::parse,
        Dialect::Kastalia => outline::parse_markup,
    };
    let texts = if is_outline(&note.body) { read(&note.body) } else { document(&note.body, read) };
    let blocks = texts
        .iter()
        .enumerate()
        .map(|(index, block)| convert(block, &format!("{}#{index}", note.relative), &note.path, files, dialect, skipped))
        .collect();
    Page {
        source: note.relative,
        title: note.title,
        journal: note.journal,
        properties: note.properties,
        blocks,
    }
}

/// Front matter or leading `key:: value` lines, and the text after them.
fn split(text: &str) -> Split<'_> {
    let mut properties = Vec::new();
    if let Some((yaml, body)) = text.strip_prefix("---\n").and_then(fenced_yaml) {
        front_matter(yaml, &mut properties);
        return Split { properties, body };
    }
    let mut body = text;
    loop {
        let (line, rest) = body.split_once('\n').unwrap_or((body, ""));
        let Some((key, value)) = line.split_once(":: ").or_else(|| line.strip_suffix("::").map(|key| (key, ""))) else { break };
        if key.is_empty() || key.contains(char::is_whitespace) {
            break;
        }
        properties.push((key.to_lowercase(), value.trim().to_owned()));
        body = rest;
    }
    Split { properties, body }
}

/// The front matter up to a `---` line of its own and the text after it. A note that merely opens with a
/// rule has other text there, which is the note's own.
fn fenced_yaml(text: &str) -> Option<(&str, &str)> {
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let end = at + line.len();
        let line = line.trim_end();
        if line == "---" {
            return Some((&text[..at], text[end..].trim_start_matches('\n')));
        }
        let is_yaml = line.is_empty()
            || line.starts_with([' ', '\t', '#'])
            || line == "-"
            || line.starts_with("- ")
            || line.ends_with(':')
            || line.contains(": ");
        if !is_yaml {
            return None;
        }
        at = end;
    }
    None
}

/// Simple YAML front matter: `key: value`, `key: [a, b]`, `key:` followed by `- item` lines, and `key:`
/// followed by indented lines, such as a long text or a nested map, kept as they are written.
fn front_matter(yaml: &str, out: &mut Vec<(String, String)>) {
    // The Key Whose Value Follows on Lines of Their Own, Those Lines, and What Joins Them.
    let mut list: Option<(String, Vec<String>, &str)> = None;
    for line in yaml.lines() {
        if let Some(item) = line.trim_start().strip_prefix("- ")
            && let Some((_, items, _)) = list.as_mut()
        {
            items.push(unquote(item));
            continue;
        }
        if line.starts_with(char::is_whitespace)
            && !line.trim().is_empty()
            && let Some((_, items, _)) = list.as_mut()
        {
            items.push(line.trim().to_owned());
            continue;
        }
        if let Some((key, items, joint)) = list.take() {
            out.push((key, items.join(joint)));
        }
        let Some((key, value)) = line.split_once(':') else { continue };
        let key = key.trim().to_lowercase();
        let value = value.trim();
        if key.is_empty() || line.starts_with(char::is_whitespace) {
            continue;
        }
        if value.is_empty() {
            list = Some((key, Vec::new(), ", "));
        } else if matches!(value, "|" | ">" | "|-" | ">-" | "|+" | ">+") {
            list = Some((key, Vec::new(), " "));
        } else if let Some(inner) = value.strip_prefix('[').and_then(|inner| inner.strip_suffix(']')) {
            out.push((key, inner.split(',').map(unquote).filter(|item| !item.is_empty()).collect::<Vec<_>>().join(", ")));
        } else {
            out.push((key, unquote(value)));
        }
    }
    if let Some((key, items, joint)) = list {
        out.push((key, items.join(joint)));
    }
}

fn unquote(text: &str) -> String {
    let text = text.trim();
    let inner = text
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .or_else(|| text.strip_prefix('\'').and_then(|inner| inner.strip_suffix('\'')));
    match inner {
        Some(inner) => inner.replace("\\\"", "\"").replace("\\\\", "\\"),
        None => text.to_owned(),
    }
}

/// A page or block property as typed entries: tags become one `tags/<tag>` member each.
fn entries(key: &str, value: &str) -> Vec<Entry> {
    let key = key.trim().to_lowercase();
    if key.is_empty() || value.trim().is_empty() {
        return Vec::new();
    }
    if key == TAGS {
        return value
            .split(',')
            .map(|tag| tag.trim().trim_start_matches('#').trim_start_matches("[[").trim_end_matches("]]").trim())
            .filter(|tag| !tag.is_empty())
            .map(|tag| Entry {
                key: format!("{TAGS}/{}", tag_key(tag)),
                value: Property {
                    kind: PropertyKind::Text,
                    value: tag.to_owned(),
                },
            })
            .collect();
    }
    // Logseq's `alias::` and Obsidian's `aliases` Are One Alias List.
    if key == ALIAS || key == "aliases" {
        return vec![Entry {
            key: ALIAS.into(),
            value: Property {
                kind: PropertyKind::Text,
                value: kastalia_domain::alias::parse(value).join(", "),
            },
        }];
    }
    vec![Entry {
        key,
        value: Property {
            kind: kind_of(value.trim()),
            value: value.trim().to_owned(),
        },
    }]
}

/// Whether `body` is a Logseq outline: every top-level line outside a fence is a `- ` bullet.
fn is_outline(body: &str) -> bool {
    let mut fenced = false;
    let mut bullets = 0;
    for line in body.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced || line.trim().is_empty() || line.starts_with([' ', '\t']) {
            continue;
        }
        if line.starts_with("- ") || line == "-" {
            bullets += 1;
        } else {
            return false;
        }
    }
    bullets > 0
}

/// A Markdown document as blocks: headings hold what follows them, paragraphs, quotes and tables are
/// blocks, lists are outlines that `read` reads and fenced code is one block.
fn document(body: &str, read: fn(&str) -> Vec<TextBlock>) -> Vec<TextBlock> {
    // The Open Headings, Outermost First, by Level.
    let mut open: Vec<(usize, TextBlock)> = Vec::new();
    let mut roots: Vec<TextBlock> = Vec::new();
    let place = |block: TextBlock, open: &mut Vec<(usize, TextBlock)>, roots: &mut Vec<TextBlock>| match open.last_mut() {
        Some((_, heading)) => heading.children.push(block),
        None => roots.push(block),
    };
    let close_to = |level: usize, open: &mut Vec<(usize, TextBlock)>, roots: &mut Vec<TextBlock>| {
        while open.last().is_some_and(|(open_level, _)| *open_level >= level) {
            let (_, heading) = open.pop().unwrap_or_default();
            match open.last_mut() {
                Some((_, parent)) => parent.children.push(heading),
                None => roots.push(heading),
            }
        }
    };
    let lines: Vec<&str> = body.lines().collect();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            index += 1;
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let fence = &trimmed[..3];
            let mut end = index + 1;
            while end < lines.len() && !lines[end].trim().starts_with(fence) {
                end += 1;
            }
            let mut text: Vec<&str> = lines[index..end.min(lines.len())].iter().map(|line| line.trim_end()).collect();
            text[0] = text[0].trim_start();
            let mut content = format!("```{}", text[0][3..].trim());
            for line in &text[1..] {
                content.push('\n');
                content.push_str(line);
            }
            content.push_str("\n```");
            place(TextBlock::new(content), &mut open, &mut roots);
            index = end + 1;
            continue;
        }
        if let Some((level, heading)) = heading(trimmed) {
            close_to(level, &mut open, &mut roots);
            let mut block = TextBlock::new(format!("{} {heading}", "#".repeat(level)));
            index += 1;
            // Logseq Writes a Heading's Properties on the Lines Right Below It.
            while let Some((key, value)) = lines.get(index).and_then(|line| outline::property(line.trim())) {
                block.properties.push((key.to_owned(), value.to_owned()));
                index += 1;
            }
            open.push((level, block));
            continue;
        }
        if list_item(line) {
            let start = index;
            index += 1;
            while index < lines.len() {
                let next = lines[index];
                if next.trim().is_empty() {
                    let continues = lines.get(index + 1).is_some_and(|after| list_item(after) || after.starts_with([' ', '\t']));
                    if !continues {
                        break;
                    }
                } else if !list_item(next) && !next.starts_with([' ', '\t']) {
                    break;
                }
                index += 1;
            }
            let text: Vec<String> = lines[start..index].iter().map(|line| checkbox(line)).collect();
            for block in read(&text.join("\n")) {
                place(block, &mut open, &mut roots);
            }
            continue;
        }
        // A Paragraph, Quote or Table Runs to the Next Blank Line, Heading, List or Fence.
        let start = index;
        while index < lines.len() {
            let next = lines[index].trim();
            if next.is_empty() || (index > start && (heading(next).is_some() || list_item(lines[index]) || next.starts_with("```"))) {
                break;
            }
            index += 1;
        }
        let paragraph: Vec<&str> = lines[start..index].iter().map(|line| line.trim_end()).collect();
        place(TextBlock::new(paragraph.join("\n")), &mut open, &mut roots);
    }
    close_to(0, &mut open, &mut roots);
    roots
}

/// A `#`-to-`######` heading's level and text.
fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.len() - line.trim_start_matches('#').len();
    let rest = &line[level..];
    ((1..=6).contains(&level) && rest.starts_with(' ')).then(|| (level, rest.trim().trim_end_matches('#').trim()))
}

fn list_item(line: &str) -> bool {
    let trimmed = line.trim_start();
    if ["- ", "* ", "+ "].iter().any(|marker| trimmed.starts_with(marker)) || matches!(trimmed, "-" | "*" | "+") {
        return true;
    }
    let digits = trimmed.len() - trimmed.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    digits > 0 && (trimmed[digits..].starts_with(". ") || trimmed[digits..].starts_with(") "))
}

/// A Markdown task list item as Logseq's task marker: `- [ ] x` as `- TODO x`, `- [x] x` as `- DONE x`.
fn checkbox(line: &str) -> String {
    let indent = line.len() - line.trim_start().len();
    let trimmed = &line[indent..];
    for marker in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(marker) {
            let replaced = if let Some(rest) = rest.strip_prefix("[ ] ") {
                format!("TODO {rest}")
            } else if let Some(rest) = rest.strip_prefix("[x] ").or_else(|| rest.strip_prefix("[X] ")) {
                format!("DONE {rest}")
            } else {
                return line.to_owned();
            };
            return format!("{}{marker}{replaced}", &line[..indent]);
        }
    }
    line.to_owned()
}

/// A read block as an imported one: task syntax, markup, links and embeds converted.
fn convert(block: &TextBlock, source: &str, path: &Path, files: &Files, dialect: Dialect, skipped: &mut BTreeMap<String, usize>) -> Block {
    let source =
        block.properties.iter().find(|(key, _)| key == "id").map_or_else(|| source.to_owned(), |(_, id)| format!("id/{}", id.trim()));
    let (text, embedded) = links::read(&block.content, path, files, dialect == Dialect::Markdown, skipped);
    // A Numbered Item's Task Marker Follows Its `+`, Which Kastalia's Own Markup Keeps in the Text.
    let (item, text) = match text.strip_prefix("+ ") {
        Some(rest) if dialect == Dialect::Kastalia => ("+ ", rest),
        _ => ("", text.as_str()),
    };
    let parsed = task::from_markdown(text, &source);
    let mut properties = parsed.properties;
    for (key, value) in &block.properties {
        if !BOOKKEEPING.contains(&key.as_str()) {
            properties.extend(entries(key, value));
        }
    }
    let mut content = if dialect == Dialect::Kastalia || markup_fenced(&parsed.text) {
        format!("{item}{}", parsed.text)
    } else {
        callout(&parsed.text).unwrap_or_else(|| markup::from_markdown(&parsed.text))
    };
    // Logseq Writes a Heading or Numbered Item as a Property; Kastalia as Typst Block Markup.
    let property = |name: &str| block.properties.iter().find(|(key, _)| key == name).map(|(_, value)| value.trim());
    if !markup_fenced(&content) && kastalia_domain::markup::prefix(&content).is_none() {
        let level = property("heading").and_then(|value| if value == "true" { Some(2) } else { value.parse::<usize>().ok() });
        if let Some(level) = level.filter(|level| (1..=6).contains(level)) {
            content = format!("{} {}", "=".repeat(level), content.trim_start());
        } else if property("logseq.order-list-type") == Some("number") {
            content = format!("+ {}", content.trim_start());
        }
    }
    Block {
        children: block
            .children
            .iter()
            .enumerate()
            .map(|(index, child)| convert(child, &format!("{source}.{index}"), path, files, dialect, skipped))
            .collect(),
        source,
        content: content.trim().to_owned(),
        collapsed: block.collapsed,
        properties,
        files: embedded,
    }
}

fn markup_fenced(text: &str) -> bool {
    kastalia_domain::markup::fence(text).is_some()
}

/// Obsidian's `> [!tip] Title` quote or Logseq's `#+BEGIN_TIP` block as Kastalia writes it: a callout, a
/// quote or a fence. `None` for any other text, and for a callout that holds a code block, which one
/// block of Kastalia cannot.
fn callout(text: &str) -> Option<String> {
    let mut lines = text.trim().lines();
    let first = lines.next()?.trim();
    let mut body: Vec<&str> = lines.collect();
    let (name, title) = if let Some(rest) = first.strip_prefix('>').and_then(|rest| rest.trim_start().strip_prefix("[!")) {
        let (name, title) = rest.split_once(']')?;
        for line in &mut body {
            let inner = line.trim_start().strip_prefix('>')?;
            *line = inner.strip_prefix(' ').unwrap_or(inner);
        }
        (name.split('|').next()?.trim().to_lowercase(), title.trim_start_matches(['+', '-']).trim())
    } else {
        let start = "#+begin_";
        let name = first.get(..start.len()).filter(|head| head.eq_ignore_ascii_case(start)).map(|_| &first[start.len()..])?;
        let end = body.pop()?.trim().to_lowercase();
        let (name, rest) = name.split_once(char::is_whitespace).unwrap_or((name, ""));
        let name = name.to_lowercase();
        if end != format!("#+end_{name}") {
            return None;
        }
        if matches!(name.as_str(), "src" | "example") {
            return Some(format!("```{}\n{}\n```", rest.split_whitespace().next().unwrap_or_default(), body.join("\n")));
        }
        (name, "")
    };
    let body = body.join("\n");
    if body.contains("```") {
        return None;
    }
    let function = match name.as_str() {
        "note" => "note",
        "info" | "abstract" | "summary" | "tldr" | "todo" => "info",
        "tip" | "hint" | "important" => "tip",
        "success" | "check" | "done" => "success",
        "question" | "help" | "faq" => "question",
        "warning" | "caution" | "attention" => "warning",
        "failure" | "fail" | "missing" | "danger" | "error" | "bug" => "danger",
        "example" => "example",
        "quote" | "cite" if title.is_empty() => "quote",
        // Obsidian Draws a Type It Does Not Know as a Note; Logseq's Other Blocks Stay as Written.
        _ if first.starts_with('>') => "note",
        _ => return None,
    };
    // A Callout of a Title Alone Says It in the Panel's Body.
    let (title, body) = if body.trim().is_empty() { ("", title) } else { (title, body.as_str()) };
    let title = if title.is_empty() {
        String::new()
    } else {
        format!("(title: {:?})", kastalia_domain::markup::plain(&markup::from_markdown(title)))
    };
    let call = format!("#{function}{title}[{}]", markup::inside(body.trim()));
    kastalia_domain::markup::call(&call, 0).filter(|read| read.end == call.len()).is_some().then_some(call)
}

/// The `YYYYMMDD` day a file stem such as `2026_12_18` or `2026-12-18` names.
fn journal_day(stem: &str) -> Option<u32> {
    let parts: Vec<&str> = stem.split(['_', '-']).collect();
    let [year, month, day] = parts.as_slice() else { return None };
    if year.len() != 4 || month.len() != 2 || day.len() != 2 {
        return None;
    }
    let (year, month, day): (u32, u32, u32) = (year.parse().ok()?, month.parse().ok()?, day.parse().ok()?);
    ((1..=12).contains(&month) && (1..=31).contains(&day)).then_some(year * 10_000 + month * 100 + day)
}

/// A page title from a file stem, decoding Logseq's namespace separators.
fn file_title(stem: &str) -> String {
    percent_decode(&stem.replace("___", "/")).trim().to_owned()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        dir
    }

    #[test]
    fn a_logseq_folder_keeps_its_outlines_tasks_and_namespaces() {
        let dir = folder(&[
            (
                "pages/Projects___Acme.md",
                "type:: client\ntags:: work, [[Big Ones]]\n\n- TODO [#A] Call **them**\n  id:: 6500\n  SCHEDULED: <2026-12-18 Fri>\n\t- child ![shot](../assets/shot.png)\n",
            ),
            ("journals/2026_12_18.md", "- went to [[Projects/Acme]]\n"),
            ("assets/shot.png", "png"),
            ("logseq/config.edn", "{}"),
            ("logseq/bak/pages/old.md", "- old"),
        ]);
        let outline = read(dir.path()).unwrap();
        let titles: Vec<_> = outline.pages.iter().map(|page| (page.title.as_str(), page.journal)).collect();
        assert_eq!(titles, [("Projects/Acme", None), ("Dec 18th, 2026", Some(20261218))]);
        let acme = &outline.pages[0];
        let keys: Vec<_> = acme.properties.iter().map(|entry| entry.key.as_str()).collect();
        assert_eq!(keys, ["type", "tags/work", "tags/big ones"]);
        let task = &acme.blocks[0];
        assert_eq!(task.content, "Call *them*");
        assert_eq!(task.source, "id/6500");
        let keys: Vec<_> = task.properties.iter().map(|entry| (entry.key.as_str(), entry.value.value.as_str())).collect();
        assert_eq!(keys, [("scheduled", "2026-12-18"), ("status", "todo"), ("priority", "high")]);
        assert_eq!(task.children[0].content, "child");
        assert_eq!(task.children[0].files, [dir.path().canonicalize().unwrap().join("assets/shot.png")]);
    }

    #[test]
    fn an_obsidian_note_nests_under_its_headings() {
        let dir = folder(&[
            (
                "Notes/Trip.md",
                "---\ntags:\n  - travel\naliases: [Holiday]\n---\n# Plan\nWe go to [[Rome|the city]].\n\n## Packing\n- [ ] passport\n- [x] tickets\n  - printed\n\n```sh\necho hi\n```\n# Later\n![[photo.jpg]]\n",
            ),
            ("Attachments/photo.jpg", "jpg"),
            (".obsidian/app.json", "{}"),
        ]);
        let outline = read(dir.path()).unwrap();
        assert_eq!(outline.pages.len(), 1);
        let page = &outline.pages[0];
        assert_eq!(page.title, "Trip");
        let keys: Vec<_> = page.properties.iter().map(|entry| entry.key.as_str()).collect();
        assert_eq!(keys, ["tags/travel", "alias"]);
        let shape: Vec<(String, Vec<String>)> = page
            .blocks
            .iter()
            .map(|block| (block.content.clone(), block.children.iter().map(|child| child.content.clone()).collect()))
            .collect();
        assert_eq!(
            shape,
            [
                ("= Plan".to_owned(), vec!["We go to the city ([[Rome]]).".to_owned(), "== Packing".to_owned()]),
                ("= Later".to_owned(), vec![String::new()]),
            ]
        );
        let packing = &page.blocks[0].children[1];
        let packing: Vec<_> =
            packing.children.iter().map(|block| (block.content.as_str(), block.properties.len(), block.children.len())).collect();
        assert_eq!(packing, [("passport", 1, 0), ("tickets", 1, 1), ("```sh\necho hi\n```", 0, 0)]);
        assert_eq!(page.blocks[1].children[0].files, [dir.path().canonicalize().unwrap().join("Attachments/photo.jpg")]);
    }

    #[test]
    fn notes_that_share_a_name_stay_apart_and_links_find_them() {
        let dir = folder(&[
            ("Home/Index.md", "home\n\n[[Work/Index]] and [[Index|this]]\n"),
            ("Work/Index.md", "work\n"),
            ("Start.md", "- [[Home/Index]]\n"),
        ]);
        let outline = read(dir.path()).unwrap();
        let titles: Vec<_> = outline.pages.iter().map(|page| page.title.as_str()).collect();
        assert_eq!(titles, ["Home/Index", "Start", "Work/Index"]);
        assert_eq!(outline.pages[0].blocks[1].content, "[[Work/Index]] and this ([[Home/Index]])");
        assert_eq!(outline.pages[1].blocks[0].content, "[[Home/Index]]");
    }

    #[test]
    fn linked_files_come_along_and_others_are_counted() {
        let dir = folder(&[
            ("Note.md", "Read [the paper](files/paper.pdf) and [[scan.pdf]].\n\n`![x](files/code.png)`\n"),
            ("files/paper.pdf", "pdf"),
            ("files/scan.pdf", "pdf"),
            ("files/code.png", "png"),
            ("old.org", "* Old"),
        ]);
        let outline = read(dir.path()).unwrap();
        let blocks = &outline.pages[0].blocks;
        assert_eq!(blocks[0].content, "Read the paper and scan.pdf.");
        assert_eq!(blocks[0].files.len(), 2);
        assert_eq!((blocks[1].content.as_str(), blocks[1].files.len()), ("`![x](files/code.png)`", 0));
        let skipped: Vec<_> = outline.skipped.iter().map(|(kind, count)| (kind.as_str(), *count)).collect();
        assert_eq!(skipped, [(".org files no note names", 1), (".png files no note names", 1)]);
    }

    #[test]
    fn front_matter_is_read_whole_and_a_rule_is_not_front_matter() {
        let (yaml, body) = ("description: >\n  Two\n  lines\nauthor:\n  name: Ada\n", "\ntext\n");
        let text = format!("---\n{yaml}---\n{body}");
        let read = split(&text);
        assert_eq!(read.body, "text\n");
        assert_eq!(read.properties, [("description".into(), "Two lines".into()), ("author".into(), "name: Ada".into())]);
        for text in ["---\nA thought.\n---\nAnother.\n", "---\nkey: value\n"] {
            assert_eq!(split(text).body, text);
        }
        assert_eq!(split("---\n---\nText\n---\nmore").body, "Text\n---\nmore");
    }

    #[test]
    fn callouts_and_org_blocks_become_kastalias() {
        let reads = |text: &str, kastalia: &str| assert_eq!(callout(text).as_deref(), Some(kastalia), "{text:?}");
        reads("> [!info] Read *this*\n> First [one]\n> **two**]", "#info(title: \"Read this\")[First \\[one\\]\n*two*\\]]");
        reads("> [!tip]- Only a title", "#tip[Only a title]");
        reads("> [!custom]\n> text", "#note[text]");
        reads("#+BEGIN_NOTE\nNot yet.\n#+END_NOTE", "#note[Not yet.]");
        reads("#+BEGIN_SRC rust\nlet a = b[0];\n#+END_SRC", "```rust\nlet a = b[0];\n```");
        for text in ["> a quote", "> [!info]\n> ```\n> x\n> ```", "#+BEGIN_CENTER\nx\n#+END_CENTER", "text"] {
            assert_eq!(callout(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_logseq_headings_properties_are_its_own() {
        let blocks = document("### Syntax\nid:: 60a7\nkind:: guide\n\t- child\n", outline::parse);
        assert_eq!(blocks[0].properties, [("id".into(), "60a7".into()), ("kind".into(), "guide".into())]);
        assert_eq!(blocks[0].children[0].content, "child");
    }

    #[test]
    fn day_names_and_logseq_file_names_decode() {
        assert_eq!(journal_day("2026-12-18"), Some(20261218));
        assert_eq!(journal_day("2026_12_18"), Some(20261218));
        assert_eq!(journal_day("2026-13-18"), None);
        assert_eq!(file_title("a___b%3F"), "a/b?");
    }
}
