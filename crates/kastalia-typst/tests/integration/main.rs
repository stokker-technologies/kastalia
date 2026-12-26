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
use kastalia_typst::{ANKI, ANKI_STARTER, LIB, Project, anki_starters, scaffold, scan};

// Local Imports

/* === Constants === */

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
    fs::write(user.join(ANKI), "#let personal(x) = x").unwrap();
    let personal = Project::load(&user, &graph).unwrap();
    assert_eq!(personal.cards().list[0].prefixes, ["personal"]);

    let changes = anki_starters(&scan(&graph).unwrap().files).unwrap();
    fs::create_dir(&graph).unwrap();
    for (name, bytes) in changes {
        fs::write(graph.join(name), bytes).unwrap();
    }
    assert_eq!(fs::read_to_string(graph.join(ANKI)).unwrap(), ANKI_STARTER);
    assert!(anki_starters(&scan(&graph).unwrap().files).unwrap().is_empty());
    let shared = Project::load(&user, &graph).unwrap();
    assert_eq!(shared.cards().list.len(), 3);
    assert_eq!(shared.cards().list[0].prefixes, ["basic"]);

    fs::write(graph.join(ANKI), "#let broken(").unwrap();
    let broken = Project::load(&user, &graph).unwrap();
    assert!(broken.cards().list.is_empty());
    assert_eq!(broken.cards().problems.len(), 1);
    assert_eq!(broken.without_anki(), shared.without_anki());
    assert_ne!(broken.snippet_fingerprint(), shared.snippet_fingerprint());
}

#[test]
fn preserve_customizations() {
    let temp = tempfile::tempdir().unwrap();
    let graph = temp.path();
    let selective = "#import \"/anki.typ\": ru-noun";
    fs::write(graph.join(LIB), selective).unwrap();
    let changes = anki_starters(&scan(graph).unwrap().files).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[ANKI], ANKI_STARTER.as_bytes());

    let custom = "#let ru-noun(noun, translation) = none";
    fs::write(graph.join(ANKI), custom).unwrap();
    let original = "#let color = blue\r\n// #import \"anki.typ\": *";
    fs::write(graph.join(LIB), original).unwrap();
    let changes = anki_starters(&scan(graph).unwrap().files).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(std::str::from_utf8(&changes[LIB]).unwrap(), format!("{original}\r\n#import \"anki.typ\": *\r\n"));
}
