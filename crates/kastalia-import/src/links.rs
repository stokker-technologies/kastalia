/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The links and embeds of a Markdown folder's block text, before its markup is converted.
//
// Kastalia's `[[Page]]` links show the page's title, so a link written with words of its own keeps
// them beside the link: `[[Rome|the city]]`, `[the city]([[Rome]])` and `[the city](Rome.md)` all read
// `the city ([[Rome]])`. A link may name a note by its path or file name; it comes over with the title
// the note's page gets. Files a block embeds or links to are attached to the block when the folder
// holds them. Nothing in code is touched.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

// Third Party Imports
use kastalia_domain::markup::{fence, normalize};

// Local Imports

/* === Constants === */

/// What the report calls embedded files the folder does not hold.
const MISSING: &str = "embedded files not in the folder";

/* === Structs === */

/// The files and notes of the folder being read, by the names links give them.
#[derive(Default)]
pub struct Files {
    root: PathBuf,
    by_name: HashMap<String, PathBuf>,

    /// The titles pages get, normalized.
    titles: HashSet<String>,

    /// The title of the note at each path and at every end of it, `a/b/c`, `b/c` and `c`, in lower
    /// case and without the extension, with how many folders lead to the note.
    notes: HashMap<String, (usize, String)>,
}

/// One block's text being read.
struct Reader<'a> {
    files: &'a Files,

    /// The file the block is in.
    from: &'a Path,

    /// Whether links are rewritten; Kastalia's own markup keeps them as written.
    links: bool,
    found: Vec<PathBuf>,
    missing: usize,
}

/// A Markdown link or image, `[label](target)`.
struct Labelled<'a> {
    label: &'a str,
    target: &'a str,
    width: usize,
}

/* === Implementations === */

impl Files {
    pub fn new(root: &Path, files: &[PathBuf]) -> Self {
        Self {
            root: root.to_owned(),
            by_name: files.iter().filter_map(|file| Some((file.file_name()?.to_string_lossy().to_lowercase(), file.clone()))).collect(),
            ..Self::default()
        }
    }

    /// Notes that the page of the note at `relative` is titled `title`.
    pub fn title(&mut self, relative: &str, title: &str) {
        self.titles.insert(normalize(title));
        let path = without_extension(relative).to_lowercase();
        let depth = path.matches('/').count();
        let mut end = path.as_str();
        loop {
            // The Note Closest to the Folder's Root Wins a Name Several Notes Have, as in Obsidian.
            let closer = self.notes.get(end).is_none_or(|(held, _)| depth < *held);
            if closer {
                self.notes.insert(end.to_owned(), (depth, title.to_owned()));
            }
            let Some((_, rest)) = end.split_once('/') else { break };
            end = rest;
        }
    }

    /// The title of the page a link in `from` to `name` leads to: a title as it is, else the note at
    /// that path or of that file name; `None` when the folder has neither.
    fn page(&self, from: &Path, name: &str) -> Option<String> {
        if self.titles.contains(&normalize(name)) {
            return Some(name.trim().to_owned());
        }
        self.note(from, name)
    }

    /// The title of the note a link in `from` names by its path or file name.
    fn note(&self, from: &Path, name: &str) -> Option<String> {
        let name = name.trim().replace('\\', "/").to_lowercase();
        let name = without_extension(&name);
        let folder = from.parent().and_then(|dir| dir.strip_prefix(&self.root).ok()).unwrap_or(Path::new(""));
        let mut path: Vec<String> = folder.iter().map(|part| part.to_string_lossy().to_lowercase()).collect();
        for part in name.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    path.pop();
                }
                part => path.push(part.to_owned()),
            }
        }
        let plain = name.trim_start_matches("./").trim_start_matches("../").trim_start_matches('/');
        self.notes.get(&path.join("/")).or_else(|| self.notes.get(plain)).map(|(_, title)| title.clone())
    }

    /// The file a link from `from` names, when it is in the folder: a path relative to the linking
    /// file or the folder, or a bare file name found anywhere in it.
    fn resolve(&self, from: &Path, target: &str) -> Option<PathBuf> {
        let relative = Path::new(target);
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

impl Reader<'_> {
    fn read(&mut self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.find(['`', '\\', '!', '[', '#']) {
            out.push_str(&rest[..at]);
            rest = &rest[at..];
            let width = match rest.as_bytes()[0] {
                b'`' => copy(rest, code_width(rest), &mut out),
                b'\\' => copy(rest, 1 + rest[1..].chars().next().map_or(0, char::len_utf8), &mut out),
                // A Tag, `#[[Two Words]]`, Is Not a Link.
                b'#' if rest.starts_with("#[[") => copy(rest, rest.find("]]").map_or(3, |end| end + 2), &mut out),
                b'!' if rest.starts_with("![[") => self.embed(rest, &mut out),
                b'!' if rest.starts_with("![") => self.image(rest, &mut out),
                b'[' if self.links && rest.starts_with("[[") => self.link(rest, &mut out),
                b'[' if self.links => self.labelled(rest, &mut out),
                _ => copy(rest, 1, &mut out),
            };
            rest = &rest[width..];
        }
        out.push_str(rest);
        out
    }

    /// Notes the file `target` names and returns whether the folder has it.
    fn file(&mut self, target: &str) -> bool {
        if !is_file(target) {
            return false;
        }
        let Some(file) = self.files.resolve(self.from, target) else { return false };
        if !self.found.contains(&file) {
            self.found.push(file);
        }
        true
    }

    /// Obsidian's `![[photo.png|300]]` or `![[Note]]` at the start of `rest`.
    fn embed(&mut self, rest: &str, out: &mut String) -> usize {
        let Some(end) = rest.find("]]") else { return copy(rest, 3, out) };
        let width = end + 2;
        let target = rest[3..end].split('|').next().unwrap_or_default().trim_end_matches('\\');
        if self.file(target) {
            return width + attributes(&rest[width..]);
        }
        if is_file(target) {
            self.missing += 1;
        } else if self.links {
            // An Embed of a Note That Is Not a Block of Its Own Is Written as a Link by the Caller.
            return 1 + self.link(&rest[1..], out);
        }
        copy(rest, width, out)
    }

    /// A Markdown image, `![caption](path)`, at the start of `rest`.
    fn image(&mut self, rest: &str, out: &mut String) -> usize {
        let Some(image) = labelled(&rest[1..]) else { return copy(rest, 2, out) };
        let width = 1 + image.width;
        let trailing = attributes(&rest[width..]);
        let target = percent_decode(image.target);
        if is_web(image.target) {
            if !self.links {
                return copy(rest, width, out);
            }
            // Kastalia Shows Files It Holds, So a Picture on the Web Becomes a Link to It.
            out.push_str(&format!("[{}]({})", caption(image.label), image.target));
            return width + trailing;
        }
        if self.file(&target) {
            return width + trailing;
        }
        if is_file(&target) {
            self.missing += 1;
        }
        copy(rest, width, out)
    }

    /// A wiki link, `[[Page]]`, `[[Page#Heading|words]]` or `[[#Heading]]`, at the start of `rest`.
    fn link(&mut self, rest: &str, out: &mut String) -> usize {
        let Some(end) = rest.find("]]") else { return copy(rest, 2, out) };
        let (inner, width) = (&rest[2..end], end + 2);
        // Logseq's Nested Links, and Titles That Hold What Obsidian Reads as a Heading, Stay as Written.
        if inner.contains("[[") || inner.trim().is_empty() || self.files.titles.contains(&normalize(inner)) {
            return copy(rest, width, out);
        }
        let (target, label) = match inner.split_once('|') {
            // A Table Writes the Bar as `\|`.
            Some((target, label)) => (target.trim_end_matches('\\').trim(), Some(label.trim()).filter(|label| !label.is_empty())),
            None => (inner.trim(), None),
        };
        if self.file(target) {
            out.push_str(label.unwrap_or_else(|| target.rsplit('/').next().unwrap_or(target)));
            return width;
        }
        let (page, anchor) = match target.split_once(['#', '^']) {
            Some((page, anchor)) => (page.trim(), Some(anchor.trim())),
            None => (target, None),
        };
        // A Block's Id Says Nothing to a Reader; a Heading's Words Do.
        let heading = anchor.filter(|_| !target.contains('^')).map(|anchor| anchor.replace('#', " > ")).filter(|anchor| !anchor.is_empty());
        if page.is_empty() {
            out.push_str(label.or(heading.as_deref()).unwrap_or(inner));
            return width;
        }
        self.write(page, label, heading.as_deref(), out);
        width
    }

    /// A Markdown link, `[words](target)`, at the start of `rest`. One to a note becomes a page link,
    /// one to a file in the folder its words with the file attached; any other stays as written.
    fn labelled(&mut self, rest: &str, out: &mut String) -> usize {
        let Some(link) = labelled(rest) else { return copy(rest, 1, out) };
        // Logseq's `[words]([[Page]])`.
        if let Some(page) = link.target.strip_prefix("[[").and_then(|page| page.strip_suffix("]]")) {
            self.write(page, Some(link.label), None, out);
            return link.width;
        }
        // A Badge: a Picture That Links Somewhere, Which Becomes a Link With the Picture's Caption.
        if let Some(image) = link.label.trim().strip_prefix('!').and_then(labelled) {
            let held = !is_web(image.target) && self.file(&percent_decode(image.target));
            if held || is_web(image.target) {
                out.push_str(&format!("[{}]({})", caption(image.label), link.target));
                return link.width;
            }
        }
        if is_web(link.target) || link.target.starts_with('#') || link.target.starts_with("((") {
            return copy(rest, link.width, out);
        }
        let target = percent_decode(link.target);
        if self.file(&target) {
            out.push_str(link.label);
            return link.width;
        }
        let (path, heading) = target.split_once('#').map_or((target.as_str(), None), |(path, heading)| (path, Some(heading)));
        let is_note = extension(path).is_some_and(is_markdown);
        match self.files.note(self.from, path).filter(|_| is_note) {
            Some(_) => self.write(path, Some(link.label), heading.filter(|heading| !heading.is_empty()), out),
            None => return copy(rest, link.width, out),
        }
        link.width
    }

    /// Writes a link to `page`, after the words it was written with when they say more than its title.
    fn write(&self, page: &str, label: Option<&str>, heading: Option<&str>, out: &mut String) {
        let title = self.files.page(self.from, page).unwrap_or_else(|| page.trim().to_owned());
        let leaf = |title: &str| normalize(title.rsplit('/').next().unwrap_or(title));
        let label = label.filter(|label| {
            let label = normalize(label);
            label != normalize(&title) && label != normalize(page) && label != leaf(&title)
        });
        match (label, heading) {
            (Some(label), _) => out.push_str(&format!("{label} ([[{title}]])")),
            (None, Some(heading)) => out.push_str(&format!("[[{title}]] > {heading}")),
            (None, None) => out.push_str(&format!("[[{title}]]")),
        }
    }
}

/* === Public Functions === */

/// `text`, a block of the note at `from`, with its links as Kastalia writes them when `links` says so,
/// and without the files it embeds that `files` holds, which are returned beside it.
pub fn read(text: &str, from: &Path, files: &Files, links: bool, skipped: &mut BTreeMap<String, usize>) -> (String, Vec<PathBuf>) {
    if fence(text).is_some() {
        return (text.to_owned(), Vec::new());
    }
    let mut reader = Reader {
        files,
        from,
        links,
        found: Vec::new(),
        missing: 0,
    };
    // A Block That Is One Embed of a Whole Note Embeds the Page.
    let whole = text.trim().strip_prefix("![[").and_then(|inner| inner.strip_suffix("]]"));
    let page = whole.filter(|inner| links && !is_file(inner) && !inner.contains(['[', ']', '|', '#', '^']));
    let text = match page.and_then(|page| files.page(from, page)) {
        Some(title) => format!("{{{{embed [[{title}]]}}}}"),
        None => reader.read(text),
    };
    if reader.missing > 0 {
        *skipped.entry(MISSING.into()).or_default() += reader.missing;
    }
    (text, reader.found)
}

/// Whether `extension` is one Markdown files have.
pub fn is_markdown(extension: &str) -> bool {
    extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown")
}

pub fn percent_decode(text: &str) -> String {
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

/* === Private Functions === */

/// Copies the first `width` bytes of `rest` as written.
fn copy(rest: &str, width: usize, out: &mut String) -> usize {
    let width = width.min(rest.len());
    out.push_str(&rest[..width]);
    width
}

/// The width of the code span at the start of `rest`, or of its backticks when nothing closes it.
fn code_width(rest: &str) -> usize {
    let run = rest.len() - rest.trim_start_matches('`').len();
    let mut at = run;
    while let Some(found) = rest[at..].find('`') {
        let start = at + found;
        let closing = rest.len() - start - rest[start..].trim_start_matches('`').len();
        if closing == run {
            return start + run;
        }
        at = start + closing;
    }
    run
}

/// The Markdown link at the start of `text`, `[label](target "title")`, with brackets inside the label
/// and parentheses inside the target counted.
fn labelled(text: &str) -> Option<Labelled<'_>> {
    let label = balanced(text, '[', ']')?;
    let rest = &text[label..];
    let target = balanced(rest, '(', ')')?;
    let inner = rest[1..target - 1].trim();
    let inner = match inner.strip_prefix('<').and_then(|inner| inner.split_once('>')) {
        Some((inner, _)) => inner,
        None => inner.split(" \"").next().unwrap_or(inner).trim(),
    };
    Some(Labelled {
        label: &text[1..label - 1],
        target: inner,
        width: label + target,
    })
}

/// The width of the bracketed text at the start of `text`, on one line.
fn balanced(text: &str, open: char, close: char) -> Option<usize> {
    if !text.starts_with(open) {
        return None;
    }
    let mut depth = 0usize;
    let mut escaped = false;
    for (at, c) in text.char_indices() {
        match c {
            '\n' => return None,
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            c if c == open => depth += 1,
            c if c == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(at + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// The width of the size Logseq writes after an image, `{:height 200, :width 400}`.
fn attributes(rest: &str) -> usize {
    match rest.starts_with("{:") {
        true => rest.find('}').map_or(0, |end| end + 1),
        false => 0,
    }
}

/// An image's caption without the size Obsidian writes in it, `caption|300`, or a word for one without.
fn caption(label: &str) -> &str {
    let label = match label.rsplit_once('|') {
        Some((label, size)) if size.chars().all(|c| c.is_ascii_digit() || c == 'x') => label,
        _ => label,
    };
    if label.trim().is_empty() { "image" } else { label.trim() }
}

fn is_web(target: &str) -> bool {
    target.contains("://") || target.starts_with("mailto:") || target.starts_with("data:")
}

/// Whether `target` names a file that is not a note.
fn is_file(target: &str) -> bool {
    !is_web(target) && extension(target).is_some_and(|extension| !is_markdown(extension))
}

/// A file name's extension: letters and digits, so `Version 1. Notes` has none.
fn extension(target: &str) -> Option<&str> {
    let name = target.rsplit(['/', '\\']).next()?;
    let (stem, extension) = name.rsplit_once('.')?;
    (!stem.is_empty() && (1..=8).contains(&extension.len()) && extension.chars().all(|c| c.is_ascii_alphanumeric())).then_some(extension)
}

/// `path` without the extension of a Markdown file.
fn without_extension(path: &str) -> &str {
    match path.rsplit_once('.') {
        Some((stem, extension)) if is_markdown(extension) => stem,
        _ => path,
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn converts(markdown: &str, kastalia: &str) {
        let mut files = Files::new(Path::new("/vault"), &[]);
        for (path, title) in [
            ("Places/Rome.md", "Rome"),
            ("C#.md", "C#"),
            ("Work/Index.md", "Work/Index"),
            ("Home/Deep/Index.md", "Home/Deep/Index"),
            ("Trips/Plan.md", "Plan"),
        ] {
            files.title(path, title);
        }
        let mut skipped = BTreeMap::new();
        let (text, _) = read(markdown, Path::new("/vault/Trips/Plan.md"), &files, true, &mut skipped);
        assert_eq!(text, kastalia, "{markdown:?}");
    }

    #[test]
    fn a_links_own_words_stay_beside_it() {
        converts("to [[Rome|the city]] by train", "to the city ([[Rome]]) by train");
        converts("[[Rome|rome]] and [[Rome]]", "[[Rome]] and [[Rome]]");
        converts("[the city]([[Rome]])", "the city ([[Rome]])");
        converts("[the city](../Places/Rome.md) or [Rome](<../Places/Rome.md>)", "the city ([[Rome]]) or [[Rome]]");
        converts("| [[Rome\\|city]] |", "| city ([[Rome]]) |");
        converts("[[Nowhere|gone]]", "gone ([[Nowhere]])");
    }

    #[test]
    fn headings_and_block_ids_leave_the_page_link() {
        converts("[[Rome#Food#Pizza]]", "[[Rome]] > Food > Pizza");
        converts("[[Rome#Food|eat]] [[Rome#^a1b2]]", "eat ([[Rome]]) [[Rome]]");
        converts("[[#Packing]] and [[#Packing|what to pack]]", "Packing and what to pack");
        converts("[[C#]]", "[[C#]]");
    }

    #[test]
    fn a_path_leads_to_the_note_it_names() {
        converts("[[Places/Rome]]", "[[Rome]]");
        converts("[[Index]]", "[[Work/Index]]");
        converts("[[Deep/Index|deep]]", "deep ([[Home/Deep/Index]])");
        converts("![[Rome]]", "{{embed [[Rome]]}}");
        converts("see ![[Rome]]", "see [[Rome]]");
    }

    #[test]
    fn pictures_on_the_web_become_links() {
        converts("![map](https://a.b/c.png)", "[map](https://a.b/c.png)");
        converts("![](https://a.b/c.png){:height 20, :width 30}!", "[image](https://a.b/c.png)!");
        converts("[![build](https://a.b/c.svg)](https://a.b)", "[build](https://a.b)");
        converts("![a|300](https://a.b/x_(1).png)", "[a](https://a.b/x_(1).png)");
    }

    #[test]
    fn code_tags_and_other_links_stay_as_written() {
        for text in [
            "`[[Rome|city]]` and ``a ` [[Rome|b]]``",
            "```md\n![[Rome]] [[Rome|city]]\n```",
            "#[[Two Words]] and #tag",
            "[site](https://a.b/c) [there](#top) [gone](missing.md)",
            "[[a [[b]] c]] \\[[Rome|x]",
            "a [ b ! c [[",
        ] {
            converts(text, text);
        }
    }
}
