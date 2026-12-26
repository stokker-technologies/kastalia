/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Snippets typed with a slash: `snippets.json` in a graph's or the person's Typst folder, in the
// format VS Code and Zed use, so a snippet can be copied between them. Each entry is named and has
// a `prefix`, the slash command that inserts it, a `body`, one string or an array of lines, and an
// optional `description`. Comments and trailing commas are allowed, as both editors allow them.
//
// In a body, `$1`, `${1}` and `${1:default}` are tab stops, `${1|one,two|}` a choice and `$0` where
// the caret ends; Kastalia selects the first stop's text, or puts the caret on `$0` or at the end.
// `$CURRENT_YEAR` and the other date and time variables are filled in. Since `$` also opens Typst
// math, a `$` that starts none of these stays a dollar sign, so `$x^2$` needs no escape; `\$`
// writes one where it would.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;
use std::ops::Range;

// Third Party Imports
use serde::Deserialize;

// Local Imports

/* === Constants === */

/// The snippets file in a Typst folder.
pub const SNIPPETS: &str = "snippets.json";

/// The starter written into a new Typst folder: one example, commented out.
pub const SNIPPETS_START: &str = r##"// Snippets for the slash menu, in the format VS Code and Zed use. Type / and a prefix to insert one.
// $1, ${1:default} and ${1|one,two|} are tab stops, the first selected after inserting; $0 is where
// the caret ends. $CURRENT_DATE, $CURRENT_YEAR and other date variables are filled in.
// A graph's snippets replace the person's own with the same name.
{
  // "Definition": {
  //   "prefix": "definition",
  //   "body": "#block(stroke: (left: 2pt + gray), inset: 8pt)[*${1:Term}*: $0]",
  //   "description": "A term and its meaning"
  // }
}
"##;

/// The variables a body may use, all about the current date and time.
const VARIABLES: &[&str] = &[
    "CURRENT_YEAR",
    "CURRENT_YEAR_SHORT",
    "CURRENT_MONTH",
    "CURRENT_MONTH_NAME",
    "CURRENT_MONTH_NAME_SHORT",
    "CURRENT_DATE",
    "CURRENT_DAY_NAME",
    "CURRENT_DAY_NAME_SHORT",
    "CURRENT_HOUR",
    "CURRENT_MINUTE",
    "CURRENT_SECOND",
    "CURRENT_SECONDS_UNIX",
    "TM_SELECTED_TEXT",
    "SELECTION",
];

/* === Structs === */

/// A slash command from a snippets file or an Anki note kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snippet {
    /// Its display name, the entry key for a snippets file.
    pub name: String,

    /// The slash commands that insert it, first the one shown.
    pub prefixes: Vec<String>,

    /// What it inserts, placeholders and all, lines joined with newlines.
    pub body: String,

    pub description: Option<String>,
}

/// Slash commands and any problems loading them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snippets {
    /// Snippets by name or Anki note kinds in declaration order.
    pub list: Vec<Snippet>,

    /// Why a file or entry was not read.
    pub problems: Vec<String>,
}

/// A body with its placeholders filled in, and what to select after inserting it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expansion {
    pub text: String,

    /// The first tab stop's text, an empty range at `$0`, or the end.
    pub selection: Range<usize>,
}

#[derive(Deserialize)]
struct Entry {
    #[serde(default)]
    prefix: Option<OneOrMany>,
    body: OneOrMany,
    #[serde(default)]
    description: Option<String>,
}

/* === Enums === */

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

/* === Implementations === */

impl OneOrMany {
    fn into_vec(self) -> Vec<String> {
        match self {
            Self::One(one) => vec![one],
            Self::Many(many) => many,
        }
    }
}

impl Snippets {
    /// The snippets of the person's file, `user`, and of the graph's, `graph`, merged by name.
    pub fn read(user: Option<&[u8]>, graph: Option<&[u8]>) -> Self {
        let mut out = Self::default();
        let mut merged: BTreeMap<String, Snippet> = BTreeMap::new();
        for (bytes, whose) in [(user, "your"), (graph, "the graph's")] {
            let Some(bytes) = bytes else { continue };
            match parse(bytes) {
                Ok((snippets, problems)) => {
                    out.problems.extend(problems.into_iter().map(|problem| format!("In {whose} {SNIPPETS}: {problem}")));
                    for snippet in snippets {
                        merged.insert(snippet.name.clone(), snippet);
                    }
                }
                Err(error) => out.problems.push(format!("Cannot read {whose} {SNIPPETS}: {error}")),
            }
        }
        out.list = merged.into_values().collect();
        out
    }
}

/* === Public Functions === */

/// The snippets in a snippets file and the entries that were left out, or why it could not be read.
pub fn parse(bytes: &[u8]) -> Result<(Vec<Snippet>, Vec<String>), String> {
    let text = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
    let clean = strip_comments(text);
    let entries: BTreeMap<String, serde_json::Value> = serde_json::from_str(&clean).map_err(|error| error.to_string())?;
    let mut snippets = Vec::new();
    let mut problems = Vec::new();
    for (name, value) in entries {
        match serde_json::from_value::<Entry>(value) {
            Ok(entry) => {
                let prefixes: Vec<String> = match entry.prefix {
                    Some(prefix) => prefix.into_vec(),
                    None => vec![name.clone()],
                };
                let prefixes: Vec<String> =
                    prefixes.into_iter().map(|prefix| prefix.trim().to_owned()).filter(|prefix| !prefix.is_empty()).collect();
                if prefixes.is_empty() {
                    problems.push(format!("\"{name}\" has no prefix"));
                    continue;
                }
                snippets.push(Snippet {
                    name,
                    prefixes,
                    body: entry.body.into_vec().join("\n"),
                    description: entry.description.filter(|description| !description.trim().is_empty()),
                });
            }
            Err(error) => problems.push(format!("\"{name}\": {error}")),
        }
    }
    Ok((snippets, problems))
}

/// `body` with its tab stops replaced by their text and its variables by what `variable` gives,
/// an unknown or empty variable by its default.
pub fn expand(body: &str, variable: &dyn Fn(&str) -> Option<String>) -> Expansion {
    let mut stops: Vec<(u32, Range<usize>)> = Vec::new();
    let mut text = String::with_capacity(body.len());
    expand_into(body, variable, &mut text, &mut stops);
    // The Lowest Numbered Stop Above Zero Is Selected First; `$0` Only Holds the Final Caret.
    let first = stops.iter().filter(|(number, _)| *number > 0).min_by_key(|(number, range)| (*number, range.start));
    let last = stops.iter().find(|(number, _)| *number == 0);
    let selection = first.or(last).map_or(text.len()..text.len(), |(_, range)| range.clone());
    Expansion { text, selection }
}

/* === Private Functions === */

fn expand_into(body: &str, variable: &dyn Fn(&str) -> Option<String>, out: &mut String, stops: &mut Vec<(u32, Range<usize>)>) {
    let mut rest = body;
    while let Some(c) = rest.chars().next() {
        if c == '\\' && rest[1..].starts_with(['$', '}', '\\']) {
            out.push_str(&rest[1..2]);
            rest = &rest[2..];
            continue;
        }
        if c == '$'
            && let Some((consumed, piece)) = placeholder(&rest[1..])
        {
            let start = out.len();
            match piece {
                Piece::Stop(number) => stops.push((number, start..start)),
                Piece::Default(number, inner) => {
                    expand_into(inner, variable, out, stops);
                    stops.push((number, start..out.len()));
                }
                Piece::Choice(number, first) => {
                    out.push_str(first);
                    stops.push((number, start..out.len()));
                }
                Piece::Variable(name, default) => match variable(name).filter(|value| !value.is_empty()) {
                    Some(value) => out.push_str(&value),
                    None => expand_into(default, variable, out, stops),
                },
            }
            rest = &rest[1 + consumed..];
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
}

enum Piece<'a> {
    Stop(u32),
    Default(u32, &'a str),
    Choice(u32, &'a str),
    Variable(&'a str, &'a str),
}

/// The placeholder `after`, the text after a `$`, starts with and how many bytes it takes, or
/// `None` when the dollar sign is only a dollar sign.
fn placeholder(after: &str) -> Option<(usize, Piece<'_>)> {
    let digits = after.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits > 0 {
        return Some((digits, Piece::Stop(after[..digits].parse().ok()?)));
    }
    if let Some(name) = VARIABLES.iter().filter(|name| after.starts_with(**name)).max_by_key(|name| name.len()) {
        let next = after[name.len()..].chars().next();
        if !next.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Some((name.len(), Piece::Variable(name, "")));
        }
    }
    let inner = after.strip_prefix('{')?;
    let close = closing(inner)?;
    let inner = &inner[..close];
    let consumed = close + 2;
    let digits = inner.len() - inner.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits > 0 {
        let number: u32 = inner[..digits].parse().ok()?;
        let tail = &inner[digits..];
        if tail.is_empty() {
            return Some((consumed, Piece::Stop(number)));
        }
        if let Some(default) = tail.strip_prefix(':') {
            return Some((consumed, Piece::Default(number, default)));
        }
        let choices = tail.strip_prefix('|')?.strip_suffix('|')?;
        return Some((consumed, Piece::Choice(number, choices.split(',').next().unwrap_or_default())));
    }
    let (name, default) = inner.split_once(':').unwrap_or((inner, ""));
    let known = VARIABLES.iter().find(|known| **known == name)?;
    Some((consumed, Piece::Variable(known, default)))
}

/// Where the `}` closing a placeholder whose text starts at `inner` is, past nested ones and escapes.
fn closing(inner: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut chars = inner.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '$' if chars.next_if(|&(_, next)| next == '{').is_some() => depth += 1,
            '}' if depth == 0 => return Some(at),
            '}' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// JSON with `//` and `/* */` comments and trailing commas, as VS Code and Zed write it, as JSON.
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        if quoted {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => quoted = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                quoted = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                for skipped in chars.by_ref() {
                    if skipped == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut previous = ' ';
                for skipped in chars.by_ref() {
                    if previous == '*' && skipped == '/' {
                        break;
                    }
                    previous = skipped;
                }
            }
            _ => out.push(c),
        }
    }
    // A Comma Before a Closing Brace or Bracket, With Only Whitespace Between, Is Dropped.
    let mut cleaned = String::with_capacity(out.len());
    let mut quoted = false;
    let mut escaped = false;
    for (at, c) in out.char_indices() {
        if quoted {
            cleaned.push(c);
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => quoted = false,
                _ => {}
            }
            continue;
        }
        if c == '"' {
            quoted = true;
        }
        if c == ',' && out[at + 1..].trim_start().starts_with(['}', ']']) {
            continue;
        }
        cleaned.push(c);
    }
    cleaned
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn files_in_the_vs_code_format_read_with_comments_and_trailing_commas() {
        let file = br#"
        // Mine
        {
          "Definition": {
            "prefix": ["def", "definition"],
            "body": ["*${1:Term}*: $0", "next // line"], /* kept */
            "description": "A term",
          },
          "Bare": { "body": "x" },
          "Broken": { "prefix": "b" },
        }"#;
        let (snippets, problems) = parse(file).unwrap();
        assert_eq!(snippets.len(), 2);
        let definition = snippets.iter().find(|snippet| snippet.name == "Definition").unwrap();
        assert_eq!(definition.prefixes, ["def", "definition"]);
        assert_eq!(definition.body, "*${1:Term}*: $0\nnext // line");
        assert_eq!(definition.description.as_deref(), Some("A term"));
        assert_eq!(snippets.iter().find(|snippet| snippet.name == "Bare").unwrap().prefixes, ["Bare"]);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(parse(b"{ nope").is_err());
        assert!(parse(SNIPPETS_START.as_bytes()).unwrap().0.is_empty(), "the starter parses and holds no snippet");
    }

    #[test]
    fn a_graphs_snippet_replaces_the_persons_of_the_same_name() {
        let user = br#"{"A": {"prefix": "a", "body": "mine"}, "B": {"prefix": "b", "body": "b"}}"#;
        let graph = br#"{"A": {"prefix": "a", "body": "graph"}}"#;
        let snippets = Snippets::read(Some(user), Some(graph));
        assert_eq!(snippets.list.iter().map(|snippet| snippet.body.as_str()).collect::<Vec<_>>(), ["graph", "b"]);
        assert!(Snippets::read(Some(b"{"), None).problems[0].starts_with("Cannot read your snippets.json"));
    }

    #[test]
    fn tab_stops_take_their_text_and_the_first_is_selected() {
        let expanded = expand("#box[${1:Term}] $2 and $0.", &none);
        assert_eq!(expanded.text, "#box[Term]  and .");
        assert_eq!(&expanded.text[expanded.selection.clone()], "Term");
        let expanded = expand("a $0 b", &none);
        assert_eq!(expanded.selection, 2..2);
        assert_eq!(expand("plain", &none).selection, 5..5);
        let expanded = expand("${2:two} ${1|left,right|}", &none);
        assert_eq!(expanded.text, "two left");
        assert_eq!(&expanded.text[expanded.selection], "left");
        let nested = expand("${1:outer ${2:inner}}", &none);
        assert_eq!(nested.text, "outer inner");
        assert_eq!(nested.selection, 0..11);
        let escaped = expand(r"${1:\${literal\} ${2:inner}}!", &none);
        assert_eq!(escaped.text, "${literal} inner!");
        assert_eq!(&escaped.text[escaped.selection], "${literal} inner");
    }

    #[test]
    fn typst_math_dollars_stay_and_variables_fill_in() {
        assert_eq!(expand("$x^2$ costs \\$5", &none).text, "$x^2$ costs $5");
        let year = |name: &str| (name == "CURRENT_YEAR").then(|| "2026".to_owned());
        assert_eq!(
            expand("© $CURRENT_YEAR ${CURRENT_YEAR} ${SELECTION:here} $CURRENT_YEARS", &year).text,
            "© 2026 2026 here $CURRENT_YEARS"
        );
    }
}
