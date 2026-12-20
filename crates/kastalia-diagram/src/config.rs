/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The diagram settings a D2 source carries, read and written as text.
//
// D2 keeps a diagram's settings in its own source: the layout engine, theme and sketch style live
// in `vars: { d2-config: { ... } }`, and the flow in a top-level `direction`. The code box's
// toolbar shows and changes them here, so a setting is part of the block text, travels with it,
// and every change is an ordinary edit of that text. This works on the text alone, without D2's
// parser, because the app never runs D2 in its own process: it finds the entries by their braces,
// separators, strings and comments, and changes one entry while leaving the rest of the source as
// it was written.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::ops::Range;

// Third Party Imports

// Local Imports

/* === Constants === */

/// The `d2-config` key of the layout engine.
pub const LAYOUT_ENGINE: &str = "layout-engine";

/// The `d2-config` key of the theme.
pub const THEME_ID: &str = "theme-id";

/// The `d2-config` key of the hand-drawn style.
pub const SKETCH: &str = "sketch";

/// The top-level key of the direction the diagram flows in.
pub const DIRECTION: &str = "direction";

/// The layout engines D2 draws with, by their source names; Dagre is D2's default.
pub const LAYOUT_ENGINES: [(&str, &str); 3] = [("dagre", "Dagre"), ("elk", "ELK"), ("tala", "TALA")];

/// The directions a diagram can flow in, by their source names; down is D2's default.
pub const DIRECTIONS: [(&str, &str); 4] = [("down", "Down"), ("right", "Right"), ("up", "Up"), ("left", "Left")];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The settings a D2 source names; `None` and `false` leave D2's default, or the app's theme.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub layout_engine: Option<String>,
    pub theme_id: Option<i64>,
    pub sketch: bool,
    pub direction: Option<String>,
}

/// One entry of a map in a D2 source, such as `a -> b` or `shape: circle`.
#[derive(Clone, Debug)]
struct Entry {
    /// From just after the previous separator, so the entry's indentation is included.
    span: Range<usize>,

    /// Whether a separator (a new line or `;`) follows `span`.
    separated: bool,

    key: String,
    value: Range<usize>,

    /// The text inside the braces when the value is a map.
    body: Option<Range<usize>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// The settings `source` names.
pub fn settings(source: &str) -> Settings {
    let config = config_entries(source);
    let value = |key: &str| config.iter().find(|entry| entry.key == key).map(|entry| unquote(&source[entry.value.clone()]).to_owned());
    Settings {
        layout_engine: value(LAYOUT_ENGINE).map(|engine| engine.to_ascii_lowercase()),
        theme_id: value(THEME_ID).and_then(|id| id.parse().ok()),
        sketch: value(SKETCH).is_some_and(|sketch| sketch == "true"),
        direction: entries(source, 0..source.len())
            .into_iter()
            .find(|entry| entry.key == DIRECTION)
            .map(|entry| unquote(&source[entry.value]).to_owned()),
    }
}

/// `source` with the `d2-config` entry `key` set to `value`, or removed when `value` is `None`.
/// The `vars` and `d2-config` maps are added when missing and dropped once they are empty.
pub fn set_config(source: &str, key: &str, value: Option<&str>) -> String {
    let top = entries(source, 0..source.len());
    let Some(vars) = top.iter().find(|entry| entry.key == "vars" && entry.body.is_some()) else {
        return match value {
            Some(value) => format!("vars: {{\n  d2-config: {{\n    {key}: {value}\n  }}\n}}\n{source}"),
            None => source.to_owned(),
        };
    };
    let vars_body = vars.body.clone().unwrap_or_default();
    let in_vars = entries(source, vars_body.clone());
    let Some(config) = in_vars.iter().find(|entry| entry.key == "d2-config" && entry.body.is_some()) else {
        let Some(value) = value else { return source.to_owned() };
        let multiline = source[vars_body.clone()].contains('\n');
        let entry = if multiline { format!("d2-config: {{\n  {key}: {value}\n}}") } else { format!("d2-config: {{{key}: {value}}}") };
        return insert(source, vars_body, vars.span.start, &entry);
    };
    let config_body = config.body.clone().unwrap_or_default();
    let in_config = entries(source, config_body.clone());
    let changed = match (in_config.iter().find(|entry| entry.key == key), value) {
        (Some(entry), Some(value)) => splice(source, entry.value.clone(), value),
        (Some(entry), None) => remove(source, entry),
        (None, Some(value)) => insert(source, config_body, config.span.start, &format!("{key}: {value}")),
        (None, None) => return source.to_owned(),
    };
    if value.is_some() {
        return changed;
    }
    prune(&changed)
}

/// `source` with its top-level `direction` set to `direction`, or removed when `None`.
pub fn set_direction(source: &str, direction: Option<&str>) -> String {
    let top = entries(source, 0..source.len());
    match (top.iter().find(|entry| entry.key == DIRECTION), direction) {
        (Some(entry), Some(direction)) => splice(source, entry.value.clone(), direction),
        (Some(entry), None) => remove(source, entry),
        (None, Some(direction)) => {
            // After the Settings When There Are Any, So They Read Together at the Top.
            let at = top.iter().find(|entry| entry.key == "vars").map_or(0, |vars| vars.span.end + usize::from(vars.separated));
            let tail = &source[at..];
            let line = if at > 0 && !source[..at].ends_with('\n') {
                format!("\n{DIRECTION}: {direction}")
            } else {
                format!("{DIRECTION}: {direction}")
            };
            let after = if tail.is_empty() { "" } else { "\n" };
            format!("{}{line}{after}{tail}", &source[..at])
        }
        (None, None) => source.to_owned(),
    }
}

/// Whether `source` holds settings and nothing else.
pub fn settings_only(source: &str) -> bool {
    entries(source, 0..source.len()).iter().all(|entry| entry.key == "vars" || entry.key == DIRECTION)
}

/// The D2 themes a diagram can name, light ones first, by id and name.
pub fn themes() -> Vec<(i64, &'static str)> {
    d2_rs_core::theme::LIGHT_CATALOG.iter().chain(d2_rs_core::theme::DARK_CATALOG).map(|theme| (theme.id, theme.name)).collect()
}

/* === Private Functions === */

/// The entries of the `d2-config` map, if `source` has one.
fn config_entries(source: &str) -> Vec<Entry> {
    let top = entries(source, 0..source.len());
    let Some(vars) = top.into_iter().find(|entry| entry.key == "vars").and_then(|entry| entry.body) else { return Vec::new() };
    let Some(config) = entries(source, vars).into_iter().find(|entry| entry.key == "d2-config").and_then(|entry| entry.body) else {
        return Vec::new();
    };
    entries(source, config)
}

/// Drops a `d2-config` map that no longer holds anything, and then a `vars` map left empty.
fn prune(source: &str) -> String {
    let top = entries(source, 0..source.len());
    let Some(vars) = top.iter().find(|entry| entry.key == "vars") else { return source.to_owned() };
    let Some(vars_body) = vars.body.clone() else { return source.to_owned() };
    if let Some(config) = entries(source, vars_body.clone()).iter().find(|entry| entry.key == "d2-config")
        && config.body.as_ref().is_some_and(|body| blank(&source[body.clone()]))
    {
        return prune(&remove(source, config));
    }
    if blank(&source[vars_body]) {
        return remove(source, vars);
    }
    source.to_owned()
}

/// The top-level entries of `source` within `range`.
fn entries(source: &str, range: Range<usize>) -> Vec<Entry> {
    let bytes = source.as_bytes();
    let mut found = Vec::new();
    let mut start = range.start;
    let mut colon = None;
    let mut comment = None;
    let mut body_start = None;
    let mut body = None;
    let mut depth = 0usize;
    let mut at = range.start;
    // A Comment After an Entry Is Kept With It but Is Not Part of Its Value.
    let finish = |found: &mut Vec<Entry>,
                  start: usize,
                  end: usize,
                  separated: bool,
                  colon: Option<usize>,
                  comment: Option<usize>,
                  body: Option<Range<usize>>| {
        if blank(&source[start..end]) {
            return;
        }
        let content = comment.unwrap_or(end);
        let (key, value) = match colon {
            Some(colon) => (source[start..colon].trim().to_owned(), trimmed(source, colon + 1..content)),
            None => (source[start..content].trim().to_owned(), trimmed(source, start..content)),
        };
        found.push(Entry {
            span: start..end,
            separated,
            key,
            value,
            body,
        });
    };
    while at < range.end {
        match bytes[at] {
            b'#' => {
                if depth == 0 && comment.is_none() {
                    comment = Some(at);
                }
                at = source[at..range.end].find('\n').map_or(range.end, |end| at + end);
                continue;
            }
            b'"' | b'\'' => at = string_end(bytes, at, range.end),
            b'|' => at = block_string_end(source, at, range.end),
            b'{' | b'[' => {
                if depth == 0 && bytes[at] == b'{' && body.is_none() {
                    body_start = Some(at + 1);
                }
                depth += 1;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 && bytes[at] == b'}' && body.is_none() {
                    body = body_start.take().map(|from| from..at);
                }
            }
            b':' if depth == 0 && colon.is_none() => colon = Some(at),
            b'\n' | b';' if depth == 0 => {
                finish(&mut found, start, at, true, colon.take(), comment.take(), body.take());
                body_start = None;
                start = at + 1;
            }
            _ => {}
        }
        at += 1;
    }
    finish(&mut found, start, range.end, false, colon, comment, body);
    found
}

/// The index just past the string opened at `at`, or `end`.
fn string_end(bytes: &[u8], at: usize, end: usize) -> usize {
    let quote = bytes[at];
    let mut index = at + 1;
    while index < end {
        match bytes[index] {
            b'\\' => index += 1,
            byte if byte == quote => return index,
            b'\n' => return index - 1,
            _ => {}
        }
        index += 1;
    }
    end
}

/// The index of the last byte of the block string, such as `|md ... |`, opened at `at`.
fn block_string_end(source: &str, at: usize, end: usize) -> usize {
    let opening: String = source[at..end].chars().take_while(|c| *c == '|' || *c == '`').collect();
    let closing: String = opening.chars().rev().collect();
    let after = at + opening.len();
    source[after..end].find(&closing).map_or(end, |found| after + found + closing.len() - 1)
}

/// `range` without the white space at either end.
fn trimmed(source: &str, range: Range<usize>) -> Range<usize> {
    let text = &source[range.clone()];
    let start = range.start + (text.len() - text.trim_start().len());
    let end = range.end - (text.len() - text.trim_end().len());
    start..end.max(start)
}

/// Whether `text` holds nothing but white space and comments.
fn blank(text: &str) -> bool {
    text.lines().all(|line| {
        let line = line.trim();
        line.is_empty() || line.starts_with('#')
    })
}

/// `text` without the quotes around it.
fn unquote(text: &str) -> &str {
    text.strip_prefix('"').and_then(|text| text.strip_suffix('"')).unwrap_or(text)
}

/// `source` with `range` replaced by `with`.
fn splice(source: &str, range: Range<usize>, with: &str) -> String {
    format!("{}{with}{}", &source[..range.start], &source[range.end..])
}

/// `source` without `entry` and its separator.
fn remove(source: &str, entry: &Entry) -> String {
    let end = entry.span.end + usize::from(entry.separated);
    format!("{}{}", &source[..entry.span.start], &source[end..])
}

/// The indentation of the line holding `at`.
fn indent(source: &str, at: usize) -> &str {
    let line_start = source[..at].rfind('\n').map_or(0, |found| found + 1);
    let line = &source[line_start..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// The indentation of the entries inside the map `body`, whose own entry starts at `owner`.
fn child_indent(source: &str, body: Range<usize>, owner: usize) -> String {
    let first = entries(source, body).into_iter().next().map(|entry| indent(source, entry.value.start).to_owned());
    first.unwrap_or_else(|| format!("{}  ", indent(source, trimmed(source, owner..source.len()).start)))
}

/// `source` with `entry` added at the end of the map `body`, whose own entry starts at `owner`; the
/// lines of a multi-line `entry` after its first are indented as the map's other entries.
fn insert(source: &str, body: Range<usize>, owner: usize, entry: &str) -> String {
    let inside = &source[body.clone()];
    if !inside.contains('\n') {
        let text = inside.trim_end();
        let at = body.start + text.len();
        return if text.trim().is_empty() { splice(source, body, entry) } else { format!("{}; {entry}{}", &source[..at], &source[at..]) };
    }
    let child = child_indent(source, body.clone(), owner);
    // On Its Own Line Before the Closing Brace's Line, or Before the Brace When It Shares a Line.
    let last_line = inside.rfind('\n').map_or(body.start, |found| body.start + found + 1);
    if blank(&source[last_line..body.end]) {
        let entry = entry.replace('\n', &format!("\n{child}"));
        format!("{}{child}{entry}\n{}", &source[..last_line], &source[last_line..])
    } else {
        format!("{}\n{child}{entry}\n{}", &source[..body.end], &source[body.end..])
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_settings_a_source_names() {
        let source =
            "vars: {\n  d2-config: {\n    layout-engine: elk\n    theme-id: 4\n    sketch: true\n  }\n}\ndirection: right\na -> b\n";
        assert_eq!(
            settings(source),
            Settings {
                layout_engine: Some("elk".into()),
                theme_id: Some(4),
                sketch: true,
                direction: Some("right".into()),
            }
        );
        assert_eq!(settings("a -> b"), Settings::default());
        let inline = "vars: {d2-config: {layout-engine: tala; sketch: false}}\nx";
        assert_eq!(settings(inline).layout_engine.as_deref(), Some("tala"));
        assert!(!settings(inline).sketch);
    }

    #[test]
    fn nested_and_commented_entries_are_not_settings() {
        let source = "# direction: left\nbox: {\n  direction: up\n  label: \"a; b: {\"\n}\nnote: |md # direction: up |\n";
        assert_eq!(settings(source), Settings::default());
        let commented = "direction: right # flows across\na";
        assert_eq!(settings(commented).direction.as_deref(), Some("right"));
        assert_eq!(set_direction(commented, Some("left")), "direction: left # flows across\na");
    }

    #[test]
    fn adds_the_settings_maps_when_missing() {
        let source = set_config("a -> b\n", LAYOUT_ENGINE, Some("elk"));
        assert_eq!(source, "vars: {\n  d2-config: {\n    layout-engine: elk\n  }\n}\na -> b\n");
        let source = set_config(&source, SKETCH, Some("true"));
        assert_eq!(source, "vars: {\n  d2-config: {\n    layout-engine: elk\n    sketch: true\n  }\n}\na -> b\n");
        let source = set_config(&source, LAYOUT_ENGINE, Some("tala"));
        assert_eq!(settings(&source).layout_engine.as_deref(), Some("tala"));
        assert!(settings(&source).sketch);
    }

    #[test]
    fn keeps_other_vars_and_config_entries() {
        let source = "vars: {\n  name: Kastalia\n}\na -> b";
        let added = set_config(source, THEME_ID, Some("200"));
        assert_eq!(added, "vars: {\n  name: Kastalia\n  d2-config: {\n    theme-id: 200\n  }\n}\na -> b");
        assert_eq!(set_config(&added, THEME_ID, None), source);
        let inline = "vars: {d2-config: {pad: 4}}\na";
        assert_eq!(set_config(inline, SKETCH, Some("true")), "vars: {d2-config: {pad: 4; sketch: true}}\na");
        let overrides = "vars: {\n  d2-config: {\n    theme-overrides: {\n      B1: \"#123456\"\n    }\n  }\n}\n";
        let set = set_config(overrides, LAYOUT_ENGINE, Some("elk"));
        assert!(set.contains("      B1: \"#123456\"\n    }\n    layout-engine: elk\n  }\n}\n"), "{set}");
    }

    #[test]
    fn removing_the_last_setting_drops_the_maps() {
        let source = set_config("a -> b\n", LAYOUT_ENGINE, Some("elk"));
        assert_eq!(set_config(&source, LAYOUT_ENGINE, None), "a -> b\n");
        assert_eq!(set_config("a -> b", SKETCH, None), "a -> b");
    }

    #[test]
    fn sets_and_clears_the_direction() {
        assert_eq!(set_direction("a -> b", Some("right")), "direction: right\na -> b");
        assert_eq!(set_direction("direction: right\na -> b", Some("left")), "direction: left\na -> b");
        assert_eq!(set_direction("direction: right\na -> b", None), "a -> b");
        let configured = set_config("a -> b", SKETCH, Some("true"));
        let directed = set_direction(&configured, Some("up"));
        assert!(directed.ends_with("}\ndirection: up\na -> b"), "{directed}");
        assert_eq!(set_direction("", Some("right")), "direction: right");
    }

    #[test]
    fn lists_the_themes() {
        let themes = themes();
        assert_eq!(themes[0], (0, "Neutral Default"));
        assert!(themes.iter().any(|(id, _)| *id == 200));
    }
}
