/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Slash commands and setup for Anki note kinds.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashSet;
use std::io;
use std::path::Path;

// Third Party Imports
use typst_syntax::ast::{AstNode, Expr, LetBinding, ModuleImport, Param};
use typst_syntax::{DiagSpanKind, LinkedNode, Source, VirtualPath};

// Local Imports
use crate::{ANKI, ANKI_STARTER, LIB, MAX_BYTES, Result, Snippet, Snippets, Stamp, atomic, destination, read_file, scaffold, stage};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Changes made by [`start_anki`] in the graph's Typst folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StartAnki {
    /// Wrote the starter kinds to a new `anki.typ`.
    pub created: bool,

    /// Appended the import to `lib.typ`.
    pub imported: bool,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Install the starter if missing and add an import unless the library already has one.
pub fn start_anki(graph_folder: &Path) -> Result<StartAnki> {
    let module = destination(graph_folder, ANKI)?;
    let library = destination(graph_folder, LIB)?;
    if !library.try_exists()? {
        scaffold(graph_folder)?;
    }

    let mut stamp = Stamp::default();
    stamp.record(&library)?;
    let mut text = String::from_utf8(read_file(&library, MAX_BYTES)?).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let created = !module.try_exists()?;
    if created {
        atomic(&module, ANKI_STARTER.as_bytes())?;
    }
    let imported = !imports_anki(&text);
    if imported {
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        if !text.is_empty() && !text.ends_with('\n') {
            text.push_str(newline);
        }
        text.push_str(&format!("#import \"{ANKI}\": *"));
        text.push_str(newline);
        let file = stage(&library, text.as_bytes())?;
        if !stamp.current() {
            return Err(io::Error::other("lib.typ changed during Anki setup").into());
        }
        file.persist(&library).map_err(|error| error.error)?;
    }
    Ok(StartAnki { created, imported })
}

/* === Private Functions === */

fn imports_anki(text: &str) -> bool {
    // The scaffold includes a commented example. Only a real import counts.
    typst_syntax::parse(text).children().filter_map(|node| node.cast::<ModuleImport>()).any(|import| {
        let Expr::Str(path) = import.source() else { return false };
        VirtualPath::new(path.get()).is_ok_and(|path| path.get_without_slash() == ANKI)
    })
}

pub(super) fn read(bytes: &[u8]) -> Snippets {
    let mut cards = Snippets::default();
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => {
            let line = 1 + bytes[..error.valid_up_to()].iter().filter(|&&byte| byte == b'\n').count();
            cards.problems.push(format!("{ANKI}: line {line}: {error}"));
            return cards;
        }
    };
    let source = Source::detached(text);
    if let Some(error) = source.root().errors_and_warnings().0.first() {
        let range = match error.span.get() {
            DiagSpanKind::Number { num, sub_range, .. } => source.range(num, sub_range),
            DiagSpanKind::Range { range, .. } => Some(range),
            DiagSpanKind::Detached => None,
        };
        let line = 1 + range.and_then(|range| source.lines().byte_to_line(range.start)).unwrap_or_default();
        cards.problems.push(format!("{ANKI}: line {line}: {}", error.message));
        return cards;
    }

    let mut prefixes = HashSet::new();
    let mut titles = HashSet::new();
    for node in LinkedNode::new(source.root()).children() {
        let Some(Expr::Closure(function)) = node.get().cast::<LetBinding>().and_then(|binding| binding.init()) else { continue };
        let Some(name) = function.name() else { continue };
        let prefix = name.as_str();
        if prefix.starts_with('_') || !prefixes.insert(prefix) {
            continue;
        }
        let comment = comment_above(&source, node.offset());
        let name = comment.clone().unwrap_or_else(|| title(prefix));
        if !titles.insert(name.clone()) {
            continue;
        }
        let mut body = format!("#{prefix}");
        let mut number = 0;
        for param in function.params().children() {
            if let Param::Pos(pattern) = param {
                number += 1;
                placeholder(&mut body, number, &pattern.to_untyped().full_text());
            }
        }
        if number == 0 {
            body.push_str("()");
        }
        cards.list.push(Snippet {
            name,
            prefixes: vec![prefix.to_owned()],
            body,
            description: Some(comment.unwrap_or_else(|| ANKI.to_owned())),
        });
    }
    cards
}

fn comment_above(source: &Source, offset: usize) -> Option<String> {
    let lines = source.lines();
    let line = lines.byte_to_line(offset)?;
    if source.text()[lines.line_to_byte(line)?..offset].trim() != "#" {
        return None;
    }
    let mut first = None;
    for index in (0..line).rev() {
        let text = source.text()[lines.line_to_range(index)?].trim();
        let Some(comment) = text.strip_prefix("//") else { break };
        first = Some(comment.trim());
    }
    first.filter(|s| !s.is_empty()).map(|s| s.chars().take(80).collect())
}

fn title(prefix: &str) -> String {
    prefix
        .split(['-', '_'])
        .filter_map(|word| {
            let mut chars = word.chars();
            Some(format!("{}{}", chars.next()?.to_uppercase(), chars.as_str()))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn placeholder(body: &mut String, number: usize, text: &str) {
    body.push_str(&format!("[${{{number}:"));
    for c in text.chars() {
        if matches!(c, '$' | '}' | '\\') {
            body.push('\\');
        }
        body.push(c);
    }
    body.push_str("}]");
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expand;

    #[test]
    fn library_imports() {
        assert!(imports_anki(r#"#import "./anki.typ" as cards"#));
        assert!(imports_anki(r#"#import "folder/../anki.typ": basic"#));
        assert!(!imports_anki(r#"#import "folder/anki.typ": *"#));
        assert!(!imports_anki(r#"/* #import "anki.typ": * */"#));
    }

    #[test]
    fn starter_kinds() {
        let cards = read(ANKI_STARTER.as_bytes());
        assert!(cards.problems.is_empty(), "{:?}", cards.problems);
        let kinds: Vec<_> = cards.list.iter().map(|card| (card.name.as_str(), card.prefixes[0].as_str(), card.body.as_str())).collect();
        assert_eq!(
            kinds,
            [
                ("Basic", "basic", "#basic[${1:front}][${2:back}]"),
                ("Basic Reversed", "basic-reversed", "#basic-reversed[${1:front}][${2:back}]"),
                ("Cloze", "cloze", "#cloze[${1:text}]"),
            ]
        );
        assert!(cards.list.iter().all(|card| card.description.as_deref() == Some(ANKI)));
    }

    #[test]
    fn public_functions() {
        let cards = read(
            br#"
            #import "/kastalia.typ": anki-note
            #let _private(x) = x
            #let constant = 42
            #let alias = x => x
            #let ru-noun(gender: none, noun, translation) = {
              let nested(x) = x
              anki-note(fields: (Noun: noun, Translation: translation, Gender: gender))
            }
            #let ru-noun(redefined) = none
            // Custom title
            // More details
            #let other(deck: "Default", ..rest) = none
            // Custom title
            #let duplicate() = none
        "#,
        );
        assert!(cards.problems.is_empty(), "{:?}", cards.problems);
        assert_eq!(cards.list.len(), 2);
        let noun = &cards.list[0];
        assert_eq!(noun.name, "Ru Noun");
        assert_eq!(noun.prefixes, ["ru-noun"]);
        assert_eq!(noun.body, "#ru-noun[${1:noun}][${2:translation}]");
        let call = expand(&noun.body, &|_| None);
        assert_eq!(call.text, "#ru-noun[noun][translation]");
        assert_eq!(&call.text[call.selection], "noun");
        let other = &cards.list[1];
        assert_eq!(other.name, "Custom title");
        assert_eq!(other.description.as_deref(), Some("Custom title"));
        assert_eq!(other.body, "#other()");
    }

    #[test]
    fn invalid_module() {
        for bytes in [b"#let ok() = 1\n#let broken( =\n#let bad(" as &[u8], b"#let ok() = 1\n\xff"] {
            let cards = read(bytes);
            assert!(cards.list.is_empty());
            assert_eq!(cards.problems.len(), 1);
            assert!(cards.problems[0].starts_with("anki.typ: line 2: "), "{:?}", cards.problems);
        }
    }

    #[test]
    fn placeholder_escapes() {
        let mut body = String::new();
        let text = r"$1}\";
        placeholder(&mut body, 1, text);
        let call = expand(&body, &|_| None);
        assert_eq!(&call.text[call.selection], text);
    }
}
