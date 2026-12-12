/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Reference syntax inside block text: `[[Page Title]]` links and `#tag` / `#[[Multi Word]]` tags.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::ops::Range;

// Third Party Imports

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// One reference found in block text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    /// The referenced page title, as written.
    pub title: String,

    /// The byte range of the whole reference, brackets and hash included.
    pub span: Range<usize>,

    pub kind: ReferenceKind,
}

/* === Enums === */

/// A run of block text: plain, or a reference to a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Segment<'a> {
    Text(&'a str),
    Reference(&'a str, ReferenceKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReferenceKind {
    Link,
    Tag,
}

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Every page reference in `text`, in order of appearance.
pub fn references(text: &str) -> Vec<Reference> {
    let mut found = Vec::new();
    let mut cursor = 0;
    while cursor < text.len() {
        let rest = &text[cursor..];
        if let Some(inner) = rest.strip_prefix("[[") {
            if let Some(end) = inner.find("]]")
                && !inner[..end].contains("[[")
            {
                push(&mut found, &inner[..end], cursor..cursor + end + 4, ReferenceKind::Link);
                cursor += end + 4;
                continue;
            }
        } else if let Some(inner) = rest.strip_prefix("#[[") {
            if let Some(end) = inner.find("]]") {
                push(&mut found, &inner[..end], cursor..cursor + end + 5, ReferenceKind::Tag);
                cursor += end + 5;
                continue;
            }
        } else if let Some(inner) = rest.strip_prefix('#')
            && starts_word(text, cursor)
        {
            let end = inner
                .find(|c: char| c.is_whitespace() || matches!(c, ',' | '.' | ';' | ':' | '!' | '?' | ')' | ']'))
                .unwrap_or(inner.len());
            if end > 0 {
                push(&mut found, &inner[..end], cursor..cursor + end + 1, ReferenceKind::Tag);
                cursor += end + 1;
                continue;
            }
        }
        cursor += rest.chars().next().map_or(1, char::len_utf8);
    }
    found
}

/// Splits `text` into plain runs and references, for rendering.
pub fn segments(text: &str) -> Vec<Segment<'_>> {
    let mut out = Vec::new();
    let mut cursor = 0;
    for reference in references(text) {
        if reference.span.start > cursor {
            out.push(Segment::Text(&text[cursor..reference.span.start]));
        }
        let inner = match reference.kind {
            ReferenceKind::Link => &text[reference.span.start + 2..reference.span.end - 2],
            ReferenceKind::Tag if text[reference.span.start..].starts_with("#[[") => {
                &text[reference.span.start + 3..reference.span.end - 2]
            }
            ReferenceKind::Tag => &text[reference.span.start + 1..reference.span.end],
        };
        out.push(Segment::Reference(inner.trim(), reference.kind));
        cursor = reference.span.end;
    }
    if cursor < text.len() {
        out.push(Segment::Text(&text[cursor..]));
    }
    out
}

/// The key two titles share when they name the same page.
pub fn normalize(title: &str) -> String {
    title.trim().to_lowercase()
}

/* === Private Functions === */

fn push(found: &mut Vec<Reference>, title: &str, span: Range<usize>, kind: ReferenceKind) {
    let title = title.trim();
    if !title.is_empty() {
        found.push(Reference { title: title.to_owned(), span, kind });
    }
}

fn starts_word(text: &str, at: usize) -> bool {
    text[..at].chars().next_back().is_none_or(char::is_whitespace)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(text: &str) -> Vec<(String, ReferenceKind)> {
        references(text).into_iter().map(|reference| (reference.title, reference.kind)).collect()
    }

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
    fn segments_round_trip_the_text() {
        let text = "see [[Rust]] and #gpui now";
        let rebuilt: Vec<_> = segments(text);
        assert_eq!(
            rebuilt,
            vec![
                Segment::Text("see "),
                Segment::Reference("Rust", ReferenceKind::Link),
                Segment::Text(" and "),
                Segment::Reference("gpui", ReferenceKind::Tag),
                Segment::Text(" now"),
            ]
        );
    }
}
