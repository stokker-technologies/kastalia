/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Manifest Validation

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports

use super::*;

/* === Constants === */

const SAMPLE: &str = include_str!("../../../sdk/plugin-rust/examples/plugin.toml");
const EXTRA: &str = r#"
[[contributes.badges]]
id = "sync"

[contributes.settings]
schema = 1
fields = [
    { id = "deck", title = "Deck", type = "text", default = "Default" },
    { id = "sync", title = "Sync", type = "flag", default = false },
    { id = "limit", title = "Limit", type = "integer", default = 10 },
]
"#;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn rejects(changes: &[(&str, &str)]) {
    let source = format!("{SAMPLE}{EXTRA}");
    for (before, after) in changes {
        assert!(source.contains(before));
        assert!(Manifest::parse(&source.replace(before, after)).is_err(), "accepted {before} -> {after}");
    }
}

/* === Tests === */

#[test]
fn documented_manifest_parses() {
    let docs = include_str!("../../../docs/plugins.md");
    let source = docs.split_once("```toml\n").unwrap().1.split_once("```").unwrap().0;
    Manifest::parse(source).unwrap();
}

#[test]
fn parses_example_and_typed_contributions() {
    let manifest = Manifest::parse(&format!("{SAMPLE}{EXTRA}")).unwrap();
    assert_eq!(manifest.permissions.network[0].restriction().unwrap().0, "action");
    assert_eq!(manifest.contributes.settings.unwrap().fields.len(), 3);
    assert_eq!(manifest.contributes.commands[0].surfaces, [Surface::Slash, Surface::Palette, Surface::Page]);
    let base = SAMPLE.split("[[permissions").next().unwrap();
    let empty = Manifest::parse(base).unwrap();
    assert!(empty.permissions.network.is_empty() && empty.permissions.graph.is_none());
    let full =
        Manifest::parse(&format!("{base}\n[permissions]\ngraph='read'\nattachments='read'\nproperties='own'\ntypst='read'")).unwrap();
    assert_eq!(full.permissions.graph, Some(GraphAccess::Read));
    assert_eq!(full.permissions.typst, Some(TypstAccess::Read));
}

#[test]
fn identity_version_and_module_boundaries() {
    rejects(&[
        ("org.example.anki-probe", "org..anki"),
        ("org.example.anki-probe", "org.example/anki"),
        ("org_example_anki_probe", "0anki"),
        ("org_example_anki_probe", "org.example"),
        ("org_example_anki_probe", "A-b"),
        ("0.1.0", "v1"),
        ("api = 1", "api = 2"),
        ("anki_probe.wasm", "../anki.wasm"),
        ("anki_probe.wasm", "C:/x.wasm"),
        ("anki_probe.wasm", "con.wasm"),
        ("anki_probe.wasm", "plugin.dll"),
        ("Anki Probe", " "),
        ("[permissions.network]", "[permissions.unknown]"),
    ]);
    let a = Manifest::parse(SAMPLE).unwrap();
    let b = Manifest::parse(&SAMPLE.replace("org.example", "org.other")).unwrap();
    assert!(Manifest::validate_set([&a, &b]).is_err());
    let c = Manifest::parse(&SAMPLE.replace("org_example", "org_other")).unwrap();
    assert!(Manifest::validate_set([&a, &c]).is_err());
    Manifest::validate_set([&b, &c]).unwrap();
}

#[test]
fn restricts_network_authority() {
    rejects(&[
        ("http", "ftp"),
        ("127.0.0.1", "localhost"),
        ("127.0.0.1", "127.1"),
        ("127.0.0.1", "*.example.com"),
        ("127.0.0.1", "127.0.0.1/path"),
        ("8765", "0"),
        ("8765", "65536"),
        ("loopback = true", ""),
        ("POST", "GET"),
        ("POST", "post"),
        ("POST", "POST\", \"POST"),
        ("[\"version\"]", "[]"),
        ("[\"version\"]", "[\"version\", \"version\"]"),
    ]);
    let network = SAMPLE.split_once("[[permissions.network]]").unwrap().1.split("[[contributes").next().unwrap();
    assert!(Manifest::parse(&format!("{SAMPLE}\n[[permissions.network]]{network}")).is_err());
}

#[test]
fn rejects_unspecified_ipv4() {
    let mut manifest = Manifest::parse(SAMPLE).unwrap();
    let network = &mut manifest.permissions.network[0];
    network.host = "0.0.0.0".into();
    network.port = 8765;
    network.loopback = false;
    network.json = None;
    assert!(manifest.validate().is_err());
}

#[test]
fn generic_json_restriction_is_optional_and_unambiguous() {
    let base =
        SAMPLE.replace("127.0.0.1", "api.example.org").replace("8765", "443").replace("http", "https").replace("loopback = true", "");
    let restriction = "json = { field = \"action\", values = [\"version\"] }";
    Manifest::parse(&base.replace(restriction, "")).unwrap();
    let source = base.replace(restriction, "json = { field='op', values=['read'] }");
    let manifest = Manifest::parse(&source).unwrap();
    let (field, values) = manifest.permissions.network[0].restriction().unwrap();
    assert_eq!(field, "op");
    assert_eq!(values, ["read"]);
    assert!(Manifest::parse(&source.replace("'read'", "")).is_err());
    assert!(Manifest::parse(&source.replace("'op'", "''")).is_err());
    assert!(Manifest::parse(&source.replace("api.example.org", "*.example.org")).is_err());
}

#[test]
fn typst_libraries_have_names_of_their_own() {
    let parse = |title: &str, file: &str| Manifest::parse(&format!("{SAMPLE}\n[contributes.typst]\ntitle = '{title}'\nfile = '{file}'"));
    let library = parse("Cards", "my-cards.typ").unwrap().contributes.typst.unwrap();
    assert_eq!((library.title.as_str(), library.file.as_str()), ("Cards", "my-cards.typ"));
    for file in ["lib.typ", "template.typ", "kastalia.typ", "../cards.typ", "cards", ".typ", "Cards.typ", "con.typ"] {
        assert!(parse("Cards", file).is_err(), "{file}");
    }
    assert!(parse(" ", "cards.typ").is_err());
}

#[test]
fn rejects_ambiguous_contributions_and_invalid_defaults() {
    rejects(&[
        ("slash = \"anki-probe\"", ""),
        ("\"slash\", ", ""),
        ("palette", "page"),
        ("palette", "unknown"),
        ("slash = \"anki-probe\"", "slash = '/probe'"),
        ("schema = 1", "schema = 0"),
        ("id = \"deck\"", &format!("id = '{}'", "a".repeat(129))),
        ("default = \"Default\"", &format!("default = '{}'", "a".repeat(4095))),
        ("default = false", "default = 'false'"),
        ("id = \"deck\"", "id = 'limit'"),
        ("[[contributes.badges]]", "[[contributes.badges]]\nid = 'sync'\n[[contributes.badges]]"),
        ("[[contributes.commands]]", "[[contributes.commands]]\nid='probe'\ntitle='Another'\nsurfaces=['page']\n[[contributes.commands]]"),
    ]);
}

#[test]
fn policy_matches_the_pinned_key_and_exact_package() {
    let rule = |s: &str| crate::PackageRule::try_from(s.to_owned()).unwrap();
    let digest = "ab".repeat(32);
    let publisher = rule("publisher:ed25519:key");
    assert!(publisher.matches("org.app", Some("ed25519:key"), &digest));
    assert!(!publisher.matches("org.app", None, &digest));
    let package = rule("publisher:ed25519:key/org.app");
    assert!(package.matches("org.app", Some("ed25519:key"), &digest));
    assert!(!package.matches("org.other", Some("ed25519:key"), &digest));
    assert!(!package.matches("org.app", Some("other"), &digest));
    let exact = rule(&format!("digest:sha256:{digest}"));
    assert!(exact.matches("org.app", None, &digest));
    assert!(!exact.matches("org.app", None, &"00".repeat(32)));
}
