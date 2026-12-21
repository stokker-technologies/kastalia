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
use kastalia_typst::{ANKI, ANKI_STARTER, LIB, Project, StartAnki, scaffold, start_anki};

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
fn setup_graph() {
    let temp = tempfile::tempdir().unwrap();
    let user = temp.path().join("user");
    let graph = temp.path().join("graph");
    scaffold(&user).unwrap();
    fs::write(user.join(ANKI), "#let personal(x) = x").unwrap();
    let personal = Project::load(&user, &graph).unwrap();
    assert_eq!(personal.cards().list[0].prefixes, ["personal"]);

    assert_eq!(start_anki(&graph).unwrap(), StartAnki { created: true, imported: true });
    assert_eq!(fs::read_to_string(graph.join(ANKI)).unwrap(), ANKI_STARTER);
    let starter = fs::read_to_string(user.join(LIB)).unwrap();
    let library = format!("{starter}#import \"anki.typ\": *\n");
    assert_eq!(fs::read_to_string(graph.join(LIB)).unwrap(), library);
    assert_eq!(start_anki(&graph).unwrap(), StartAnki::default());
    assert_eq!(fs::read_to_string(graph.join(LIB)).unwrap(), library);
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
    assert_eq!(start_anki(graph).unwrap(), StartAnki { created: true, imported: false });
    assert_eq!(fs::read_to_string(graph.join(LIB)).unwrap(), selective);

    let custom = "#let ru-noun(noun, translation) = none";
    fs::write(graph.join(ANKI), custom).unwrap();
    let original = "#let color = blue\r\n// #import \"anki.typ\": *";
    fs::write(graph.join(LIB), original).unwrap();
    assert_eq!(start_anki(graph).unwrap(), StartAnki { created: false, imported: true });
    assert_eq!(fs::read_to_string(graph.join(ANKI)).unwrap(), custom);
    assert_eq!(fs::read_to_string(graph.join(LIB)).unwrap(), format!("{original}\r\n#import \"anki.typ\": *\r\n"));
}
