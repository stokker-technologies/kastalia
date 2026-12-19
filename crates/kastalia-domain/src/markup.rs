/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Inline markup in block text, in Typst style: `*strong*`, `_emph_`, `` `raw` `` and `$math$`, plus
// the graph's own references, `[[Page]]` links and `#tag` / `#[[Multi Word]]` tags.
//
// Typst uses `#` to enter code mode. Block text is notes, not a Typst document, and tags are how an
// outliner files them, so `#` followed by a word is a tag here and code mode is not supported. A
// backslash escapes any marker, so `\#` writes a literal hash and `\*` a literal star. Raw and math
// spans are atomic: nothing inside them is markup or a reference.
//
// A block whose text opens with three backticks is a fenced raw block, as Typst writes them: the
// rest of the first line names its language, and the lines up to a closing fence are its body,
// read as raw text. A `d2` block is drawn as a diagram, any other as code.
//
// A web address written out, `https://…` or `http://…` after a space or an opening bracket, is a
// link to it, up to the next space; punctuation that ends a sentence is left out of it.
//
// `((id))` references one block by its id and shows that block's text, as Logseq writes it.
// `{{embed ((id))}}` embeds the block with its children, and `{{embed [[Page]]}}` a whole page; the
// braces are markers, so the reference inside reads like any other and a page embed is a link.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::ops::Range;

// Third Party Imports

// Local Imports
use crate::graph::NodeId;

/* === Constants === */

/// Characters a backslash makes literal.
const ESCAPABLE: &[char] = &['\\', '*', '_', '`', '$', '#', '['];

/// What opens an embed; `}}` closes it.
const EMBED: &str = "{{embed ";

/// The length of a block id in its hyphenated form.
const ID_LEN: usize = 36;

/// Characters that end a bare `#tag`.
const TAG_END: &[char] = &[',', '.', ';', ':', '!', '?', '(', ')', '[', ']', '*', '`', '$', '"', '\''];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// How a run of text is styled. Strong and emphasis nest; raw and math stand alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub strong: bool,
    pub emph: bool,
    pub raw: bool,
    pub math: bool,
}

/// One displayed run of a block: its text with markers removed, its style and its source bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inline {
    pub text: String,
    pub style: Style,
    pub kind: InlineKind,

    /// The bytes of the source text this run was read from, markers included.
    pub source: Range<usize>,
}

/// One reference found in block text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    /// The referenced page title, as written.
    pub title: String,

    /// The byte range of the whole reference, brackets and hash included.
    pub span: Range<usize>,

    pub kind: ReferenceKind,
}

/// A block written as a fenced raw block: ```` ```lang ```` on the first line, the body, and a
/// closing ```` ``` ```` on the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fence<'a> {
    /// The language after the opening fence, trimmed; empty when none is named.
    pub language: &'a str,

    /// The lines between the fences, without the newline before the closing fence.
    pub body: &'a str,

    /// Whether the closing fence is written yet; while typing a block it often is not.
    pub closed: bool,
}

/// One block reference found in block text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockRef {
    /// The referenced block.
    pub id: NodeId,

    /// The byte range of `((id))`, parentheses included.
    pub span: Range<usize>,

    /// Whether the reference is the target of an `{{embed …}}`.
    pub embed: bool,
}

/* === Enums === */

/// What a block written as one `{{embed …}}` shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Embed {
    /// A block and its children.
    Block(NodeId),

    /// A page's blocks, by the page's title as written.
    Page(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InlineKind {
    Plain,
    Reference {
        title: String,
        kind: ReferenceKind,
    },
    /// A web address, which opens in the browser.
    Url(String),
    /// A reference to one block, shown as that block's text. The run's text is the id until a view
    /// replaces it.
    BlockRef(NodeId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReferenceKind {
    Link,
    Tag,
}

/* === Traits === */

/* === Implementations === */

/// The tokenizer's position and open styles.
struct Parser<'a> {
    text: &'a str,
    cursor: usize,
    style: Style,
    out: Vec<Inline>,
    pending: String,
    pending_start: usize,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            cursor: 0,
            style: Style::default(),
            out: Vec::new(),
            pending: String::new(),
            pending_start: 0,
        }
    }

    fn rest(&self) -> &'a str {
        &self.text[self.cursor..]
    }

    fn previous(&self) -> Option<char> {
        self.text[..self.cursor].chars().next_back()
    }

    /// Ends the plain run being collected, so a style change or reference starts a new one.
    fn flush(&mut self) {
        if !self.pending.is_empty() {
            self.out.push(Inline {
                text: std::mem::take(&mut self.pending),
                style: self.style,
                kind: InlineKind::Plain,
                source: self.pending_start..self.cursor,
            });
        }
        self.pending_start = self.cursor;
    }

    fn push(&mut self, text: String, style: Style, kind: InlineKind, end: usize) {
        self.flush();
        self.out.push(Inline {
            text,
            style,
            kind,
            source: self.cursor..end,
        });
        self.cursor = end;
        self.pending_start = end;
    }

    fn toggle(&mut self, marker: char, width: usize) {
        self.flush();
        match marker {
            '*' => self.style.strong = !self.style.strong,
            _ => self.style.emph = !self.style.emph,
        }
        self.cursor += width;
        self.pending_start = self.cursor;
    }

    fn run(mut self) -> Vec<Inline> {
        while let Some(c) = self.rest().chars().next() {
            if self.step(c) {
                continue;
            }
            self.pending.push(c);
            self.cursor += c.len_utf8();
        }
        self.flush();
        self.out
    }

    /// Consumes markup at the cursor; returns false when `c` is plain text.
    fn step(&mut self, c: char) -> bool {
        let rest = self.rest();
        match c {
            '\\' => {
                let Some(next) = rest[1..].chars().next().filter(|next| ESCAPABLE.contains(next)) else { return false };
                self.pending.push(next);
                self.cursor += 1 + next.len_utf8();
                true
            }
            '`' | '$' => {
                let Some(end) = rest[1..].find(c) else { return false };
                let inner = rest[1..=end].to_owned();
                let mut style = self.style;
                if c == '`' {
                    style.raw = true
                } else {
                    style.math = true
                }
                let end = self.cursor + end + 2;
                self.push(inner, style, InlineKind::Plain, end);
                true
            }
            '[' => {
                let Some((title, width)) = bracketed(rest) else { return false };
                let kind = InlineKind::Reference {
                    title: title.to_owned(),
                    kind: ReferenceKind::Link,
                };
                self.push(title.to_owned(), self.style, kind, self.cursor + width);
                true
            }
            '#' => self.tag(rest),
            'h' => self.url(rest),
            '(' => {
                let Some(id) = block_id(rest) else { return false };
                self.push(id.to_string(), self.style, InlineKind::BlockRef(id), self.cursor + ID_LEN + 4);
                true
            }
            '{' => self.embed(rest),
            '*' => {
                if self.style.strong {
                    self.toggle('*', 1);
                    return true;
                }
                let opens = rest[1..].chars().next().is_some_and(|next| !next.is_whitespace()) && closes(&rest[1..], '*', false);
                if opens {
                    self.toggle('*', 1);
                }
                opens
            }
            '_' => {
                let boundary_before = self.previous().is_none_or(|previous| !previous.is_alphanumeric());
                if self.style.emph {
                    let boundary_after = rest[1..].chars().next().is_none_or(|next| !next.is_alphanumeric());
                    if boundary_after {
                        self.toggle('_', 1);
                    }
                    return boundary_after;
                }
                let opens =
                    boundary_before && rest[1..].chars().next().is_some_and(|next| !next.is_whitespace()) && closes(&rest[1..], '_', true);
                if opens {
                    self.toggle('_', 1);
                }
                opens
            }
            _ => false,
        }
    }

    fn url(&mut self, rest: &'a str) -> bool {
        if !self.previous().is_none_or(|previous| previous.is_whitespace() || matches!(previous, '(' | '<' | '"' | '\'')) {
            return false;
        }
        if !(rest.starts_with("https://") || rest.starts_with("http://")) {
            return false;
        }
        let mut end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        while let Some(last) = rest[..end].chars().next_back() {
            let unbalanced = last == ')' && rest[..end].matches('(').count() < rest[..end].matches(')').count();
            if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '"' | '\'' | '>') || unbalanced {
                end -= last.len_utf8();
            } else {
                break;
            }
        }
        let address = &rest[..end];
        if address.trim_start_matches("https://").trim_start_matches("http://").is_empty() {
            return false;
        }
        self.push(address.to_owned(), self.style, InlineKind::Url(address.to_owned()), self.cursor + end);
        true
    }

    /// An `{{embed ((id))}}` or `{{embed [[Page]]}}`: the braces and the word are hidden, and the
    /// reference inside is read as it would be on its own.
    fn embed(&mut self, rest: &'a str) -> bool {
        let Some((inner, width)) = embed_target(rest) else { return false };
        let lead = inner.as_ptr() as usize - rest.as_ptr() as usize;
        self.flush();
        self.cursor += lead;
        self.pending_start = self.cursor;
        let start = self.cursor;
        let consumed = match inner.as_bytes()[0] {
            b'(' => self.step('('),
            _ => self.step('['),
        };
        debug_assert!(consumed && self.cursor == start + inner.len());
        self.cursor = start - lead + width;
        self.pending_start = self.cursor;
        true
    }

    fn tag(&mut self, rest: &'a str) -> bool {
        if !self.previous().is_none_or(char::is_whitespace) {
            return false;
        }
        if let Some((title, width)) = bracketed(&rest[1..]) {
            let kind = InlineKind::Reference {
                title: title.to_owned(),
                kind: ReferenceKind::Tag,
            };
            self.push(format!("#{title}"), self.style, kind, self.cursor + width + 1);
            return true;
        }
        let end = rest[1..].find(|c: char| c.is_whitespace() || TAG_END.contains(&c)).unwrap_or(rest.len() - 1);
        if end == 0 {
            return false;
        }
        let title = &rest[1..=end];
        let kind = InlineKind::Reference {
            title: title.to_owned(),
            kind: ReferenceKind::Tag,
        };
        self.push(format!("#{title}"), self.style, kind, self.cursor + end + 1);
        true
    }
}

/* === Public Functions === */

/// Splits block text into styled runs, for rendering. A fenced raw block is one raw run of its body.
pub fn parse(text: &str) -> Vec<Inline> {
    if let Some(fence) = fence(text) {
        let start = fence.body.as_ptr() as usize - text.as_ptr() as usize;
        return vec![Inline {
            text: fence.body.to_owned(),
            style: Style { raw: true, ..Style::default() },
            kind: InlineKind::Plain,
            source: start..start + fence.body.len(),
        }];
    }
    Parser::new(text).run()
}

/// The blobs `text` references as `blob:<hash>` words, such as the pictures on a drawing, so
/// garbage collection keeps them. A hash is lowercase hexadecimal SHA-256.
pub fn blob_refs(text: &str) -> impl Iterator<Item = &str> {
    text.split_whitespace()
        .filter_map(|word| word.strip_prefix("blob:"))
        .filter(|hash| hash.len() == 64 && hash.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
}

/// The fenced raw block `text` is written as, when it opens with three backticks on a line naming
/// at most a language. A fence closes at the first line that is only three backticks; text after
/// it belongs to the body, so nothing a block holds is ever hidden.
pub fn fence(text: &str) -> Option<Fence<'_>> {
    let rest = text.strip_prefix("```")?;
    let (first, after) = rest.split_once('\n').unwrap_or((rest, ""));
    let language = first.trim();
    if language.contains(char::is_whitespace) || language.contains('`') {
        return None;
    }
    let body_start = text.len() - after.len();
    let mut offset = 0;
    for line in after.split_inclusive('\n') {
        if line.trim_end() == "```" && after[offset + line.len()..].trim().is_empty() {
            let body = after[..offset].strip_suffix('\n').unwrap_or(&after[..offset]);
            return Some(Fence {
                language,
                body: &text[body_start..body_start + body.len()],
                closed: true,
            });
        }
        offset += line.len();
    }
    Some(Fence {
        language,
        body: &text[body_start..],
        closed: false,
    })
}

/// Every page reference in `text`, in order of appearance. Raw and math spans hold none.
pub fn references(text: &str) -> Vec<Reference> {
    parse(text)
        .into_iter()
        .filter_map(|inline| match inline.kind {
            InlineKind::Reference { title, kind } => Some(Reference {
                title: title.trim().to_owned(),
                span: inline.source,
                kind,
            }),
            InlineKind::Plain | InlineKind::Url(_) | InlineKind::BlockRef(_) => None,
        })
        .collect()
}

/// Every block reference in `text`, embeds included, in order of appearance.
pub fn block_refs(text: &str) -> Vec<BlockRef> {
    parse(text)
        .into_iter()
        .filter_map(|inline| match inline.kind {
            InlineKind::BlockRef(id) => Some(BlockRef {
                id,
                embed: text[..inline.source.start].ends_with(EMBED),
                span: inline.source,
            }),
            _ => None,
        })
        .collect()
}

/// What a block whose whole text is one `{{embed …}}` embeds.
pub fn embed(text: &str) -> Option<Embed> {
    let text = text.trim();
    let (inner, width) = embed_target(text)?;
    if width != text.len() {
        return None;
    }
    match block_id(inner) {
        Some(id) => Some(Embed::Block(id)),
        None => bracketed(inner).map(|(title, _)| Embed::Page(title.to_owned())),
    }
}

/// How a reference to block `id` is written.
pub fn block_ref(id: NodeId) -> String {
    format!("(({id}))")
}

/// How an embed of block `id` is written.
pub fn block_embed(id: NodeId) -> String {
    format!("{EMBED}(({id}))}}}}")
}

/// How an embed of the page titled `title` is written.
pub fn page_embed(title: &str) -> String {
    format!("{EMBED}[[{title}]]}}}}")
}

/// The text a reader sees: markers removed, references shown by their label.
pub fn plain(text: &str) -> String {
    parse(text).into_iter().map(|inline| inline.text).collect()
}

/// The key two titles share when they name the same page.
pub fn normalize(title: &str) -> String {
    title.trim().to_lowercase()
}

/* === Private Functions === */

/// A `[[title]]` at the start of `text`: its trimmed title and the bytes it spans.
fn bracketed(text: &str) -> Option<(&str, usize)> {
    let inner = text.strip_prefix("[[")?;
    let end = inner.find("]]")?;
    let title = &inner[..end];
    (!title.contains("[[") && !title.trim().is_empty()).then_some((title.trim(), end + 4))
}

/// The block id of a `((id))` at the start of `text`.
fn block_id(text: &str) -> Option<NodeId> {
    let inner = text.strip_prefix("((")?;
    let id = inner.get(..ID_LEN)?;
    if !inner[ID_LEN..].starts_with("))") || !id.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b'-') {
        return None;
    }
    NodeId::parse(id)
}

/// The target of an `{{embed …}}` at the start of `text`, trimmed, and the bytes the embed spans,
/// when it is exactly one `((id))` or `[[title]]`.
fn embed_target(text: &str) -> Option<(&str, usize)> {
    let after = text.strip_prefix(EMBED)?;
    let end = after.find("}}")?;
    let inner = after[..end].trim();
    let whole = match block_id(inner) {
        Some(_) => inner.len() == ID_LEN + 4,
        None => bracketed(inner).is_some_and(|(_, width)| width == inner.len()),
    };
    whole.then_some((inner, EMBED.len() + end + 2))
}

/// Whether `text` holds a closing `marker` preceded by a non-space, before any raw or math span.
fn closes(text: &str, marker: char, word_boundary: bool) -> bool {
    let mut previous: Option<char> = None;
    let mut chars = text.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if c == '\\' {
            chars.next();
            previous = None;
            continue;
        }
        if c == marker && previous.is_some_and(|previous| !previous.is_whitespace()) {
            let after = text[index + c.len_utf8()..].chars().next();
            if !word_boundary || after.is_none_or(|after| !after.is_alphanumeric()) {
                return true;
            }
        }
        previous = Some(c);
    }
    false
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_addresses_are_links_without_trailing_punctuation() {
        let urls = |text: &str| -> Vec<String> {
            parse(text)
                .into_iter()
                .filter_map(|inline| match inline.kind {
                    InlineKind::Url(url) => Some(url),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(urls("see https://example.com/a_b*c."), ["https://example.com/a_b*c"]);
        assert_eq!(urls("(at https://en.wikipedia.org/wiki/Rust_(language)) ok"), ["https://en.wikipedia.org/wiki/Rust_(language)"]);
        assert_eq!(urls("xhttps://no `https://raw` https:// http://a.b"), ["http://a.b"]);
        assert_eq!(plain("go to https://a.b/_x_ now"), "go to https://a.b/_x_ now");
    }

    fn titles(text: &str) -> Vec<(String, ReferenceKind)> {
        references(text).into_iter().map(|reference| (reference.title, reference.kind)).collect()
    }

    fn styled(text: &str) -> Vec<(String, Style)> {
        parse(text).into_iter().map(|inline| (inline.text, inline.style)).collect()
    }

    const STRONG: Style = Style {
        strong: true,
        emph: false,
        raw: false,
        math: false,
    };
    const EMPH: Style = Style {
        strong: false,
        emph: true,
        raw: false,
        math: false,
    };
    const BOTH: Style = Style {
        strong: true,
        emph: true,
        raw: false,
        math: false,
    };
    const PLAIN: Style = Style {
        strong: false,
        emph: false,
        raw: false,
        math: false,
    };

    #[test]
    fn finds_links_and_tags_in_order() {
        let found = titles("Met [[Ada Lovelace]] about #engines and #[[Analytical Engine]].");
        assert_eq!(
            found,
            vec![
                ("Ada Lovelace".to_owned(), ReferenceKind::Link),
                ("engines".to_owned(), ReferenceKind::Tag),
                ("Analytical Engine".to_owned(), ReferenceKind::Tag),
            ]
        );
    }

    #[test]
    fn ignores_unclosed_empty_and_mid_word_markers() {
        assert!(titles("an [[unclosed link and [[ ]] and issue#42").is_empty());
    }

    #[test]
    fn strong_emph_and_nesting() {
        assert_eq!(
            styled("a *bold _both_* and _it_"),
            vec![("a ".into(), PLAIN), ("bold ".into(), STRONG), ("both".into(), BOTH), (" and ".into(), PLAIN), ("it".into(), EMPH),]
        );
    }

    #[test]
    fn snake_case_unclosed_and_spaced_markers_stay_literal() {
        assert_eq!(plain("snake_case_name and 2 * 3 and *open"), "snake_case_name and 2 * 3 and *open");
    }

    #[test]
    fn raw_and_math_are_atomic() {
        let runs = parse("run `cargo [[x]] #y` and $a_1 * b$");
        assert!(titles("run `cargo [[x]] #y` and $a_1 * b$").is_empty());
        assert_eq!(runs[1].text, "cargo [[x]] #y");
        assert!(runs[1].style.raw);
        assert_eq!(runs[3].text, "a_1 * b");
        assert!(runs[3].style.math);
    }

    #[test]
    fn escapes_write_markers_literally() {
        assert_eq!(plain(r"\#notatag and \*star\*"), "#notatag and *star*");
        assert!(titles(r"\#notatag").is_empty());
    }

    #[test]
    fn fences_name_a_language_and_hold_raw_text() {
        let text = "```d2\na -> b: [[not a link]]\nb -> c\n```";
        let found = fence(text).unwrap();
        assert_eq!(
            found,
            Fence {
                language: "d2",
                body: "a -> b: [[not a link]]\nb -> c",
                closed: true
            }
        );
        assert!(titles(text).is_empty());
        let runs = parse(text);
        assert_eq!(runs.len(), 1);
        assert!(runs[0].style.raw);
        assert_eq!(&text[runs[0].source.clone()], found.body);
    }

    #[test]
    fn open_and_unnamed_fences_and_lookalikes() {
        assert_eq!(
            fence("```\nplain"),
            Some(Fence {
                language: "",
                body: "plain",
                closed: false
            })
        );
        assert_eq!(
            fence("```rust"),
            Some(Fence {
                language: "rust",
                body: "",
                closed: false
            })
        );
        assert_eq!(fence("```\n```").map(|fence| (fence.body, fence.closed)), Some(("", true)));
        // A Closing Fence Followed by More Text Is Part of the Body.
        assert!(!fence("```\na\n```\nb").unwrap().closed);
        assert_eq!(fence("```a b```"), None);
        assert_eq!(fence("``not a fence``"), None);
    }

    #[test]
    fn block_refs_and_embeds() {
        let id = NodeId::parse("0193b2c4-5d6e-7f80-9a1b-2c3d4e5f6a7b").unwrap();
        let text = format!("see (({id})) and {{{{embed (({id}))}}}} and {{{{embed [[Rust]]}}}}");
        let found = block_refs(&text);
        assert_eq!(found.len(), 2);
        assert_eq!(&text[found[0].span.clone()], format!("(({id}))"));
        assert!(!found[0].embed);
        assert!(found[1].embed);
        assert_eq!(titles(&text), vec![("Rust".to_owned(), ReferenceKind::Link)]);
        assert_eq!(plain(&text), format!("see {id} and {id} and Rust"));
        assert_eq!(embed(&block_embed(id)), Some(Embed::Block(id)));
        assert_eq!(embed(&format!("  {}  ", page_embed("Big Page"))), Some(Embed::Page("Big Page".into())));
        assert_eq!(embed(&format!("x {}", block_embed(id))), None);
        assert_eq!(embed("{{embed ((nope))}}"), None);
        assert_eq!(plain("((not an id)) {{embed}} {{video x}}"), "((not an id)) {{embed}} {{video x}}");
        assert!(block_refs(&format!("`(({id}))`")).is_empty(), "raw text holds no references");
    }

    #[test]
    fn references_keep_their_source_span() {
        let text = "see [[Rust]] and #gpui now";
        let found = references(text);
        assert_eq!(&text[found[0].span.clone()], "[[Rust]]");
        assert_eq!(&text[found[1].span.clone()], "#gpui");
        assert_eq!(plain(text), "see Rust and #gpui now");
    }
}
