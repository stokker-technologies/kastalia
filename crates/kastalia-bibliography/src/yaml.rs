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

use hayagriva::{Library, io};
use std::collections::{BTreeMap, HashSet};
use yaml_rust2::parser::{Event, Parser};
use yaml_rust2::scanner::Marker;

use crate::{Bibliography, Entry, Error, Problem, entry_yaml};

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
        let error = match read_entries(text) {
            Ok(entries) => {
                let index = entries.iter().enumerate().map(|(i, entry)| (entry.key().to_owned(), i)).collect();
                return Self { entries, index, problems: Vec::new() };
            }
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
            if key.is_empty() {
                problem(part.line, "empty bibliography key".into());
                continue;
            }
            if !seen.insert(key.clone()) {
                problem(part.line, format!("duplicate key {key}"));
            }
            match io::from_yaml_str(part.text) {
                Ok(entries) => {
                    for entry in entries {
                        if entry.key() == key && result.get(&key).is_none() {
                            result.push(entry, part.text);
                        }
                    }
                }
                Err(e) => problem(part.line + e.location().map_or(0, |loc| loc.line() - 1), e.to_string()),
            }
        }
        if result.problems.is_empty() {
            let line = io::from_yaml_str(text).err().and_then(|e| e.location().map(|loc| loc.line()));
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

/// Reserve top-level source names during graph upgrades, before the project
/// pass builds the full Hayagriva index. Include damaged entries conservatively.
pub fn source_keys(text: &str) -> HashSet<String> {
    parts(text).into_iter().map(|part| part.key).collect()
}

/// Extend an ordinary block map without rewriting a single byte of its existing text.
pub fn append(text: &str, entries: impl IntoIterator<Item = Entry>) -> Result<(String, Added), Error> {
    let mut library = parse(text)?;
    let mut updated = text.to_owned();
    let mut report = Added::default();
    for entry in entries {
        let key = entry.key().to_owned();
        if key.is_empty() {
            return Err(Error::Write("empty bibliography key".into()));
        }
        match library.get(&key) {
            Some(old) if old == &entry.inner => report.identical.push(key),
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
        && (base.is_empty() || base.ends_with('\n') || [a, b].iter().all(|tail| tail.starts_with('\n') || tail.starts_with("\r\n")))
        && left.len() > original.len()
        && right.len() > original.len()
    {
        for text in [a, b] {
            if !text.trim().is_empty() && parse(text).ok()?.keys().any(|key| original.get(key).is_some()) {
                return None;
            }
        }
        let mut combined = theirs.to_owned();
        join(&mut combined, a);
        if let Ok(all) = parse(&combined)
            && all.keys().all(|key| left.get(key).is_some() || right.get(key).is_some())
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
    let library = io::from_yaml_str(text).map_err(|e| Error::Parse(e.to_string()))?;
    if library.get("").is_some() {
        let line = parts(text).into_iter().find(|part| part.key.is_empty()).map(|part| format!(" at line {}", part.line));
        return Err(Error::Parse(format!("empty bibliography key{}", line.unwrap_or_default())));
    }
    Ok(library)
}

/// Retain the original mapping. Hayagriva's serializer can change the
/// interpretation of a name containing a comma.
pub(crate) fn read_entries(text: &str) -> Result<Vec<Entry>, Error> {
    let library = parse(text)?;
    let parts = parts(text);
    if !library.keys().eq(parts.iter().map(|part| part.key.as_str())) {
        return Err(Error::Parse("cannot isolate bibliography entries in this YAML document".into()));
    }
    Ok(library.into_iter().zip(parts).map(|(entry, part)| Entry::with_source(entry, Some(part.text.to_owned()))).collect())
}

pub(crate) fn join(out: &mut String, more: &str) {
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
    let lines = line_starts(text);
    let offset_of = |mark: Marker| offset_of(text, &lines, mark);
    let mut flow = false;
    let mut end = text.len();
    loop {
        let Ok((event, mark)) = parser.next_token() else {
            // A syntax error can stop the event stream before the next entry.
            // Recover only independent, unindented mapping keys.
            let mut offset = 0;
            for (index, line) in text.split_inclusive('\n').enumerate() {
                if !line.starts_with(char::is_whitespace) && line.contains(':') && starts.last().is_none_or(|(start, _, _)| offset > *start)
                {
                    let mut next = Parser::new(line.chars());
                    if matches!(next.next_token(), Ok((Event::StreamStart, _)))
                        && matches!(next.next_token(), Ok((Event::DocumentStart, _)))
                        && matches!(next.next_token(), Ok((Event::MappingStart(..), _)))
                        && let Ok((Event::Scalar(key, ..), mark)) = next.next_token()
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
            Event::StreamEnd => break,
            Event::DocumentEnd => {
                if !flow
                    && let Some(offset) = offset_of(mark)
                    && text[offset..].starts_with('.')
                {
                    end = offset;
                }
                break;
            }
            Event::MappingEnd if depth == 1 && flow => {
                if let Some(offset) = offset_of(mark) {
                    end = offset;
                }
                break;
            }
            Event::MappingStart(..) | Event::SequenceStart(..) => {
                if depth == 0 {
                    flow = offset_of(mark).is_some_and(|offset| text[offset..].starts_with('{'));
                } else if depth == 1 {
                    key = !key;
                }
                depth += 1;
            }
            Event::MappingEnd | Event::SequenceEnd => depth = depth.saturating_sub(1),
            Event::Scalar(value, ..) if depth == 1 => {
                if key
                    && let Some(start) = offset_of(mark)
                    && starts.last().is_none_or(|(last, _, _)| start > *last)
                {
                    starts.push((start, mark.line(), value));
                }
                key = !key;
            }
            Event::Alias(_) if depth == 1 => key = !key,
            _ => {}
        }
    }
    let mut result = Vec::new();
    for (start, line, key) in starts.into_iter().rev() {
        let mut raw = &text[start..end];
        if flow {
            raw = raw.trim_end().strip_suffix(',').unwrap_or(raw);
        }
        result.push(Part { key, line, text: raw });
        end = start;
    }
    result.reverse();
    result
}

/// The byte offset at which each line of `text` starts.
fn line_starts(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let breaks = bytes.iter().enumerate().filter(|&(index, &byte)| byte == b'\n' || byte == b'\r' && bytes.get(index + 1) != Some(&b'\n'));
    std::iter::once(0).chain(breaks.map(|(index, _)| index + 1)).collect()
}

/// The byte offset of a parser mark. It goes by line and column because the mark's index counts
/// characters, except in block scalars, where it counts bytes and shifts everything after them.
fn offset_of(text: &str, lines: &[usize], mark: Marker) -> Option<usize> {
    let start = *lines.get(mark.line().checked_sub(1)?)?;
    text[start..].char_indices().nth(mark.col()).map(|(offset, _)| start + offset)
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
        let (text, report) = append(old, read_entries("z: {type: Book}\na: {type: Book}\nb: {type: Book}").unwrap()).unwrap();
        assert!(text.starts_with(old));
        assert_eq!(report.added, ["b"]);
        assert_eq!(report.identical, ["z"]);
        assert_eq!(report.refused, ["a"]);
    }

    #[test]
    fn never_splice_a_continued_comment_into_a_live_entry() {
        let base = "a: {type: Book}\n# ";
        let ours = format!("{base}draft: {{type: Book}}\nb: {{type: Book}}\n");
        let theirs = format!("{base}\nc: {{type: Book}}\n");
        for (left, right) in [(&ours, &theirs), (&theirs, &ours)] {
            if let Some(bytes) = merge(Some(base.as_bytes()), Some(left.as_bytes()), Some(right.as_bytes())) {
                let text = std::str::from_utf8(&bytes).unwrap();
                assert!(text.contains("# draft:"));
                let entries = parse(text).unwrap();
                assert_eq!(entries.len(), 3);
                assert!(entries.get("draft").is_none());
            }
        }
    }

    #[test]
    fn imported_and_cited_organization_keeps_its_written_name() {
        let text = "acme: {type: Book, author: {name: \"Acme, Inc.\"}}\n";
        let bib = Bibliography::read(text);
        assert_eq!(bib.for_snippet("@acme @acme").unwrap().as_deref(), Some(text));
        let wrapped = format!("# sources\n{{other: {{type: Web}}, {}}} # end\n", text.trim_end());
        let flow = Bibliography::read(&wrapped);
        assert_eq!(flow.for_snippet("@acme").unwrap().as_deref(), Some(text.trim_end()));
        let entries = crate::import("sources.yml", text).unwrap().entries;
        let (updated, _) = append("# keep\n", entries).unwrap();
        assert_eq!(updated, format!("# keep\n{text}"));
    }

    #[test]
    fn accented_block_text_does_not_shift_later_entries() {
        let first = "a:\n  type: Book\n  abstract: |\n    Größe, élève, 北京 and more text past the parser's buffer\n";
        let second = "b: {type: Web}\n";
        let third = "c: {type: Report}\n";
        let bib = Bibliography::read(&format!("{first}{second}{third}"));
        assert_eq!(bib.for_snippet("@b").unwrap().as_deref(), Some(second));
        assert_eq!(bib.for_snippet("@a").unwrap().as_deref(), Some(first));
        assert_eq!(bib.for_snippet("@c").unwrap().as_deref(), Some(third));
    }

    #[test]
    fn empty_keys_are_not_typst_sources() {
        let text = "ok: {type: Web}\n\"\": {type: Book}\n";
        assert!(crate::import("sources.yml", text).is_err());
        let bib = Bibliography::read(text);
        assert_eq!(bib.keys().collect::<Vec<_>>(), ["ok"]);
        assert_eq!(bib.problems[0].line, Some(2));
        assert_eq!(bib.problems[0].key.as_deref(), Some(""));
        assert!(append("", [Entry::new("", crate::EntryType::Book)]).is_err());
        assert!(append(text, []).is_err());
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
