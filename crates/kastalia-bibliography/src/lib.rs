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
pub use hayagriva::{Entry, types::EntryType};
pub use snippet::cited_keys;
pub use yaml::{Added, append, merge};

/* === Imports === */

use hayagriva::{Library, io};

/* === Structs === */

#[derive(Clone, Debug, Default)]
pub struct Bibliography {
    pub problems: Vec<Problem>,
    library: Library,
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

impl Bibliography {
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.library.keys()
    }

    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.library.iter()
    }

    pub fn get(&self, key: &str) -> Option<&Entry> {
        self.library.get(key)
    }

    /// Just the literal citations in a Typst block, excluding local labels.
    pub fn for_snippet(&self, source: &str) -> Result<Option<String>, Error> {
        if self.library.iter().next().is_none() {
            return Ok(None);
        }
        self.subset(cited_keys(source).iter().map(String::as_str))
    }

    /// One native Hayagriva document for Typst.
    pub fn yaml(&self) -> Result<String, Error> {
        write(&self.library)
    }

    /// Just the known keys in a snippet, without duplicates.
    pub fn subset<'a>(&self, keys: impl IntoIterator<Item = &'a str>) -> Result<Option<String>, Error> {
        let entries: Library = keys.into_iter().filter_map(|key| self.library.get(key).cloned()).collect();
        (!entries.is_empty()).then(|| write(&entries)).transpose()
    }
}

/* === Public Functions === */

/// Whether Typst reads the entire key after an `@` in markup.
pub fn valid_key(key: &str) -> bool {
    key.chars().next().is_some_and(typst_syntax::is_id_continue)
        && typst_syntax::is_valid_label_literal_id(key)
        && !key.ends_with(['.', ':'])
}

/// A single-entry Hayagriva map.
pub fn entry_yaml(entry: &Entry) -> Result<String, Error> {
    let mut library = Library::new();
    library.push(entry);
    write(&library)
}

/// Reads a file's text given its name or extension. BibLaTeX errors carry byte spans.
pub fn import(name: &str, text: &str) -> Result<Import, Error> {
    let extension = name.rsplit('.').next().unwrap_or_default();
    let library = match extension.to_ascii_lowercase().as_str() {
        "yaml" | "yml" => yaml::parse(text)?,
        "bib" => io::from_biblatex_str(text).map_err(|errors| {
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
        })?,
        _ => return Err(Error::Format),
    };
    Ok(Import {
        explicit: library.keys().filter(|key| !valid_key(key)).map(str::to_owned).collect(),
        entries: library.into_iter().collect(),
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
