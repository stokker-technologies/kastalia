/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Registry behaviour against real files.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::Path;

// Third Party Imports
use syllogos_registry::{Auth, Registry, Remote, Secrets, Session, name_for};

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
fn existing_graphs_are_adopted_in_place_and_removing_forgets_only() {
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path();
    std::fs::write(data.join("graph.db"), b"sqlite").unwrap();
    std::fs::write(data.join("graph.v3-backup.db.bak"), b"backup").unwrap();
    let mut registry = Registry::default();
    assert_eq!(registry.adopt(data), ["graph"], "backups are not graphs");
    assert_eq!(registry.adopt(data), Vec::<String>::new(), "adopting twice adds nothing");
    assert_eq!(registry.get("Graph").unwrap().path, std::path::absolute(data.join("graph.db")).unwrap());

    let created = registry.create("Work: Notes", data).unwrap().path.clone();
    assert_eq!(created, data.join("graphs").join("Work_ Notes").join("graph.db"));
    assert_eq!(name_for(&created), "Work_ Notes");
    assert!(registry.create("work: notes", data).is_err(), "names are unique regardless of case");

    registry.remove("graph").unwrap();
    assert!(data.join("graph.db").exists(), "removing a graph leaves its database");
}

#[test]
fn the_registry_round_trips_and_an_unreadable_file_is_kept() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graphs.toml");
    let mut registry = Registry::default();
    registry.add("notes", Path::new("notes.db")).unwrap();
    registry
        .set_remote(
            "notes",
            Some(Remote {
                url: "https://sync.example".into(),
                account: "me".into(),
                auth: Auth::Token,
            }),
        )
        .unwrap();
    registry.save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("secret"), "no secret is written: {text}");
    assert_eq!(Registry::load(&path).unwrap().registry, registry);

    std::fs::write(&path, "[[graph]\nbroken").unwrap();
    let loaded = Registry::load(&path).unwrap();
    assert!(loaded.registry.graphs.is_empty());
    let aside = loaded.set_aside.expect("the broken file is set aside");
    assert_eq!(std::fs::read_to_string(aside).unwrap(), "[[graph]\nbroken");
}

#[test]
fn session_secrets_last_until_deleted() {
    let session = Session::default();
    session.set("key", "hunter2").unwrap();
    assert_eq!(session.get("key").as_deref(), Some("hunter2"));
    session.delete("key").unwrap();
    assert_eq!(session.get("key"), None);
}
