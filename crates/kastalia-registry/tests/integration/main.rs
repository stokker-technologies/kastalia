/* ***
 *
 * kastalia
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
use kastalia_registry::{Auth, Registry, Remote, Secrets, Server, Session, name_for};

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
                name: "Me".into(),
                graph: "g1".into(),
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
fn server_graphs_are_matched_by_id_and_can_be_stopped_per_device() {
    let mut registry = Registry::default();
    registry.sign_in(Server {
        url: "https://s".into(),
        account: "a".into(),
        ..Server::default()
    });
    registry.add("old", Path::new("old.db")).unwrap();
    registry.add("new", Path::new("new.db")).unwrap();
    let remote = |graph: &str| Remote {
        url: "https://s".into(),
        account: "a".into(),
        auth: Auth::Token,
        graph: graph.into(),
        ..Remote::default()
    };
    registry.set_remote("old", Some(remote(""))).unwrap();
    registry.set_remote("new", Some(remote("g2"))).unwrap();
    assert_eq!(registry.synced("https://s", "a", "g2", "renamed").map(|graph| graph.name.as_str()), Some("new"));
    assert_eq!(registry.synced("https://s", "a", "g1", "old").map(|graph| graph.name.as_str()), Some("old"), "older joins match by name");
    assert!(registry.synced("https://other", "a", "g2", "new").is_none());

    registry.set_stopped("https://s", "a", "g2", true);
    registry.set_stopped("https://s", "a", "g2", true);
    registry.sign_in(Server {
        url: "https://s".into(),
        account: "a".into(),
        name: "Dana".into(),
        ..Server::default()
    });
    let server = registry.server("https://s", "a").unwrap();
    assert_eq!((server.name.as_str(), server.stopped.clone()), ("Dana", vec!["g2".to_owned()]), "signing in again keeps stops");
    registry.set_stopped("https://s", "a", "g2", false);
    assert!(registry.server("https://s", "a").unwrap().stopped.is_empty());
}

#[test]
fn session_secrets_last_until_deleted() {
    let session = Session::default();
    session.set("key", "hunter2").unwrap();
    assert_eq!(session.get("key").as_deref(), Some("hunter2"));
    session.delete("key").unwrap();
    assert_eq!(session.get("key"), None);
}

#[test]
fn a_loose_graph_moves_into_its_own_folder_with_a_backup() {
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path();
    std::fs::write(data.join("graph.db"), b"sqlite").unwrap();
    std::fs::write(data.join("graph.db-wal"), b"wal").unwrap();
    std::fs::create_dir(data.join("graph.files")).unwrap();
    std::fs::write(data.join("graph.files").join("blob"), b"bytes").unwrap();
    std::fs::write(data.join("graph.v3-backup.db.bak"), b"old").unwrap();
    std::fs::write(data.join("settings.toml"), b"theme").unwrap();
    let mut registry = Registry::default();
    registry.adopt(data);
    registry.set_default("graph").unwrap();
    let loose = registry.get("graph").unwrap().clone();
    assert_eq!(Registry::data_of(&loose).len(), 4, "a loose graph's own files, and not the settings beside it");

    let moved = registry.move_into_folder("graph", "default", &data.join("graphs"), &data.join("backups")).unwrap();
    let folder = data.join("graphs").join("default");
    assert_eq!(moved, folder.join("graph.db"));
    assert_eq!(std::fs::read(folder.join("graph.db-wal")).unwrap(), b"wal");
    assert_eq!(std::fs::read(folder.join("files").join("blob")).unwrap(), b"bytes");
    assert!(folder.join("graph.v3-backup.db.bak").exists());
    assert!(data.join("settings.toml").exists() && !data.join("graph.db").exists());
    assert!(registry.is_default("default"), "the default follows the move");
    let backup = std::fs::read_dir(data.join("backups")).unwrap().next().unwrap().unwrap().path();
    assert_eq!(std::fs::read(backup.join("graph.db")).unwrap(), b"sqlite");

    let foldered = registry.get("default").unwrap().clone();
    assert_eq!(Registry::data_of(&foldered), [folder], "a graph folder is deleted whole");
}
