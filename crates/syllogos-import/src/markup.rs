/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Converts Markdown inline markup, as Logseq writes it, to Syllogos markup: `**strong**` becomes
// `*strong*`, `*emphasis*` becomes `_emphasis_`, `$$math$$` becomes `$math$`, and characters that
// are markup in Syllogos but literal in Markdown are escaped. Links and tags pass through as written.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports

/* === Constants === */

/// Characters Syllogos reads as markup unless escaped.
const SPECIAL: &[char] = &['\\', '*', '_', '`', '$', '#', '['];

/// Characters that end a tag when they close it, as Logseq reads a tag.
const TAG_TRAILING: &[char] = &['.', ',', '!', '?', ';', ':', ')', '"', '\''];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// The Syllogos markup for Markdown `text`.
pub fn from_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    convert(text, &mut out);
    out
}

/* === Private Functions === */

fn convert(text: &str, out: &mut String) {
    let mut rest = text;
    let mut previous = None;
    while !rest.is_empty() {
        let consumed = step(rest, previous, out);
        previous = rest[..consumed].chars().next_back();
        rest = &rest[consumed..];
    }
}

/// Converts the construct at the start of `rest` and returns how many bytes it took.
fn step(rest: &str, previous: Option<char>, out: &mut String) -> usize {
    let Some(c) = rest.chars().next() else { return 0 };
    let after = &rest[c.len_utf8()..];
    match c {
        '\\' => match after.chars().next().filter(char::is_ascii_punctuation) {
            Some(next) => {
                literal(next, out);
                1 + next.len_utf8()
            }
            None => {
                out.push('\\');
                1
            }
        },
        '`' => code(rest, out),
        '$' if after.starts_with('$') => match closing(&rest[2..], "$$") {
            Some(end) if !rest[2..2 + end].contains('$') => {
                out.push('$');
                out.push_str(&rest[2..2 + end]);
                out.push('$');
                end + 4
            }
            _ => {
                out.push_str("\\$\\$");
                2
            }
        },
        '[' => match link(rest) {
            Some(width) => {
                out.push_str(&rest[..width]);
                width
            }
            None => {
                literal('[', out);
                1
            }
        },
        '#' if previous.is_none_or(char::is_whitespace) => tag(rest, out),
        '*' | '_' => emphasis(rest, previous, out),
        '~' | '=' if after.starts_with(c) => {
            let marker = if c == '~' { "~~" } else { "==" };
            match closing(&rest[2..], marker) {
                // Syllogos Has No Strikethrough or Highlight; the Text Stays.
                Some(end) => {
                    convert(&rest[2..2 + end], out);
                    end + 4
                }
                None => {
                    out.push_str(marker);
                    2
                }
            }
        }
        // A `#` Inside a Word Is Literal in Syllogos, as in Logseq.
        '#' => {
            out.push('#');
            1
        }
        _ => {
            if SPECIAL.contains(&c) {
                literal(c, out);
            } else {
                out.push(c);
            }
            c.len_utf8()
        }
    }
}

/// A code span of one or more backticks, written as Syllogos raw text.
fn code(rest: &str, out: &mut String) -> usize {
    let run = rest.len() - rest.trim_start_matches('`').len();
    let fence = &rest[..run];
    let body = &rest[run..];
    let mut search = 0;
    while let Some(found) = body[search..].find(fence) {
        let start = search + found;
        let end = start + run;
        if body[end..].starts_with('`') {
            search = end + body[end..].len() - body[end..].trim_start_matches('`').len();
            continue;
        }
        let inner = &body[..start];
        if inner.contains('`') || inner.is_empty() {
            inner.chars().for_each(|c| literal(c, out));
        } else {
            out.push('`');
            out.push_str(inner);
            out.push('`');
        }
        return run + end;
    }
    fence.chars().for_each(|c| literal(c, out));
    run
}

/// A tag, `#word` or `#[[Title]]`, copied as written; a lone `#` is escaped.
fn tag(rest: &str, out: &mut String) -> usize {
    if let Some(width) = link(&rest[1..]) {
        out.push_str(&rest[..1 + width]);
        return 1 + width;
    }
    let word = rest[1..].find(char::is_whitespace).map_or(&rest[1..], |end| &rest[1..1 + end]);
    let word = word.trim_end_matches(TAG_TRAILING);
    if word.is_empty() {
        literal('#', out);
        return 1;
    }
    out.push('#');
    out.push_str(word);
    1 + word.len()
}

/// Markdown emphasis: a doubled marker is strong and a single one emphasis. A marker that opens
/// nothing is written literally.
fn emphasis(rest: &str, previous: Option<char>, out: &mut String) -> usize {
    let marker = if rest.starts_with('*') { '*' } else { '_' };
    let boundary = previous.is_none_or(|previous| !previous.is_alphanumeric());
    let double = rest[1..].starts_with(marker);
    let width = if double { 2 } else { 1 };
    let opens = rest[width..].chars().next().is_some_and(|next| !next.is_whitespace()) && (marker == '*' || boundary);
    let delimiter = &rest[..width];
    if opens && let Some(end) = closing(&rest[width..], delimiter).filter(|end| *end > 0) {
        let inner = &rest[width..width + end];
        let after = rest[width + end + width..].chars().next();
        if marker == '*' || after.is_none_or(|after| !after.is_alphanumeric()) {
            out.push(if double { '*' } else { '_' });
            convert(inner, out);
            out.push(if double { '*' } else { '_' });
            return width + end + width;
        }
    }
    // Snake_case and Other Mid-Word Underscores Are Literal in Syllogos Too.
    if marker == '_' && !boundary {
        out.push('_');
    } else {
        literal(marker, out);
    }
    1
}

/// Where `delimiter` closes in `text`, after a non-space and outside code spans and links.
fn closing(text: &str, delimiter: &str) -> Option<usize> {
    let mut index = 0;
    let mut previous: Option<char> = None;
    while index < text.len() {
        let rest = &text[index..];
        if rest.starts_with('`') {
            let run = rest.len() - rest.trim_start_matches('`').len();
            let skip = rest[run..].find(&rest[..run]).map_or(run, |end| run + end + run);
            index += skip;
            previous = Some('`');
            continue;
        }
        if let Some(width) = link(rest) {
            index += width;
            previous = Some(']');
            continue;
        }
        if rest.starts_with(delimiter) && previous.is_some_and(|previous| !previous.is_whitespace()) {
            let single = delimiter.len() == 1;
            let doubled = single && rest[1..].starts_with(delimiter);
            if !doubled && !(single && previous == delimiter.chars().next()) {
                return Some(index);
            }
        }
        let c = rest.chars().next()?;
        if c == '\\' {
            let next = rest[1..].chars().next().map_or(0, char::len_utf8);
            index += 1 + next;
            previous = None;
            continue;
        }
        previous = Some(c);
        index += c.len_utf8();
    }
    None
}

/// The width of a `[[link]]` at the start of `text`, counting nested links.
fn link(text: &str) -> Option<usize> {
    if !text.starts_with("[[") {
        return None;
    }
    let mut depth = 0;
    let mut index = 0;
    while index < text.len() {
        let rest = &text[index..];
        if rest.starts_with("[[") {
            depth += 1;
            index += 2;
        } else if rest.starts_with("]]") {
            depth -= 1;
            index += 2;
            if depth == 0 {
                return (index > 4).then_some(index);
            }
        } else {
            index += rest.chars().next()?.len_utf8();
        }
    }
    None
}

fn literal(c: char, out: &mut String) {
    if SPECIAL.contains(&c) {
        out.push('\\');
    }
    out.push(c);
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn converts(markdown: &str, syllogos: &str) {
        assert_eq!(from_markdown(markdown), syllogos, "{markdown:?}");
    }

    #[test]
    fn emphasis_becomes_syllogos_markup() {
        converts("**bold** and *it* and _it_", "*bold* and _it_ and _it_");
        converts("__bold__ with **nested _emphasis_**", "*bold* with *nested _emphasis_*");
        converts("~~gone~~ and ==marked==", "gone and marked");
    }

    #[test]
    fn literal_markers_are_escaped() {
        converts("price $5 and 2 * 3", "price \\$5 and 2 \\* 3");
        converts("snake_case stays", "snake_case stays");
        converts("an _open marker", "an \\_open marker");
        converts("\\*escaped\\*", "\\*escaped\\*");
        converts("# not a tag", "\\# not a tag");
        converts("issue#42", "issue#42");
    }

    #[test]
    fn code_math_links_and_tags_pass_through() {
        converts("`a*b` and $$x^2$$", "`a*b` and $x^2$");
        converts("see [[Page *x*]], #tag. and #[[Two Words]]", "see [[Page *x*]], #tag. and #[[Two Words]]");
        converts("**bold [[with ** link]]**", "*bold [[with ** link]]*");
    }

    #[test]
    fn converted_text_reads_back_as_the_same_words() {
        let text = from_markdown("**Strong** words, a [[Link]], 3 * 4 = 12 and $9");
        assert_eq!(syllogos_domain::markup::plain(&text), "Strong words, a Link, 3 * 4 = 12 and $9");
    }
}
