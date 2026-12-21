/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Which words of a block's text are prose to check. Markup decides first: code, math, fenced
// blocks, Typst calls and their arguments, references, labels, addresses and variables are never
// checked; only the text a reader sees as words is. Inside that text, a word is a run of letters
// that may hold an apostrophe or a hyphen between letters. Tokens that look like code or names,
// such as `file.rs`, `snake_case`, `a/b`, `x2`, `ABC` or `camelCase`, are left alone.

/* === Imports === */

// Standard Library Imports
use std::ops::Range;

// Third Party Imports

// Local Imports
use kastalia_domain::markup::{self, InlineKind};

/* === Public Functions === */

/// The byte ranges of the words in `text` to check, in order.
pub fn words(text: &str) -> Vec<Range<usize>> {
    let mut words = Vec::new();
    for range in prose(text) {
        tokens(text, range, &mut words);
    }
    words
}

/// The byte ranges of `text` a reader sees as prose: plain and link text that is neither code nor
/// math, without the parts of Typst calls the editor colours as code.
pub fn prose(text: &str) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for inline in markup::parse(text) {
        let prose = matches!(inline.kind, InlineKind::Plain | InlineKind::Link(_)) && !inline.style.raw && !inline.style.math;
        if !prose || inline.source.is_empty() {
            continue;
        }
        match ranges.last_mut() {
            Some(last) if last.end == inline.source.start => last.end = inline.source.end,
            _ => ranges.push(inline.source),
        }
    }
    let code: Vec<Range<usize>> = markup::call_tokens(text).into_iter().map(|token| token.range).collect();
    if code.is_empty() {
        return ranges;
    }
    ranges.into_iter().flat_map(|range| subtract(range, &code)).collect()
}

/* === Private Functions === */

/// `range` without any of `holes`.
fn subtract(range: Range<usize>, holes: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut parts = vec![range];
    for hole in holes {
        parts = parts
            .into_iter()
            .flat_map(|part| {
                if hole.end <= part.start || hole.start >= part.end {
                    return vec![part];
                }
                let mut kept = Vec::new();
                if hole.start > part.start {
                    kept.push(part.start..hole.start);
                }
                if hole.end < part.end {
                    kept.push(hole.end..part.end);
                }
                kept
            })
            .collect();
    }
    parts
}

/// Splits `range` of `text` at white space and pushes the word each token holds, if it holds one.
fn tokens(text: &str, range: Range<usize>, words: &mut Vec<Range<usize>>) {
    let slice = &text[range.clone()];
    let mut start = None;
    for (offset, c) in slice.char_indices().chain(std::iter::once((slice.len(), ' '))) {
        match (c.is_whitespace(), start) {
            (false, None) => start = Some(offset),
            (true, Some(from)) => {
                if let Some(word) = word(&slice[from..offset]) {
                    words.push(range.start + from + word.start..range.start + from + word.end);
                }
                start = None;
            }
            _ => {}
        }
    }
}

/// The word in `token`, a run without white space, by its bytes in `token`: the token without the
/// punctuation around it, when what is left is a word worth checking.
fn word(token: &str) -> Option<Range<usize>> {
    // A Label, `<name>`, Names a Block; It Is Not Prose.
    if token.starts_with('<') && token.ends_with('>') {
        return None;
    }
    let start = token.find(char::is_alphanumeric)?;
    let end = token.rfind(char::is_alphanumeric).map(|end| end + token[end..].chars().next().map_or(1, char::len_utf8))?;
    let core = &token[start..end];
    let mut previous: Option<char> = None;
    let mut chars = core.chars().peekable();
    while let Some(c) = chars.next() {
        let joins = matches!(c, '\'' | '\u{2019}' | '-')
            && previous.is_some_and(char::is_alphabetic)
            && chars.peek().is_some_and(|next| next.is_alphabetic());
        if !(c.is_alphabetic() || is_mark(c) || joins) {
            return None;
        }
        previous = Some(c);
    }
    let letters = core.chars().filter(|c| c.is_alphabetic()).count();
    if letters < 2 {
        return None;
    }
    // Acronyms and Names Written Like Code, Such as `NASA` or `iPhone`, Are Not Checked.
    let upper = core.chars().filter(|c| c.is_uppercase()).count();
    if upper == letters || core.chars().skip(1).any(char::is_uppercase) && !core.contains('-') {
        return None;
    }
    Some(start..end)
}

/// Whether `c` is a combining mark, which belongs to the letter before it.
fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<&str> {
        words(text).into_iter().map(|range| &text[range]).collect()
    }

    #[test]
    fn plain_words_are_found_without_punctuation() {
        assert_eq!(found("Hello, wrold! It's \u{201c}fine\u{201d}."), ["Hello", "wrold", "It's", "fine"]);
    }

    #[test]
    fn hyphens_and_apostrophes_join_letters() {
        assert_eq!(found("a well-known l'amico don\u{2019}t"), ["well-known", "l'amico", "don\u{2019}t"]);
    }

    #[test]
    fn code_math_and_calls_are_skipped() {
        assert_eq!(found("see `fn mian` and $alpha + betta$ here"), ["see", "and", "here"]);
        assert_eq!(found("#text(fill: red)[colord words] after"), ["colord", "words", "after"]);
        assert_eq!(found("#strong[bolld] and *strng*"), ["bolld", "and", "strng"]);
    }

    #[test]
    fn references_links_and_labels_are_skipped() {
        assert_eq!(found("see [[Some Paeg]] and #taggg"), ["see", "and"]);
        assert_eq!(found("visit https://exmaple.com/pathh now"), ["visit", "now"]);
        assert_eq!(found("#link(\"https://a.b\")[the documnet] <my-lable>"), ["the", "documnet"]);
    }

    #[test]
    fn names_written_like_code_are_skipped() {
        assert_eq!(found("NASA iPhone file.rs snake_case a/b x2 e.g. ok"), ["ok"]);
    }

    #[test]
    fn fenced_blocks_are_not_prose() {
        assert!(found("```rust\nlet wrod = 1;\n```").is_empty());
    }

    #[test]
    fn headings_skip_their_marker() {
        assert_eq!(found("= Titel here"), ["Titel", "here"]);
    }
}
