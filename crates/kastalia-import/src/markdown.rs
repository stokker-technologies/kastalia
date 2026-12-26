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
// stand for a namespace `/`. A file named as a day, `2026_12_18` or `2026-12-18`, is that journal
// day. YAML front matter and leading `key:: value` lines are page properties; `tags` come
// over as tags, and `alias` or `aliases` as the page's aliases. Images and files a block embeds, `![…](path)` or Obsidian's `![[name]]`, are
// attached to the block when the file is in the folder.
//
// An outline folder is the same layout written in Kastalia's own markup, such as the showcase graph
// in `assets/showcase`: its block text is taken as written, with only tasks and embeds read as above.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

// Third Party Imports
use kastalia_domain::alias::ALIAS;
use kastalia_domain::edits::Entry;
use kastalia_domain::metadata::{TAGS, tag_key};
use kastalia_domain::outline::{self, TextBlock, kind_of};
use kastalia_domain::{Property, PropertyKind};

// Local Imports
use crate::error::{Error, Result};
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

/// The files of the folder being read, by lowercased file name, for embeds named without a path.
struct Files {
    root: PathBuf,
    by_name: HashMap<String, PathBuf>,
}

/// A page file's text split into its properties and body.
struct Split<'a> {
    properties: Vec<(String, String)>,
    body: &'a str,
}

/* === Implementations === */

impl Files {
    /// The file a link from `from` names, when it is in the folder: a path relative to the linking
    /// file or the folder, or a bare file name found anywhere in it.
    fn resolve(&self, from: &Path, target: &str) -> Option<PathBuf> {
        let target = percent_decode(target.trim().trim_start_matches('<').trim_end_matches('>'));
        if target.contains("://") {
            return None;
        }
        let relative = Path::new(&target);
        let candidates = [from.parent().map(|dir| dir.join(relative)), Some(self.root.join(relative))];
        for candidate in candidates.into_iter().flatten() {
            // Resolved Before the Check, So `..` Never Reaches Outside the Folder.
            if let Ok(candidate) = candidate.canonicalize()
                && candidate.is_file()
                && candidate.starts_with(&self.root)
            {
                return Some(candidate);
            }
        }
        let name = relative.file_name()?.to_string_lossy().to_lowercase();
        self.by_name.get(&name).cloned()
    }
}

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
    let mut everything = Vec::new();
    if path.is_dir() {
        walk(&root, &root, &mut everything);
    }
    let files = Files {
        by_name: everything.iter().filter_map(|file| Some((file.file_name()?.to_string_lossy().to_lowercase(), file.clone()))).collect(),
        root: root.clone(),
    };
    if notes.is_empty() {
        return Err(Error::NotMarkdown(path.to_owned()));
    }
    let mut outline = Outline::default();
    for note in notes {
        let Ok(text) = std::fs::read_to_string(&note) else {
            *outline.skipped.entry("files that are not UTF-8 text".into()).or_default() += 1;
            continue;
        };
        let relative = note.strip_prefix(&root).unwrap_or(&note).to_string_lossy().replace('\\', "/");
        outline.pages.push(page(&relative, &note, &text, &files, dialect, &mut outline.skipped));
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
    path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown"))
}

fn page(relative: &str, path: &Path, text: &str, files: &Files, dialect: Dialect, skipped: &mut BTreeMap<String, usize>) -> Page {
    let text = text.replace("\r\n", "\n");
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
    let read = match dialect {
        Dialect::Markdown => outline::parse,
        Dialect::Kastalia => outline::parse_markup,
    };
    let texts = if is_outline(split.body) { read(split.body) } else { document(split.body, read) };
    let blocks = texts
        .iter()
        .enumerate()
        .map(|(index, block)| convert(block, &format!("{relative}#{index}"), path, files, dialect, skipped))
        .collect();
    Page {
        source: relative.to_owned(),
        title,
        journal,
        properties,
        blocks,
    }
}

/// Front matter or leading `key:: value` lines, and the text after them.
fn split(text: &str) -> Split<'_> {
    let mut properties = Vec::new();
    if let Some(rest) = text.strip_prefix("---\n")
        && let Some(end) = rest.find("\n---")
    {
        let body = rest[end + 4..].trim_start_matches('\n');
        front_matter(&rest[..end], &mut properties);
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

/// Simple YAML front matter: `key: value`, `key: [a, b]` and `key:` followed by `- item` lines.
fn front_matter(yaml: &str, out: &mut Vec<(String, String)>) {
    let mut list: Option<(String, Vec<String>)> = None;
    for line in yaml.lines() {
        if let Some(item) = line.trim_start().strip_prefix("- ")
            && let Some((_, items)) = list.as_mut()
        {
            items.push(unquote(item));
            continue;
        }
        if let Some((key, items)) = list.take() {
            out.push((key, items.join(", ")));
        }
        let Some((key, value)) = line.split_once(':') else { continue };
        let key = key.trim().to_lowercase();
        let value = value.trim();
        if key.is_empty() || line.starts_with(char::is_whitespace) {
            continue;
        }
        if value.is_empty() {
            list = Some((key, Vec::new()));
        } else if let Some(inner) = value.strip_prefix('[').and_then(|inner| inner.strip_suffix(']')) {
            out.push((key, inner.split(',').map(unquote).filter(|item| !item.is_empty()).collect::<Vec<_>>().join(", ")));
        } else {
            out.push((key, unquote(value)));
        }
    }
    if let Some((key, items)) = list {
        out.push((key, items.join(", ")));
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
            open.push((level, TextBlock::new(format!("{} {heading}", "#".repeat(level)))));
            index += 1;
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
    let (text, embedded) = embeds(&block.content, path, files, skipped);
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
        markup::from_markdown(&obsidian_links(&parsed.text))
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

/// Obsidian's `[[Page|label]]` and `[[Page#Heading]]` as plain `[[Page]]` links; Kastalia links name
/// a page only.
fn obsidian_links(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("[[") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("]]") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let inner = &after[..end];
        let page = inner.split(['|', '#', '^']).next().unwrap_or(inner).trim();
        let page = if page.is_empty() { inner } else { page };
        out.push_str("[[");
        out.push_str(page);
        out.push_str("]]");
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

/// `text` without the images and files it embeds that are in the folder, and those files. Embeds of
/// pages and of files not found stay as written.
fn embeds(text: &str, path: &Path, files: &Files, skipped: &mut BTreeMap<String, usize>) -> (String, Vec<PathBuf>) {
    let mut out = String::with_capacity(text.len());
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("![") {
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        let target = if let Some(inner) = after.strip_prefix("![[") {
            inner.find("]]").map(|end| (inner[..end].split('|').next().unwrap_or_default().to_owned(), end + 5))
        } else {
            after.find("](").and_then(|middle| {
                let link = &after[middle + 2..];
                link.find(')').map(|end| (link[..end].split(" \"").next().unwrap_or_default().to_owned(), middle + 2 + end + 1))
            })
        };
        let Some((target, width)) = target else {
            out.push_str("![");
            rest = &after[2..];
            continue;
        };
        let is_file = Path::new(&target).extension().is_some_and(|extension| !extension.eq_ignore_ascii_case("md"));
        match files.resolve(path, &target).filter(|_| is_file) {
            Some(file) => {
                if !found.contains(&file) {
                    found.push(file);
                }
            }
            None => {
                if is_file && !target.contains("://") {
                    *skipped.entry("embedded files not in the folder".into()).or_default() += 1;
                }
                out.push_str(&after[..width]);
            }
        }
        rest = &after[width..];
    }
    out.push_str(rest);
    (out, found)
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

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() && bytes[index + 1].is_ascii_hexdigit() && bytes[index + 2].is_ascii_hexdigit() {
            let digit = |byte: u8| (byte as char).to_digit(16).unwrap_or_default() as u8;
            out.push(digit(bytes[index + 1]) * 16 + digit(bytes[index + 2]));
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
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
                ("= Plan".to_owned(), vec!["We go to [[Rome]].".to_owned(), "== Packing".to_owned()]),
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
    fn day_names_and_logseq_file_names_decode() {
        assert_eq!(journal_day("2026-12-18"), Some(20261218));
        assert_eq!(journal_day("2026_12_18"), Some(20261218));
        assert_eq!(journal_day("2026-13-18"), None);
        assert_eq!(file_title("a___b%3F"), "a/b?");
    }
}
