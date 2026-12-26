/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Namespaced pages: opening `A/B` files it under `A` in one undoable edit, and older graphs are
// arranged the same way.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use kastalia_domain::CreatePage;
use kastalia_domain::namespace::PARENT;
use kastalia_runtime::Workspace;

/* === Tests === */

#[test]
fn opening_a_namespaced_title_creates_its_parents_in_one_undoable_edit() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");

    let mut workspace = Workspace::open(&path).unwrap();
    let leaf = workspace.page("Projects / Acme/Q1").unwrap();
    let (projects, acme) = workspace.read(|graph| (graph.find_page("Projects").unwrap(), graph.find_page("Projects/Acme").unwrap()));
    workspace.read(|graph| {
        assert_eq!(graph.node(leaf).unwrap().name, "Q1", "a page stores its own name");
        assert_eq!(graph.page_title(leaf), "Projects/Acme/Q1");
        assert_eq!(graph.page_ancestors(leaf), vec![projects, acme]);
        assert_eq!(graph.short_title(leaf), "Q1");
        assert_eq!(graph.page_parent(projects), None);
    });
    // A Sibling Reuses the Parents It Finds.
    let beta = workspace.page("Projects/Beta").unwrap();
    assert_eq!(workspace.page("projects / acme / q1").unwrap(), leaf, "spacing around a separator names the same page");
    assert_eq!(workspace.read(|graph| graph.page_children(projects)), vec![acme, beta]);

    assert!(workspace.undo().unwrap());
    assert!(workspace.undo().unwrap());
    assert_eq!(workspace.read(|graph| graph.find_page("Projects")), None);
    assert!(workspace.redo().unwrap());
    workspace.close().unwrap();

    let workspace = Workspace::open(&path).unwrap();
    workspace.read(|graph| {
        assert_eq!(graph.page_ancestors(leaf), vec![projects, acme]);
        assert_eq!(graph.find_page("Projects/Beta"), None);
    });
    workspace.close().unwrap();
}

#[test]
fn arranging_files_flat_namespaced_pages_once() {
    let mut workspace = Workspace::open_in_memory().unwrap();
    // Pages From Before Namespaces: Flat, With Slash Titles and a Missing Middle Page.
    for title in ["Areas/Health/Running", "areas"] {
        let (page, block) = (workspace.allocate(), workspace.allocate());
        workspace
            .apply(CreatePage {
                page,
                title: title.into(),
                journal: None,
                block,
            })
            .unwrap();
    }
    assert_eq!(workspace.arrange_namespaces().unwrap(), 2);
    workspace.read(|graph| {
        let running = graph.find_page("Areas/Health/Running").unwrap();
        let health = graph.find_page("areas/health").unwrap();
        let areas = graph.find_page("Areas").unwrap();
        assert_eq!(graph.node(areas).unwrap().name, "areas");
        assert_eq!(graph.node(health).unwrap().name, "Health");
        assert_eq!(graph.node(running).unwrap().name, "Running");
        assert_eq!(graph.page_ancestors(running), vec![areas, health]);
        assert!(graph.node(running).unwrap().properties.contains_key(PARENT));
    });
    assert_eq!(workspace.arrange_namespaces().unwrap(), 0);
}

#[test]
fn arranging_gives_filed_pages_from_before_page_names_their_own_names() {
    let mut workspace = Workspace::open_in_memory().unwrap();
    // As Kastalia Stored Them Before: Whole Titles, Each Filed Under the Page Above.
    let mut ids = Vec::new();
    for (title, parent) in [("Projects", None), ("Projects/Acme", Some(0)), ("Projects/Acme/Q1", Some(1)), ("Reading List", Some(0))] {
        let (page, block) = (workspace.allocate(), workspace.allocate());
        workspace
            .apply(CreatePage {
                page,
                title: title.into(),
                journal: None,
                block,
            })
            .unwrap();
        if let Some(parent) = parent {
            workspace
                .apply(kastalia_domain::SetProperty {
                    node: page,
                    key: PARENT.into(),
                    value: Some(kastalia_domain::namespace::parent_property(ids[parent])),
                })
                .unwrap();
        }
        ids.push(page);
    }
    assert_eq!(workspace.arrange_namespaces().unwrap(), 2);
    workspace.read(|graph| {
        assert_eq!(graph.page_title(ids[2]), "Projects/Acme/Q1");
        assert_eq!(graph.node(ids[2]).unwrap().name, "Q1");
        assert_eq!(graph.node(ids[1]).unwrap().name, "Acme");
        assert_eq!(graph.page_title(ids[3]), "Projects/Reading List", "a moved page keeps its name and place");
        assert_eq!(graph.nodes.len(), 8, "no page was created");
    });
}

#[test]
fn a_replica_leaves_arranging_namespaces_to_its_server() {
    let mut workspace = Workspace::open_in_memory().unwrap();
    let (page, block) = (workspace.allocate(), workspace.allocate());
    workspace
        .apply(CreatePage {
            page,
            title: "Areas/Running".into(),
            journal: None,
            block,
        })
        .unwrap();
    workspace.store_mut().add_link("https://notes.example", "me").unwrap();
    assert_eq!(workspace.arrange_namespaces().unwrap(), 0, "the server files them for everyone");
}

#[test]
fn renaming_files_a_page_where_its_new_title_says() {
    let mut workspace = Workspace::open_in_memory().unwrap();
    let notes = workspace.page("Notes").unwrap();
    let projects = workspace.page("Projects").unwrap();
    let child = workspace.page("Notes/Week 1").unwrap();

    // Into an Existing Namespace: Filed Under It in the Same Edit, Its Child Pages Carried Along.
    workspace.rename_page(notes, "Projects / Notes").unwrap();
    workspace.read(|graph| {
        assert_eq!(graph.node(notes).unwrap().name, "Notes");
        assert_eq!(graph.page_ancestors(child), vec![projects, notes]);
        assert_eq!(graph.node(child).unwrap().name, "Week 1");
        assert_eq!(graph.page_title(child), "Projects/Notes/Week 1");
    });
    assert!(workspace.undo().unwrap());
    workspace.read(|graph| {
        assert_eq!(graph.page_parent(notes), None);
        assert_eq!(graph.page_title(notes), "Notes");
    });
    assert!(workspace.redo().unwrap());

    // Into a Namespace Nobody Made Yet: the Pages Above Are Created First.
    workspace.rename_page(notes, "Areas/Writing/Notes").unwrap();
    let (areas, writing) = workspace.read(|graph| (graph.find_page("Areas").unwrap(), graph.find_page("Areas/Writing").unwrap()));
    assert_eq!(workspace.read(|graph| graph.page_ancestors(child)), vec![areas, writing, notes]);

    // Out of Any Namespace: Back to the Top Level.
    workspace.rename_page(notes, "Notes").unwrap();
    assert_eq!(workspace.read(|graph| graph.page_parent(notes)), None);
    assert_eq!(workspace.read(|graph| graph.page_ancestors(child)), vec![notes]);

    // Names Repeat Under Different Parents, but Not Under One.
    let other = workspace.page("Areas/Week 1").unwrap();
    assert_ne!(other, child);
    assert!(workspace.rename_page(other, "Notes/Week 1").is_err());

    // Under Itself: Refused, and Nothing Is Created.
    let before = workspace.read(|graph| graph.nodes.len());
    assert!(workspace.rename_page(notes, "Notes/Week 1/Notes").is_err());
    assert_eq!(workspace.read(|graph| graph.nodes.len()), before);
}

#[test]
fn opening_a_graph_from_before_page_names_gives_its_pages_their_names() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let page = {
        let mut workspace = Workspace::open(&path).unwrap();
        let (page, block) = (workspace.allocate(), workspace.allocate());
        workspace
            .apply(CreatePage {
                page,
                title: "Projects/Acme".into(),
                journal: None,
                block,
            })
            .unwrap();
        workspace.close().unwrap();
        page
    };
    let workspace = Workspace::open(&path).unwrap();
    workspace.read(|graph| {
        assert_eq!(graph.node(page).unwrap().name, "Acme");
        assert_eq!(graph.page_title(page), "Projects/Acme");
        assert_eq!(graph.find_page("Projects/Acme"), Some(page));
    });
    assert!(!workspace.reversals().unwrap().undoable, "no undo takes the upgrade back");
    workspace.close().unwrap();
}

#[test]
fn registered_replica() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graph.db");
    let mut ws = kastalia_runtime::Workspace::open_registered(&path, &[("a", "user"), ("b", "other")]).unwrap();
    let links = ws.store_mut().reconcile_links(&[("b", "other")]).unwrap();
    assert!(links[0] > 1);
    assert!(ws.store().has_links().unwrap());
    ws.close().unwrap();
    let ws = kastalia_runtime::Workspace::open_registered(&path, &[]).unwrap();
    assert!(!ws.store().has_links().unwrap());
}
