/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Converts Markdown inline markup, as Logseq writes it, to Kastalia markup: `**strong**` becomes
// `*strong*`, `*emphasis*` becomes `_emphasis_`, `~~gone~~` `#strike[gone]`, `==marked==`
// `#highlight[marked]`, as does Logseq's `^^marked^^`, `[label](url)` `#link("url")[label]`, `$$math$$` becomes `$math$`, a
// leading `## heading` becomes `== heading`, and characters that are markup in Kastalia but literal
// in Markdown are escaped. Page links and tags pass through as written.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fmt::Write as _;

// Third Party Imports

// Local Imports

/* === Constants === */

/// Characters Kastalia reads as markup unless escaped.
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

/// The Kastalia markup for Markdown `text`.
pub fn from_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let hashes = text.len() - text.trim_start_matches('#').len();
    let mut rest = text;
    if (1..=6).contains(&hashes) && text[hashes..].starts_with(' ') {
        out.push_str(&"=".repeat(hashes));
        out.push(' ');
        rest = text[hashes..].trim_start();
    } else if kastalia_domain::markup::prefix(text).is_some() {
        // Block Markup in Kastalia That Is Plain Text in Markdown.
        out.push('\\');
    }
    convert(rest, &mut out);
    out
}

/// The Kastalia markup for Markdown `text` that goes between the brackets of a call, such as
/// `#highlight[…]`: a bracket that closes nothing is escaped, so it cannot end the call early.
pub fn inside(text: &str) -> String {
    let mut converted = String::with_capacity(text.len());
    convert(text, &mut converted);
    let mut out = String::with_capacity(converted.len());
    let mut depth = 0usize;
    let mut rest = converted.as_str();
    while let Some(c) = rest.chars().next() {
        let mut width = c.len_utf8();
        match c {
            '\\' => width += rest[1..].chars().next().map_or(0, char::len_utf8),
            '`' => width = rest[1..].find('`').map_or(1, |end| end + 2),
            '[' => depth += 1,
            ']' if depth == 0 => out.push('\\'),
            ']' => depth -= 1,
            _ => {}
        }
        out.push_str(&rest[..width]);
        rest = &rest[width..];
    }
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
            None => match labelled(rest) {
                Some((label, url, width)) => {
                    let _ = write!(out, "#link({url:?})[{}]", inside(label));
                    width
                }
                None => {
                    literal('[', out);
                    1
                }
            },
        },
        '#' if previous.is_none_or(char::is_whitespace) => tag(rest, out),
        // An `@name` in Markdown Is a Mention, Not a Reference to a Labelled Block.
        '@' if previous.is_none_or(|previous| !previous.is_alphanumeric() && previous != '_')
            && after.starts_with(|next: char| next.is_alphanumeric()) =>
        {
            out.push_str("\\@");
            1
        }
        '<' if rest.starts_with("<%") && placeholder(rest).is_some() => {
            let (width, variable) = placeholder(rest).unwrap_or_default();
            out.push_str(variable);
            width
        }
        '*' | '_' => emphasis(rest, previous, out),
        '~' | '=' | '^' if after.starts_with(c) => {
            let marker = &rest[..2];
            match closing(&rest[2..], marker) {
                Some(end) => {
                    out.push_str(if c == '~' { "#strike[" } else { "#highlight[" });
                    out.push_str(&inside(&rest[2..2 + end]));
                    out.push(']');
                    end + 4
                }
                None => {
                    out.push_str(marker);
                    2
                }
            }
        }
        // A `#` Inside a Word Is Literal, as in Logseq; Before a Name It Would Start Typst Code.
        '#' => {
            if let Some(call) = kastalia_domain::markup::call(rest, 0) {
                if call.timestamp().is_some() {
                    out.push_str(&rest[..call.end]);
                    return call.end;
                }
                out.push('\\');
            } else if after.starts_with(|next: char| next.is_alphabetic() || next == '_') {
                out.push('\\');
            }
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

/// A code span of one or more backticks, written as Kastalia raw text.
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

/// A tag, `#word` or `#[[Title]]`, written as Kastalia writes it: `#word`, or `#tag("Title")` for a
/// title that is not a bare tag name, such as `area/work` or `quote`; a lone `#` is escaped.
fn tag(rest: &str, out: &mut String) -> usize {
    if let Some(width) = link(&rest[1..]) {
        let title = rest[3..1 + width - 2].trim();
        if title.is_empty() {
            out.push_str(&rest[..1 + width]);
        } else {
            out.push_str(&kastalia_domain::markup::tag_markup(title));
        }
        return 1 + width;
    }
    if let Some(call) = kastalia_domain::markup::call(rest, 0).filter(|call| call.timestamp().is_some()) {
        out.push_str(&rest[..call.end]);
        return call.end;
    }
    // A Bracket or Parenthesis Ends the Tag, So It Cannot Read as a Typst Call.
    let word = rest[1..].find(|c: char| c.is_whitespace() || c == '[' || c == '(').map_or(&rest[1..], |end| &rest[1..1 + end]);
    let word = word.trim_end_matches(TAG_TRAILING);
    if word.is_empty() {
        literal('#', out);
        return 1;
    }
    out.push_str(&kastalia_domain::markup::tag_markup(word));
    1 + word.len()
}

/// A Logseq template placeholder, `<% today %>`, as the Kastalia variable it stands for, `#today`,
/// and the bytes it takes; `None` for one Kastalia has no variable for.
fn placeholder(rest: &str) -> Option<(usize, &'static str)> {
    let close = rest.find("%>")?;
    let name = rest[2..close].split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let variable = match name.as_str() {
        "today" => "#today",
        "yesterday" => "#yesterday",
        "tomorrow" => "#tomorrow",
        "time" => "#time",
        "page" | "current page" => "#page.title",
        _ => return None,
    };
    Some((close + 2, variable))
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
    // Snake_case and Other Mid-Word Underscores Are Literal in Kastalia Too.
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

/// A Markdown link `[label](url)` at the start of `text`: its label, address and width. Only a
/// web or mail address counts, so a bracket that merely precedes parentheses stays text.
fn labelled(text: &str) -> Option<(&str, &str, usize)> {
    let label_end = text.find(']')?;
    let label = &text[1..label_end];
    let after = text[label_end + 1..].strip_prefix('(')?;
    let url_end = url_end(after)?;
    let url = after[..url_end].split(" \"").next()?.trim();
    let web = ["https://", "http://", "mailto:"].iter().any(|scheme| url.starts_with(scheme));
    (web && !label.is_empty() && !label.contains('[') && !url.contains(char::is_whitespace)).then_some((
        label,
        url,
        label_end + 2 + url_end + 1,
    ))
}

/// Where the `)` that ends a link's address is, past any parentheses inside it, as in
/// `https://en.wikipedia.org/wiki/Delphi_(city)`.
fn url_end(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (at, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => return Some(at),
            ')' => depth -= 1,
            '\n' => break,
            _ => {}
        }
    }
    text.find(')')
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

    fn converts(markdown: &str, kastalia: &str) {
        assert_eq!(from_markdown(markdown), kastalia, "{markdown:?}");
    }

    #[test]
    fn emphasis_becomes_kastalia_markup() {
        converts("**bold** and *it* and _it_", "*bold* and _it_ and _it_");
        converts("__bold__ with **nested _emphasis_**", "*bold* with *nested _emphasis_*");
        converts("~~gone~~ and ==*marked*==", "#strike[gone] and #highlight[_marked_]");
        converts("^^marked^^ and x^2", "#highlight[marked] and x^2");
        converts("==a] [b==", "#highlight[a\\] \\[b]");
    }

    #[test]
    fn literal_markers_are_escaped() {
        converts("price $5 and 2 * 3", "price \\$5 and 2 \\* 3");
        converts("snake_case stays", "snake_case stays");
        converts("an _open marker", "an \\_open marker");
        converts("\\*escaped\\*", "\\*escaped\\*");
        converts("# a heading", "= a heading");
        converts("a # not a tag", "a \\# not a tag");
        converts("issue#42", "issue#42");
        converts("a#time(1:60)", "a\\#time(1:60)");
        converts("a#time(1:00)", "a#time(1:00)");
        converts("a#b(c)", "a\\#b(c)");
        converts("= not a heading", "\\= not a heading");
        converts("#rust[1] here", "#rust\\[1] here");
    }

    #[test]
    fn code_math_links_and_tags_pass_through() {
        converts("`a*b` and $$x^2$$", "`a*b` and $x^2$");
        converts("see [[Page *x*]], #rust. and #[[Two Words]]", "see [[Page *x*]], #rust. and #tag(\"Two Words\")");
        converts("#to-do #area/work #quote", "#to-do #tag(\"area/work\") #tag(\"quote\")");
        converts("<% today %> at <% time %> on <% current page %>, <% weather %>", "#today at #time on #page.title, <% weather %>");
        converts("a#b", "a\\#b");
        converts("ask @margaret or me@example.com", "ask \\@margaret or me@example.com");
        converts("#time(1:02) and #time", "#time(1:02) and #tag(\"time\")");
        converts("**bold [[with ** link]]**", "*bold [[with ** link]]*");
    }

    #[test]
    fn headings_and_web_links_become_typst_forms() {
        converts("## Plans for *now*", "== Plans for _now_");
        converts(
            "see [the **docs**](https://a.b/c \"title\") or [x](notes.md)",
            "see #link(\"https://a.b/c\")[the *docs*] or \\[x](notes.md)",
        );
        converts("[Delphi](https://a.b/Delphi_(city)) (Greece)", "#link(\"https://a.b/Delphi_(city)\")[Delphi] (Greece)");
        assert_eq!(kastalia_domain::markup::plain(&from_markdown("[site](https://a.b)")), "site");
    }

    #[test]
    fn converted_text_reads_back_as_the_same_words() {
        let text = from_markdown("**Strong** words, a [[Link]], 3 * 4 = 12 and $9");
        assert_eq!(kastalia_domain::markup::plain(&text), "Strong words, a Link, 3 * 4 = 12 and $9");
    }
}
