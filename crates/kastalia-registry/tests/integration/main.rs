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
fn a_loose_database_owns_only_its_project_and_state() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let db = root.join("notes.db");
    let folder = root.join("notes.typst");
    let state = root.join("notes.typst-state");
    let mut ws = kastalia_runtime::Workspace::open(&db).unwrap();
    kastalia_typst::scaffold(&folder).unwrap();
    ws.sync_project(&root.join("typst"), false).unwrap();
    ws.close().unwrap();
    std::fs::create_dir(root.join("typst")).unwrap();
    let mut registry = Registry::default();
    let graph = registry.add("Notes", &db).unwrap();
    let paths = Registry::data_of(graph, &root.join("typst")).unwrap();
    assert!(paths.contains(&db) && paths.contains(&folder.join("lib.typ")) && paths.contains(&state));
    assert!(!paths.contains(&root.join("typst")));
}

#[test]
fn graphs_get_folders_of_their_own_and_removing_forgets_only() {
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path();
    std::fs::write(data.join("graph.db"), b"sqlite").unwrap();
    let mut registry = Registry::default();
    registry.add("graph", &data.join("graph.db")).unwrap();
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
fn renaming_a_graph_moves_its_own_folder_and_keeps_it_the_default() {
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path();
    let mut registry = Registry::default();
    let path = registry.create("Notes", data).unwrap().path.clone();
    std::fs::write(&path, b"db").unwrap();
    std::fs::create_dir(path.with_file_name("typst")).unwrap();
    registry.set_default("Notes").unwrap();
    registry.add("Other", Path::new("other.db")).unwrap();

    assert!(matches!(registry.rename("Notes", "other", true), Err(kastalia_registry::Error::NameTaken(_))));
    assert!(registry.rename("Notes", "  ", true).is_err());

    let renamed = registry.rename("notes", "Work: Notes", true).unwrap().clone();
    assert_eq!(renamed.name, "Work: Notes");
    assert_eq!(renamed.path, data.join("graphs").join("Work_ Notes").join("graph.db"));
    assert!(renamed.path.exists() && !path.exists(), "the folder moved");
    assert!(renamed.path.with_file_name("typst").is_dir());
    assert!(registry.is_default("Work: Notes"));

    // The Open Graph Keeps Its Folder; Only Its Name Changes.
    let kept = registry.rename("Work: Notes", "Journal", false).unwrap().path.clone();
    assert_eq!(kept, renamed.path);

    // A Graph Outside a Folder of Its Own Stays Where It Is.
    assert_eq!(registry.rename("Other", "Elsewhere", true).unwrap().path, std::path::absolute("other.db").unwrap());
}

#[test]
fn a_graph_keeps_its_remotes_as_a_list_and_reads_the_older_single_table() {
    let older = "[[graph]]\nname = \"notes\"\npath = \"notes.db\"\n\n[graph.remote]\nurl = \"https://s\"\naccount = \"a\"\nauth = \"token\"\ngraph = \"g1\"\n";
    let registry: Registry = toml::from_str(older).unwrap();
    let graph = registry.get("notes").unwrap();
    assert_eq!(graph.remotes.len(), 1);
    assert_eq!(graph.remote().map(|remote| remote.graph.as_str()), Some("g1"));

    let written = toml::to_string_pretty(&registry).unwrap();
    assert!(written.contains("[[graph.remote]]"), "remotes are written as a list: {written}");
    assert_eq!(toml::from_str::<Registry>(&written).unwrap(), registry);

    let mut registry = registry;
    registry.set_remote("notes", None).unwrap();
    assert!(!toml::to_string_pretty(&registry).unwrap().contains("remote"), "a local graph writes no remotes");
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

    let other = Remote {
        url: "https://other".into(),
        ..remote("g2")
    };
    registry.add_remote("new", other.clone()).unwrap();
    for _ in 0..2 {
        registry.get_mut("new").unwrap().remotes.reverse();
        assert!(registry.synced("https://s", "a", "g2", "new").is_some());
        assert!(registry.synced("https://other", "a", "g2", "new").is_some());
        assert!(registry.synced("https://other", "a", "g1", "new").is_none());
    }
    registry.remove_remote("new", "https://s", "a").unwrap();
    assert_eq!(registry.get("new").unwrap().remotes, [other]);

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
