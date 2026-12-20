/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Parse with Hayagriva. Use YAML events only to locate the original text of individual entries.

/* === Imports === */

use hayagriva::{Entry, Library, io};
use std::collections::{BTreeMap, HashSet};
use yaml_rust::parser::{Event, Parser};

use crate::{Bibliography, Error, Problem, entry_yaml};

/* === Structs === */

/// Outcome of adding sources, in input order.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Added {
    pub added: Vec<String>,
    pub identical: Vec<String>,
    pub refused: Vec<String>,
}

struct Part<'a> {
    key: String,
    line: usize,
    text: &'a str,
}

/* === Implementations === */

impl Bibliography {
    /// Read a single document. Keep the first usable definition of each key.
    pub fn read(text: &str) -> Self {
        let error = match parse(text) {
            Ok(library) => return Self { library, problems: Vec::new() },
            Err(e) => e,
        };
        let mut result = Self::default();
        let mut seen = HashSet::new();
        for part in parts(text) {
            let key = part.key;
            let mut problem = |line, message| {
                result.problems.push(Problem {
                    key: Some(key.clone()),
                    line: Some(line),
                    message,
                })
            };
            if !seen.insert(key.clone()) {
                problem(part.line, format!("duplicate key {key}"));
            }
            match io::from_yaml_str(part.text) {
                Ok(entries) => {
                    for entry in entries {
                        if result.library.get(entry.key()).is_none() {
                            result.library.push(&entry);
                        }
                    }
                }
                Err(e) => problem(part.line + e.location().map_or(0, |loc| loc.line() - 1), e.to_string()),
            }
        }
        if result.problems.is_empty() {
            let line = io::from_yaml_str(text).unwrap_err().location().map(|loc| loc.line());
            result.problems.push(Problem {
                key: None,
                line,
                message: error.to_string(),
            });
        }
        result
    }
}

/* === Public Functions === */

/// Extend an ordinary block map without rewriting a single byte of its existing text.
pub fn append(text: &str, entries: impl IntoIterator<Item = Entry>) -> Result<(String, Added), Error> {
    let mut library = parse(text)?;
    let mut updated = text.to_owned();
    let mut report = Added::default();
    for entry in entries {
        let key = entry.key().to_owned();
        match library.get(&key) {
            Some(old) if old == &entry => report.identical.push(key),
            Some(_) => report.refused.push(key),
            None => {
                join(&mut updated, &entry_yaml(&entry)?);
                report.added.push(key);
                library.push(&entry);
            }
        }
    }
    if !report.added.is_empty() && parse(&updated)? != library {
        return Err(Error::Write("appending would change an entry".into()));
    }
    Ok((updated, report))
}

/// Combine independent edits without serializing the original entries. An ambiguous
/// mapping, reorder, conflicting edit or changed interpretation requires a conflict copy.
pub fn merge(base: Option<&[u8]>, ours: Option<&[u8]>, theirs: Option<&[u8]>) -> Option<Vec<u8>> {
    let base = std::str::from_utf8(base.unwrap_or_default()).ok()?;
    let ours = std::str::from_utf8(ours?).ok()?;
    let theirs = std::str::from_utf8(theirs?).ok()?;
    let original = parse(base).ok()?;
    let left = parse(ours).ok()?;
    let right = parse(theirs).ok()?;

    // Appends preserve even comments between the last entry and the new keys.
    if let (Some(a), Some(b)) = (ours.strip_prefix(base), theirs.strip_prefix(base))
        && left.keys().count() > original.keys().count()
        && right.keys().count() > original.keys().count()
    {
        for text in [a, b] {
            if !text.trim().is_empty() && parse(text).ok()?.keys().any(|key| original.get(key).is_some()) {
                return None;
            }
        }
        let mut combined = theirs.to_owned();
        join(&mut combined, a);
        if let Ok(all) = parse(&combined)
            && left.iter().chain(right.iter()).all(|entry| all.get(entry.key()) == Some(entry))
        {
            return Some(combined.into_bytes());
        }
    }

    let (header, before) = split(base, &original)?;
    let (a, local) = split(ours, &left)?;
    let (b, remote) = split(theirs, &right)?;
    let mut output = select(header, a, b)?.to_owned();
    let mut expected = Library::new();
    let mut seen = HashSet::new();
    for key in right.keys().chain(left.keys()).chain(original.keys()) {
        if !seen.insert(key) {
            continue;
        }
        let entry = select(original.get(key), left.get(key), right.get(key))?;
        let raw = select(before.get(key), local.get(key), remote.get(key))?;
        match (raw, entry) {
            (Some(raw), Some(entry)) => {
                join(&mut output, raw);
                expected.push(entry);
            }
            (None, None) => {}
            _ => return None,
        }
    }
    // Do not silently undo a reordering or move a key past a comment.
    for side in [&left, &right] {
        if !side.keys().filter(|key| expected.get(key).is_some()).eq(expected.keys().filter(|key| side.get(key).is_some())) {
            return None;
        }
    }
    (parse(&output).ok()? == expected).then(|| output.into_bytes())
}

/* === Private Functions === */

pub(crate) fn parse(text: &str) -> Result<Library, Error> {
    if text.lines().all(|line| line.trim().is_empty() || line.trim_start().starts_with('#')) {
        return Ok(Library::new());
    }
    io::from_yaml_str(text).map_err(|e| Error::Parse(e.to_string()))
}

fn join(out: &mut String, more: &str) {
    if !out.is_empty() && !out.ends_with('\n') && !more.starts_with('\n') {
        out.push('\n');
    }
    out.push_str(more);
}

fn select<T: PartialEq>(base: T, ours: T, theirs: T) -> Option<T> {
    if ours == base || ours == theirs {
        Some(theirs)
    } else if theirs == base {
        Some(ours)
    } else {
        None
    }
}

fn split<'a>(text: &'a str, library: &Library) -> Option<(&'a str, BTreeMap<String, &'a str>)> {
    let parts = parts(text);
    if !library.keys().eq(parts.iter().map(|part| part.key.as_str())) {
        return None;
    }
    let mut offset = text.len();
    let mut entries = BTreeMap::new();
    for part in parts.into_iter().rev() {
        offset = offset.checked_sub(part.text.len())?;
        if !text.get(offset..)?.starts_with(part.text) || offset > 0 && !text[..offset].ends_with('\n') {
            return None;
        }
        entries.insert(part.key, part.text);
    }
    Some((&text[..offset], entries))
}

fn parts(text: &str) -> Vec<Part<'_>> {
    let mut parser = Parser::new(text.chars());
    let mut depth = 0usize;
    let mut key = true;
    let mut starts = Vec::new();
    let mut chars = text.char_indices();
    let mut consumed = 0;
    loop {
        let Ok((event, mark)) = parser.next() else {
            // A syntax error can stop the event stream before the next entry.
            // Recover only independent, unindented mapping keys.
            let mut offset = 0;
            for (index, line) in text.split_inclusive('\n').enumerate() {
                if !line.starts_with(char::is_whitespace) && line.contains(':') && starts.last().is_none_or(|(start, _, _)| offset > *start)
                {
                    let mut next = Parser::new(line.chars());
                    if matches!(next.next(), Ok((Event::StreamStart, _)))
                        && matches!(next.next(), Ok((Event::DocumentStart, _)))
                        && matches!(next.next(), Ok((Event::MappingStart(_), _)))
                        && let Ok((Event::Scalar(key, ..), mark)) = next.next()
                        && mark.col() == 0
                    {
                        starts.push((offset, index + 1, key));
                    }
                }
                offset += line.len();
            }
            break;
        };
        match event {
            Event::StreamEnd | Event::DocumentEnd => break,
            Event::MappingStart(_) | Event::SequenceStart(_) => {
                if depth == 1 {
                    key = !key;
                }
                depth += 1;
            }
            Event::MappingEnd | Event::SequenceEnd => depth = depth.saturating_sub(1),
            Event::Scalar(value, ..) if depth == 1 => {
                if key && mark.index() >= consumed {
                    if let Some((start, _)) = chars.nth(mark.index() - consumed) {
                        starts.push((start, mark.line(), value));
                    }
                    consumed = mark.index() + 1;
                }
                key = !key;
            }
            Event::Alias(_) if depth == 1 => key = !key,
            _ => {}
        }
    }
    let mut end = text.len();
    let mut result = Vec::new();
    let flow = text.trim_start().starts_with('{');
    for (start, line, key) in starts.into_iter().rev() {
        let mut raw = &text[start..end];
        if flow {
            raw = raw.trim_end().strip_suffix(if end == text.len() { '}' } else { ',' }).unwrap_or(raw);
        }
        result.push(Part { key, line, text: raw });
        end = start;
    }
    result.reverse();
    result
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_read_and_duplicates() {
        let text = "# Sources\na: {type: Book}\nbad: {type: nonsense}\na: {type: Web}\nc: {type: Book}\n";
        let bib = Bibliography::read(text);
        assert_eq!(bib.keys().collect::<Vec<_>>(), ["a", "c"]);
        assert_eq!(
            bib.problems.iter().map(|p| (p.key.as_deref(), p.line)).collect::<Vec<_>>(),
            [(Some("bad"), Some(3)), (Some("a"), Some(4))]
        );
        assert!(append(text, []).is_err());
    }

    #[test]
    fn append_preserves_bytes_and_reports_collisions() {
        let old = "# hand edited\r\nz: {type: Book}   # keep\r\na: {type: Web}";
        let (text, report) = append(old, parse("z: {type: Book}\na: {type: Book}\nb: {type: Book}").unwrap()).unwrap();
        assert!(text.starts_with(old));
        assert_eq!(report.added, ["b"]);
        assert_eq!(report.identical, ["z"]);
        assert_eq!(report.refused, ["a"]);
    }

    #[test]
    fn independent_changes_and_conflicts() {
        let base = b"# keep\na: {type: Book}\nb: {type: Book}\n";
        let ours = b"# keep\na: {type: Web}\nb: {type: Book}\n";
        let theirs = b"# keep\na: {type: Book}\nb: {type: Report}\n";
        let result = merge(Some(base), Some(ours), Some(theirs)).unwrap();
        assert_eq!(result, b"# keep\na: {type: Web}\nb: {type: Report}\n");
        assert!(merge(Some(base), Some(ours), Some(b"a: {type: Tweet}")).is_none());
        assert!(merge(None, Some(ours), Some(b"oops: [")).is_none());
    }

    #[test]
    fn malformed_middle_and_reordered_entries() {
        let bib = Bibliography::read("a: {type: Book}\nbad: [\nc: {type: Web}\n");
        assert!(bib.get("a").is_some() && bib.get("c").is_some());
        assert_eq!(bib.problems[0].key.as_deref(), Some("bad"));
        let base = b"a: {type: Book}\nb: {type: Book}\n";
        let reordered = b"b: {type: Book}\na: {type: Book}\n";
        let changed = b"a: {type: Web}\nb: {type: Book}\n";
        assert!(merge(Some(base), Some(reordered), Some(changed)).is_none());
    }
}
