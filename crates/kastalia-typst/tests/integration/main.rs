/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Set up Anki note kinds in a graph's Typst folder.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fs;

// Third Party Imports
use kastalia_typst::{LIB, Project, add_library, scaffold, scan};

// Local Imports

/* === Constants === */

const CARDS: &str = "cards.typ";
const SOURCE: &str = "#let basic(front, back) = [#front #back]\n#let cloze(text) = text\n";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[test]
fn graph_overlay() {
    let temp = tempfile::tempdir().unwrap();
    let user = temp.path().join("user");
    let graph = temp.path().join("graph");
    scaffold(&user).unwrap();
    fs::write(user.join(CARDS), "#let personal(x) = x").unwrap();
    let personal = Project::load(&user, &graph).unwrap();
    assert_eq!(personal.functions(CARDS).list[0].prefixes, ["personal"]);
    assert!(personal.functions("other.typ").list.is_empty());

    let changes = add_library(&scan(&graph).unwrap().files, CARDS, SOURCE).unwrap();
    fs::create_dir(&graph).unwrap();
    for (name, bytes) in changes {
        fs::write(graph.join(name), bytes).unwrap();
    }
    assert_eq!(fs::read_to_string(graph.join(CARDS)).unwrap(), SOURCE);
    assert!(add_library(&scan(&graph).unwrap().files, CARDS, SOURCE).unwrap().is_empty());
    let shared = Project::load(&user, &graph).unwrap();
    assert_eq!(shared.functions(CARDS).list.len(), 2);
    assert_eq!(shared.functions(CARDS).list[0].prefixes, ["basic"]);

    fs::write(graph.join(CARDS), "#let broken(").unwrap();
    let broken = Project::load(&user, &graph).unwrap();
    assert!(broken.functions(CARDS).list.is_empty());
    assert_eq!(broken.functions(CARDS).problems.len(), 1);
    assert_ne!(broken.snippet_fingerprint(), shared.snippet_fingerprint());
}

#[test]
fn preserve_customizations() {
    let temp = tempfile::tempdir().unwrap();
    let graph = temp.path();
    let selective = "#import \"/cards.typ\": ru-noun";
    fs::write(graph.join(LIB), selective).unwrap();
    let changes = add_library(&scan(graph).unwrap().files, CARDS, SOURCE).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[CARDS], SOURCE.as_bytes());

    let custom = "#let ru-noun(noun, translation) = none";
    fs::write(graph.join(CARDS), custom).unwrap();
    let original = "#let color = blue\r\n// #import \"cards.typ\": *";
    fs::write(graph.join(LIB), original).unwrap();
    let changes = add_library(&scan(graph).unwrap().files, CARDS, SOURCE).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(std::str::from_utf8(&changes[LIB]).unwrap(), format!("{original}\r\n#import \"cards.typ\": *\r\n"));
}
