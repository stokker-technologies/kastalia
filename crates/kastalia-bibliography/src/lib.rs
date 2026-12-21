/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Hayagriva sources, manual entry, text import and CSL formatting.

/* === Modules === */

mod citation;
mod draft;
mod snippet;
mod yaml;

/* === Re-Exports === */

pub use citation::{Citation, Cited, DEFAULT_STYLE, Form, Reference, Run, Style};
pub use draft::{Draft, Field, FieldError, suggest_key};
pub use hayagriva::types::EntryType;
pub use snippet::cited_keys;
pub use yaml::{Added, append, merge, source_keys};

/* === Imports === */

use std::collections::{HashMap, HashSet};

use hayagriva::{Library, io};
use kastalia_domain::markup::{self, InlineKind};
use sha2::{Digest, Sha256};

/* === Structs === */

#[derive(Clone, Debug, Default)]
pub struct Bibliography {
    pub problems: Vec<Problem>,
    entries: Vec<Entry>,
    index: HashMap<String, usize>,
}

/// A native entry with the original mapping when it came from YAML.
/// Keep the parsed fields immutable so they cannot diverge from the text.
#[derive(Clone, Debug)]
pub struct Entry {
    inner: hayagriva::Entry,
    source: Option<String>,
    fingerprint: [u8; 32],
}

/// A one-based source location when the parser can identify one.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{message}")]
pub struct Problem {
    pub key: Option<String>,
    pub line: Option<usize>,
    pub message: String,
}

/// Sources ready to add. Keys in `explicit` need Typst's `cite(label("…"))` form.
#[derive(Debug)]
pub struct Import {
    pub entries: Vec<Entry>,
    pub explicit: Vec<String>,
}

/* === Enums === */

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("expected a .bib, .yml or .yaml bibliography")]
    Format,

    #[error("{0}")]
    Parse(String),

    #[error("writing Hayagriva YAML: {0}")]
    Write(String),
}

/* === Implementations === */

impl Entry {
    pub fn new(key: &str, kind: EntryType) -> Self {
        hayagriva::Entry::new(key, kind).into()
    }

    fn with_source(inner: hayagriva::Entry, source: Option<String>) -> Self {
        let fingerprint = source.as_deref().map(|text| Sha256::digest(text).into()).unwrap_or_default();
        Self { inner, source, fingerprint }
    }
}

impl From<hayagriva::Entry> for Entry {
    fn from(inner: hayagriva::Entry) -> Self {
        Self::with_source(inner, None)
    }
}

impl std::ops::Deref for Entry {
    type Target = hayagriva::Entry;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
    }
}

impl Bibliography {
    fn push(&mut self, entry: hayagriva::Entry, source: &str) {
        self.index.insert(entry.key().to_owned(), self.entries.len());
        self.entries.push(Entry::with_source(entry, Some(source.to_owned())));
    }

    /// Hash of the written entry, computed once while loading the project.
    pub fn fingerprint(&self, key: &str) -> Option<[u8; 32]> {
        self.get(key).map(|entry| entry.fingerprint)
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| entry.key())
    }

    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter()
    }

    pub fn get(&self, key: &str) -> Option<&Entry> {
        self.index.get(key).map(|&index| &self.entries[index])
    }

    /// Just the literal citations in a Typst block, excluding local labels.
    pub fn for_snippet(&self, source: &str) -> Result<Option<String>, Error> {
        if self.entries.is_empty() {
            return Ok(None);
        }
        self.subset(cited_keys(source).iter().map(String::as_str))
    }

    /// One native Hayagriva document for Typst.
    pub fn yaml(&self) -> Result<String, Error> {
        Ok(self.subset(self.keys())?.unwrap_or_else(|| "{}\n".into()))
    }

    /// Just the known keys in a snippet, without duplicates.
    pub fn subset<'a>(&self, keys: impl IntoIterator<Item = &'a str>) -> Result<Option<String>, Error> {
        let mut text = String::new();
        let mut seen = HashSet::new();
        for key in keys {
            if seen.insert(key)
                && let Some(entry) = self.get(key)
            {
                yaml::join(&mut text, entry.source.as_deref().expect("bibliography entries have source text"));
            }
        }
        Ok((!text.is_empty()).then_some(text))
    }
}

/* === Public Functions === */

/// Whether Typst reads the entire key after an `@` in markup.
pub fn valid_key(key: &str) -> bool {
    key.chars().next().is_some_and(typst_syntax::is_id_continue)
        && typst_syntax::is_valid_label_literal_id(key)
        && !key.ends_with(['.', ':'])
}

/// The short form only when the outline reads the entire key as one label.
/// Otherwise use Typst's explicit `#cite(label("…"))`.
pub fn at_form(key: &str) -> Option<String> {
    if !valid_key(key) {
        return None;
    }
    let text = format!("@{key}");
    let runs = markup::parse(&text);
    let [run] = runs.as_slice() else { return None };
    matches!(&run.kind, InlineKind::Label { name, custom: false } if name == key).then_some(text)
}

/// A single-entry Hayagriva map.
pub fn entry_yaml(entry: &Entry) -> Result<String, Error> {
    if let Some(source) = &entry.source {
        return Ok(source.clone());
    }
    let mut library = Library::new();
    library.push(entry);
    write(&library)
}

/// Reads a file's text given its name or extension. BibLaTeX errors carry byte spans.
pub fn import(name: &str, text: &str) -> Result<Import, Error> {
    let extension = name.rsplit('.').next().unwrap_or_default();
    let entries: Vec<Entry> = match extension.to_ascii_lowercase().as_str() {
        "yaml" | "yml" => yaml::read_entries(text)?,
        "bib" => io::from_biblatex_str(text)
            .map_err(|errors| {
                let messages = errors
                    .iter()
                    .map(|error| {
                        let start = match error {
                            io::BibLaTeXError::Parse(e) => e.span.start,
                            io::BibLaTeXError::Type(e) => e.span.start,
                        };
                        if let Some(prefix) = text.as_bytes().get(..start) {
                            let line = 1 + prefix.iter().filter(|&&byte| byte == b'\n').count();
                            format!("line {line}: {error}")
                        } else {
                            error.to_string()
                        }
                    })
                    .collect::<Vec<_>>();
                Error::Parse(messages.join("\n"))
            })?
            .into_iter()
            .map(Entry::from)
            .collect(),
        _ => return Err(Error::Format),
    };
    if entries.iter().any(|entry| entry.key().is_empty()) {
        return Err(Error::Parse("empty bibliography key".into()));
    }
    Ok(Import {
        explicit: entries.iter().map(|entry| entry.key()).filter(|key| !valid_key(key)).map(str::to_owned).collect(),
        entries,
    })
}

/* === Private Functions === */

fn write(library: &Library) -> Result<String, Error> {
    io::to_yaml_str(library).map_err(|error| Error::Write(error.to_string()))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_forms_must_round_trip_through_outline_markup() {
        for key in ["42", "e\u{301}", "a/b", "k.", "k[other]", ""] {
            assert_eq!(at_form(key), None, "{key}");
        }
        for key in ["élève", "smith2020", "a:b.c"] {
            assert_eq!(at_form(key), Some(format!("@{key}")));
        }
    }

    #[test]
    fn keys_match_typst() {
        for key in ["-", "42", "a:b.c", "a..b", "élève", "e\u{301}", "_", "a:", "a.:", ".a", ":a", "", "a/b", "a b"] {
            let parsed = typst_syntax::parse(&format!("@{key}"));
            let target = parsed.children().find_map(|node| node.cast::<typst_syntax::ast::Ref>()).map(|r| r.target());
            assert_eq!(valid_key(key), target == Some(key), "{key}");
        }
    }

    #[test]
    fn imports_native_sources() {
        let bib = import("works.bib", "@article{diaz, author={Díaz, María}, title={Luz}, journal={Sol}, year={2020}}").unwrap();
        let entry = &bib.entries[0];
        assert_eq!(entry.authors().unwrap()[0].name, "Díaz");
        assert_eq!(*entry.parents()[0].entry_type(), EntryType::Periodical);
        let yaml = entry_yaml(entry).unwrap();
        assert_eq!(import("yml", &yaml).unwrap().entries, bib.entries);
        let other = import("works.yaml", "a/b: {type: book}").unwrap();
        assert_eq!(other.explicit, ["a/b"]);
        assert_eq!(other.entries[0].key(), "a/b");
        assert!(import("bib", "\n@book{oops, title = }").unwrap_err().to_string().contains("line 2"));
        assert!(import("yml", "bad:\n  title: Missing type").unwrap_err().to_string().contains("line 2"));
    }
}
