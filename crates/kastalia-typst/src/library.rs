/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Typst libraries that plugins bring: adding one to a graph's folder, and slash commands for its functions.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{HashMap, HashSet};
use std::io;

// Third Party Imports
use typst_syntax::ast::{AstNode, Expr, LetBinding, LetBindingKind, ModuleImport, Param, Pattern};
use typst_syntax::{DiagSpanKind, LinkedNode, Source, VirtualPath};

// Local Imports
use crate::{Files, LIB, MANIFEST, Result, START, Snippet, Snippets};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Only the changes that add the library `name`, holding `source`, to these files and import it in
/// `lib.typ`. A library already there keeps its text.
/// The runtime installs each change against the same snapshot.
pub fn add_library(files: &Files, name: &str, source: &str) -> Result<Files> {
    let mut changes = Files::new();
    if !files.contains_key(name) {
        changes.insert(name.into(), source.as_bytes().to_vec());
    }
    if !files.contains_key(LIB) && !files.contains_key("typst.toml") {
        changes.insert("typst.toml".into(), MANIFEST.as_bytes().to_vec());
    }
    let bytes = files.get(LIB).map_or(START.as_bytes(), Vec::as_slice);
    let text = std::str::from_utf8(bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if imports(text, name) {
        return Ok(changes);
    }
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut updated = text.to_owned();
    if !text.is_empty() && !text.ends_with('\n') {
        updated.push_str(newline);
    }
    updated.push_str(&format!("#import \"{name}\": *{newline}"));
    changes.insert(LIB.into(), updated.into_bytes());
    Ok(changes)
}

/// A slash command for each public function of the library `file`, in declaration order.
pub(super) fn functions(file: &str, bytes: &[u8]) -> Snippets {
    let mut found = Snippets::default();
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => {
            let line = 1 + bytes[..error.valid_up_to()].iter().filter(|&&byte| byte == b'\n').count();
            found.problems.push(format!("{file}: line {line}: {error}"));
            return found;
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
        found.problems.push(format!("{file}: line {line}: {}", error.message));
        return found;
    }

    let mut prefixes = HashSet::new();
    let mut titles = HashMap::new();
    'binding: for node in LinkedNode::new(source.root()).children() {
        let Some(binding) = node.get().cast::<LetBinding>() else { continue };
        let Some(mut init) = binding.init() else { continue };
        while let Expr::Parenthesized(group) = init {
            init = group.expr();
        }
        let Expr::Closure(closure) = init else { continue };
        let name = match binding.kind() {
            LetBindingKind::Closure(name) | LetBindingKind::Normal(Pattern::Normal(Expr::Ident(name))) => name,
            _ => continue,
        };
        let prefix = name.as_str();
        if prefix.starts_with('_') || !prefixes.insert(prefix) {
            continue;
        }
        let comment = comment_above(&source, node.offset());
        let name = comment.clone().unwrap_or_else(|| title(prefix));
        let mut body = format!("#{prefix}");
        let mut number = 0;
        for param in closure.params().children() {
            if let Param::Pos(mut pattern) = param {
                while let Pattern::Parenthesized(group) = pattern {
                    pattern = group.pattern();
                }
                if matches!(pattern, Pattern::Destructuring(_)) {
                    let line = 1 + source.lines().byte_to_line(node.offset()).unwrap_or_default();
                    found.problems.push(format!("{file}: line {line}: {prefix} uses a destructured parameter"));
                    continue 'binding;
                }
                number += 1;
                placeholder(&mut body, number, &pattern.to_untyped().full_text());
            }
        }
        if number == 0 {
            body.push_str("()");
        }
        *titles.entry(name.clone()).or_insert(0) += 1;
        found.list.push(Snippet {
            name,
            prefixes: vec![prefix.to_owned()],
            body,
            description: Some(comment.unwrap_or_else(|| file.to_owned())),
        });
    }
    for function in &mut found.list {
        if titles[&function.name] > 1 {
            function.name.push_str(&format!(" ({})", function.prefixes[0]));
        }
    }
    found
}

/* === Private Functions === */

fn imports(text: &str, name: &str) -> bool {
    // The scaffold includes a commented example. Only a real import counts.
    typst_syntax::parse(text).children().filter_map(|node| node.cast::<ModuleImport>()).any(|import| {
        let Expr::Str(path) = import.source() else { return false };
        VirtualPath::new(path.get()).is_ok_and(|path| path.get_without_slash() == name)
    })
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
        assert!(imports(r#"#import "./cards.typ" as cards"#, "cards.typ"));
        assert!(imports(r#"#import "folder/../cards.typ": basic"#, "cards.typ"));
        assert!(!imports(r#"#import "folder/cards.typ": *"#, "cards.typ"));
        assert!(!imports(r#"/* #import "cards.typ": * */"#, "cards.typ"));
    }

    #[test]
    fn public_functions() {
        let cards = functions(
            "cards.typ",
            br#"
            #let _private(x) = x
            #let constant = 42
            #let alias = x => x
            #let ru-noun(gender: none, noun, translation) = {
              let nested(x) = x
              [#noun #translation #gender]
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
        assert_eq!(cards.list.len(), 4);
        assert_eq!(expand(&cards.list[0].body, &|_| None).text, "#alias[x]");
        let noun = &cards.list[1];
        assert_eq!(noun.name, "Ru Noun");
        assert_eq!(noun.prefixes, ["ru-noun"]);
        assert_eq!(noun.body, "#ru-noun[${1:noun}][${2:translation}]");
        let call = expand(&noun.body, &|_| None);
        assert_eq!(call.text, "#ru-noun[noun][translation]");
        assert_eq!(&call.text[call.selection], "noun");
        let other = &cards.list[2];
        assert_eq!(other.name, "Custom title (other)");
        assert_eq!(cards.list[3].name, "Custom title (duplicate)");
        assert_eq!(other.description.as_deref(), Some("Custom title"));
        assert_eq!(other.body, "#other()");
    }

    #[test]
    fn closure_patterns() {
        let cards = functions("cards.typ", b"#let pair((a, b)) = a\n#let word = ((x, y) => x)\n#let bad = ((a, b), y) => a");
        assert_eq!(cards.list.len(), 1);
        assert_eq!(expand(&cards.list[0].body, &|_| None).text, "#word[x][y]");
        assert_eq!(cards.problems.len(), 2);
        assert!(cards.problems[0].contains("line 1: pair"));
        assert!(cards.problems[1].contains("line 3: bad"));
    }

    #[test]
    fn invalid_module() {
        for bytes in [b"#let ok() = 1\n#let broken( =\n#let bad(" as &[u8], b"#let ok() = 1\n\xff"] {
            let cards = functions("cards.typ", bytes);
            assert!(cards.list.is_empty());
            assert_eq!(cards.problems.len(), 1);
            assert!(cards.problems[0].starts_with("cards.typ: line 2: "), "{:?}", cards.problems);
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
