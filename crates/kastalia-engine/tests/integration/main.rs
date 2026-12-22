/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The engine's graph access on real graph folders: the writer lock, readers beside a writer, one-edit
// outlines, positions and principals.

/* === Modules === */

/* === Imports === */

// Local Imports
use kastalia_engine::model::{NodeKind, Position, Value};
use kastalia_engine::{Error, Graph, Outline};
use kastalia_runtime::Workspace;

/* === Tests === */

#[test]
fn own_property_access() {
    use kastalia_domain::{Condition, Query};
    use kastalia_engine::plugin::{GetOwnPropertiesRequest, Property, SetOwnPropertiesRequest};
    let mut graph = Graph::in_memory().unwrap();
    let page = graph.create_page("Notes", &[Outline::new("front"), Outline::new("back")]).unwrap();
    let blocks = graph.children(page).unwrap();
    let block = blocks[0].id;
    let package = "org.example.anki";
    let device = "0123456789abcdef0123456789abcdef";
    let read = GetOwnPropertiesRequest { blocks: vec![block.to_string()] };
    assert!(graph.get_own_properties(package, device, &read).is_err());
    graph.set_principal("plugin:org.example.anki");
    let initial = graph.get_own_properties(package, device, &read).unwrap();
    assert!(initial.entries.is_empty());
    assert_eq!(initial.device_key, device);
    let note = Property {
        block: block.to_string(),
        device_key: device.into(),
        card_key: "front".into(),
        value: Some("10:hash".into()),
    };
    let back = Property {
        card_key: "back".into(),
        value: Some(String::new()),
        ..note.clone()
    };
    let write = SetOwnPropertiesRequest {
        changes: vec![back.clone(), note.clone()],
        expected_revision: initial.revision,
    };
    assert!(graph.set_own_properties("org.example", device, write.clone()).is_err());
    for invalid in [
        back.clone(),
        Property {
            device_key: "a".repeat(32),
            ..note.clone()
        },
        Property { block: page.to_string(), ..note.clone() },
    ] {
        let mut bad = write.clone();
        bad.changes[1] = invalid;
        assert!(graph.set_own_properties(package, device, bad).is_err());
        assert_eq!(graph.get_own_properties(package, device, &read).unwrap(), initial);
    }
    let revision = graph.set_own_properties(package, device, write.clone()).unwrap().revision;
    assert_eq!(revision, initial.revision + 1);
    assert!(graph.set_own_properties(package, device, write).is_err());
    let log = graph.changes_since(0).unwrap();
    let last = log.last().unwrap();
    assert_eq!(last.actor, "plugin:org.example.anki");
    assert_eq!(last.batch, log[log.len() - 2].batch);
    assert!(!graph.undo().unwrap());
    let key = format!("plugin/{package}.{device}.front");
    for name in ["plugin", "Plugin/invalid", &key] {
        assert!(graph.set_property(block, name, "spoof").is_err());
        assert!(graph.remove_property(block, name).is_err());
        let outline = Outline::new("parent").child(Outline::new("child").property(name, "fake"));
        assert!(graph.create_page("Bad/Copy", std::slice::from_ref(&outline)).is_err());
        assert!(graph.append_outline(page, &[outline]).is_err());
        assert!(
            graph
                .query_blocks(&Query {
                    attributes: vec![Condition { key: name.into(), value: None }],
                    ..Query::default()
                })
                .is_empty()
        );
    }
    assert!(graph.block(block).unwrap().properties.is_empty());
    assert!(graph.block(block).unwrap().metadata.attributes.is_empty());
    assert!(graph.tree(page).unwrap().blocks[0].properties.is_empty());
    assert!(graph.workspace_mut().unwrap().property_keys().unwrap().is_empty());
    assert!(graph.run_query("list where plugin", None, 10).unwrap().rows.is_empty());
    let table = graph.run_query("table plugin from blocks sort plugin", None, 10).unwrap();
    assert_eq!(table.rows.len(), 2);
    assert!(table.rows.iter().all(|row| row.values[0].is_none()));
    graph.move_block(block, blocks[1].id, Position::First).unwrap();
    assert_eq!(graph.get_own_properties(package, device, &read).unwrap().entries, [back, note]);
    graph.set_principal("plugin:org.example");
    assert!(graph.get_own_properties("org.example", device, &read).unwrap().entries.is_empty());
}

#[test]
fn reserved_paste_refused() {
    use kastalia_domain::{Op, Patch, SetValue, outline};
    let mut workspace = Workspace::open_in_memory().unwrap();
    let page = workspace.page("Notes").unwrap();
    let block = workspace.read(|g| g.nodes[&page].children[0]);
    for text in ["- first\n  plugin:: bad", "- root\n  - child\n    plugin/org.name:: bad"] {
        let blocks = outline::parse(text);
        let pasted = workspace.read(|g| outline::paste(g, block, "", "", &blocks, kastalia_domain::NodeId::generate)).unwrap();
        assert!(workspace.apply(pasted).is_err());
    }
    let forged = Patch {
        ops: vec![Op::Value(SetValue {
            node: block,
            key: "plugin/org.name".into(),
            value: None,
        })],
    };
    assert!(workspace.apply_as("plugin:org.name", forged).is_err());
    assert!(workspace.read(|g| g.nodes[&block].content.is_empty()));
}

#[test]
fn one_writer_at_a_time() {
    let folder = tempfile::tempdir().unwrap();
    let writer = Graph::create(folder.path()).unwrap();
    assert!(matches!(Graph::open(folder.path()), Err(Error::Locked { .. })), "a second writer is refused");
    assert!(Graph::open_read_only(folder.path()).is_ok(), "readers are welcome");
    writer.close().unwrap();
    Graph::open(folder.path()).unwrap().close().unwrap();
}

#[test]
fn missing_graphs_are_not_created_unasked() {
    let folder = tempfile::tempdir().unwrap();
    assert!(matches!(Graph::open(folder.path().join("nothing")), Err(Error::NotFound { .. })));
    assert!(matches!(Graph::open_read_only(folder.path()), Err(Error::NotFound { .. })));
    let graph = Graph::create(folder.path().join("new")).unwrap();
    assert!(graph.path().unwrap().ends_with("new/graph.db"));
}

#[test]
fn readers_catch_up_on_refresh() {
    let folder = tempfile::tempdir().unwrap();
    let mut writer = Graph::create(folder.path()).unwrap();
    let mut reader = Graph::open_read_only(folder.path()).unwrap();
    assert!(reader.pages().is_empty());
    let page = writer.create_page("Fresh", &[Outline::new("hello")]).unwrap();
    assert!(reader.page_by_id(page).is_none(), "a reader sees its snapshot until it refreshes");
    assert!(reader.refresh().unwrap());
    assert_eq!(reader.tree(page).unwrap().blocks[0].content, "hello");
    assert!(!reader.refresh().unwrap(), "nothing new");
    assert!(matches!(reader.create_page("No", &[]), Err(Error::ReadOnly)));
    assert_eq!(reader.changes_since(0).unwrap().len(), writer.changes_since(0).unwrap().len());
}

#[test]
fn an_outline_is_one_edit() {
    let mut graph = Graph::in_memory().unwrap();
    let outline = Outline::new("parent").property("rank", 1.0).child(Outline::new("child").child(Outline::new("grandchild")));
    let page = graph.create_page("Tree", &[outline, Outline::new("sibling")]).unwrap();
    let tree = graph.tree(page).unwrap();
    assert_eq!(tree.info.block_count, 4);
    assert_eq!(tree.blocks[0].properties["rank"], Value::Number(1.0));
    assert_eq!(tree.blocks[0].children[0].children[0].content, "grandchild");
    let added = graph.append_outline(page, &[Outline::new("tail")]).unwrap();
    assert_eq!(graph.children(page).unwrap().last().unwrap().id, added[0]);
    assert!(graph.undo().unwrap());
    assert!(graph.undo().unwrap());
    assert!(graph.page_by_id(page).is_none(), "two undos remove the append, then the whole page");
}

#[test]
fn positions_place_blocks() {
    let mut graph = Graph::in_memory().unwrap();
    let page = graph.create_page("Order", &[Outline::new("b")]).unwrap();
    let b = graph.children(page).unwrap()[0].id;
    let a = graph.insert_block(page, Position::First, "a").unwrap();
    let d = graph.insert_block(page, Position::Last, "d").unwrap();
    graph.insert_block(page, Position::Before(d), "c").unwrap();
    graph.insert_block(page, Position::Index(99), "e").unwrap();
    let order = |graph: &Graph<'_>| graph.children(page).unwrap().into_iter().map(|block| block.content).collect::<Vec<_>>();
    assert_eq!(order(&graph), ["a", "b", "c", "d", "e"]);
    graph.move_block(a, page, Position::After(d)).unwrap();
    assert_eq!(order(&graph), ["b", "c", "d", "a", "e"]);
    graph.move_block(d, b, Position::First).unwrap();
    assert_eq!(graph.block(d).unwrap().parent, b);
    assert!(matches!(graph.move_block(b, d, Position::Last), Err(Error::Refused(_))), "no cycles");
    assert!(matches!(graph.insert_block(page, Position::After(d), "x"), Err(Error::Invalid(_))), "d is no longer a child");
}

#[test]
fn borrowed_workspaces_edit_for_their_caller() {
    let mut workspace = Workspace::open_in_memory().unwrap();
    let page = workspace.page("Mine").unwrap();
    let block = {
        let mut graph = Graph::borrowed(&mut workspace, "agent:helper");
        graph.insert_block(page, Position::Last, "from the agent").unwrap()
    };
    assert!(workspace.read(|graph| graph.node(block).is_some()));
    let actors: Vec<_> = workspace.store().changes_since(0).unwrap().into_iter().map(|change| change.actor).collect();
    assert_eq!(actors.last().unwrap(), "agent:helper");
    let mut graph = Graph::borrowed(&mut workspace, "agent:helper");
    assert!(graph.undo().unwrap());
    assert!(graph.block(block).is_none(), "the agent's undo takes back its own edit");
    assert!(graph.page_by_id(page).is_some(), "and leaves the person's page");
    assert!(!graph.undo().unwrap(), "the agent has nothing else to undo");
}

#[test]
fn search_finds_pages_then_blocks() {
    let mut graph = Graph::in_memory().unwrap();
    graph.create_page("Odyssey", &[]).unwrap();
    graph.create_page("Notes", &[Outline::new("*The* odyssey begins"), Outline::new("unrelated")]).unwrap();
    let hits = graph.search("ODYSSEY", 10);
    assert_eq!(hits.iter().map(|hit| hit.kind).collect::<Vec<_>>(), [NodeKind::Page, NodeKind::Block]);
    assert_eq!(graph.search("odyssey", 1).len(), 1);
    assert!(graph.search("", 10).is_empty());
}

#[test]
fn task_status_logs_time_that_survives_reopening() {
    use kastalia_engine::model::Status;
    let folder = tempfile::tempdir().unwrap();
    let mut graph = Graph::options().create(true).principal("agent:timer").open(folder.path()).unwrap();
    let page = graph.create_page("Work", &[Outline::new("write the report"), Outline::new("plain")]).unwrap();
    let block = graph.children(page).unwrap()[0].id;
    graph.set_task_status(block, Some(Status::Doing)).unwrap();
    assert_eq!(graph.tasks(&[]).len(), 1);
    assert_eq!(graph.tasks(&[Status::Done]).len(), 0);
    graph.set_task_status(block, Some(Status::Done)).unwrap();
    let clocks = |graph: &Graph<'_>| -> Vec<kastalia_engine::model::Clock> {
        graph
            .block(block)
            .unwrap()
            .properties
            .into_iter()
            .filter_map(|(key, value)| match value {
                Value::Clock(clock) if key.starts_with("logbook/") => Some(clock),
                _ => None,
            })
            .collect()
    };
    let logged = clocks(&graph);
    assert_eq!(logged.len(), 1);
    assert!(logged[0].end.is_some(), "done stops the clock");
    assert_eq!(logged[0].principal, "agent:timer");
    graph.close().unwrap();

    let graph = Graph::open(folder.path()).unwrap();
    assert_eq!(clocks(&graph), logged, "the time log is stored as typed values");
    assert_eq!(graph.block(block).unwrap().properties["status"], Value::Text("done".into()));
}

#[test]
fn a_written_task_marker_becomes_a_status() {
    use kastalia_engine::model::Status;
    let mut graph = Graph::in_memory().unwrap();
    let text = |graph: &Graph<'_>, block| graph.block(block).unwrap().content;
    let status = |graph: &Graph<'_>, block| match graph.block(block).unwrap().properties.get("status") {
        Some(Value::Text(status)) => Some(status.clone()),
        _ => None,
    };
    let given = Outline::new("TODO as written").property("status", "done");
    let page = graph.create_page("Work", &[Outline::new("Plan").child(Outline::new("DOING write it")), given]).unwrap();
    let tree = graph.tree(page).unwrap();
    let doing = tree.blocks[0].children[0].id;
    assert_eq!((text(&graph, doing), status(&graph, doing)), ("write it".into(), Some("doing".into())));
    assert!(graph.block(doing).unwrap().properties.keys().any(|key| key.starts_with("logbook/")), "doing runs a clock");
    assert_eq!(text(&graph, tree.blocks[1].id), "TODO as written", "a status given with the block leaves its text alone");

    let todo = graph.insert_block(page, Position::First, "TODO buy milk").unwrap();
    assert_eq!((text(&graph, todo), status(&graph, todo)), ("buy milk".into(), Some("todo".into())));
    graph.set_content(todo, "DONE buy oat milk").unwrap();
    assert_eq!((text(&graph, todo), status(&graph, todo)), ("buy oat milk".into(), Some("done".into())));
    assert!(graph.block(todo).unwrap().properties.contains_key("completed"));
    assert!(graph.undo().unwrap());
    assert_eq!((text(&graph, todo), status(&graph, todo)), ("buy milk".into(), Some("todo".into())), "one undo takes back both");

    let plain = graph.insert_block(page, Position::Last, "To do lists are TODO lists").unwrap();
    assert_eq!(status(&graph, plain), None);
    assert_eq!(graph.tasks(&[Status::Todo]).len(), 1);
    assert!(matches!(graph.set_task_state(plain, "someday"), Err(Error::Invalid(_))));
    graph.set_task_state(plain, "Canceled").unwrap();
    assert_eq!(graph.tasks_in(&[], &["canceled".into()]).len(), 1);
}

#[test]
fn a_graphs_own_statuses_go_by_name() {
    use kastalia_domain::task::{Workflow, set_workflow};
    let mut workspace = Workspace::open_in_memory().unwrap();
    let edit = workspace.read(|graph| set_workflow(graph, &Workflow::parse("To-Do, Waiting, Done")));
    workspace.apply(edit).unwrap();
    let mut graph = Graph::borrowed(&mut workspace, "agent:test");
    let page = graph.create_page("Work", &[Outline::new("WAITING for Anna"), Outline::new("TODO call Ben")]).unwrap();
    let waiting = graph.tasks_in(&[], &["Waiting".into()]);
    assert_eq!(waiting.iter().map(|block| block.content.as_str()).collect::<Vec<_>>(), ["for Anna"]);
    let ben = graph.children(page).unwrap()[1].id;
    graph.set_task_state(ben, "waiting").unwrap();
    assert_eq!(graph.tasks_in(&[], &["waiting".into()]).len(), 2);
}

#[test]
fn an_outline_goes_anywhere_in_order() {
    let mut graph = Graph::in_memory().unwrap();
    let page = graph.create_page("Order", &[Outline::new("a"), Outline::new("d")]).unwrap();
    let a = graph.children(page).unwrap()[0].id;
    let order = |graph: &Graph<'_>, parent| graph.children(parent).unwrap().into_iter().map(|block| block.content).collect::<Vec<_>>();
    graph.insert_outline(page, Position::After(a), &[Outline::new("b"), Outline::new("c")]).unwrap();
    assert_eq!(order(&graph, page), ["a", "b", "c", "d"]);
    graph.insert_outline(a, Position::Last, &[Outline::new("2").child(Outline::new("x"))]).unwrap();
    let top = graph.insert_outline(a, Position::First, &[Outline::new("0"), Outline::new("1")]).unwrap();
    assert_eq!(top.len(), 2);
    assert_eq!(order(&graph, a), ["0", "1", "2"]);
    assert!(graph.undo().unwrap());
    assert_eq!(order(&graph, a), ["2"], "one undo takes back the outline");
}

#[test]
fn renaming_a_page_rewrites_its_references() {
    let mut graph = Graph::in_memory().unwrap();
    let homer = graph.create_page("Homer", &[]).unwrap();
    let notes = graph.create_page("Notes", &[Outline::new("Read [[Homer]]")]).unwrap();
    graph.rename_page(homer, "Homer the Poet").unwrap();
    assert_eq!(graph.children(notes).unwrap()[0].content, "Read [[Homer the Poet]]");
    assert!(matches!(graph.rename_page(homer, "notes"), Err(Error::Refused(_))), "the title is taken");
    graph.delete_page(homer).unwrap();
    assert!(graph.page_by_id(homer).is_none());
    assert!(graph.undo().unwrap());
    assert_eq!(graph.page_by_id(homer).unwrap().title, "Homer the Poet");
}

#[test]
fn metadata_sorts_and_filters_pages() {
    use kastalia_engine::model::{Condition, Query, Sort};

    let mut graph = Graph::in_memory().unwrap();
    let book = graph.create_page("Dune", &[Outline::new("Spice #scifi")]).unwrap();
    let film = graph.create_page("Arrival", &[]).unwrap();
    graph.set_description(book, "A desert planet").unwrap();
    graph.set_tags(book, &["Book".into(), "#SciFi".into()]).unwrap();
    graph.set_tags(film, &["Film".into(), "scifi".into()]).unwrap();
    graph.set_property(film, "rating", 5.0).unwrap();
    graph.set_property(book, "rating", 4.0).unwrap();

    let info = graph.page_by_identifier("dune").unwrap();
    assert_eq!(info.metadata.label.as_deref(), Some("Dune"));
    assert_eq!(info.metadata.description.as_deref(), Some("A desert planet"));
    assert_eq!(info.metadata.tags, ["Book", "SciFi"]);
    assert_eq!(info.metadata.attributes.keys().collect::<Vec<_>>(), ["rating"]);
    assert!(info.metadata.created_at > 0);

    let ids = |pages: Vec<kastalia_engine::model::PageInfo>| pages.into_iter().map(|page| page.id).collect::<Vec<_>>();
    let scifi = Query {
        tags: vec!["scifi".into()],
        ..Query::default()
    };
    assert_eq!(ids(graph.query_pages(&scifi)), [film, book]);
    let rated = Query {
        sort: Sort::Attribute("rating".into()),
        descending: true,
        attributes: vec![Condition { key: "rating".into(), value: None }],
        ..Query::default()
    };
    assert_eq!(ids(graph.query_pages(&rated)), [film, book]);
    // The Block's Inline Tag and Both Pages' Property Tags Count Toward the Tag.
    assert_eq!(graph.tags().iter().find(|tag| tag.name.eq_ignore_ascii_case("scifi")).unwrap().count, 3);
    assert_eq!(graph.tagged("scifi").len(), 1);
    assert_eq!(ids(graph.tagged_pages("#SCIFI")), [film, book]);
    let block = graph.query_blocks(&scifi);
    assert_eq!(block.len(), 1);
    assert_eq!(block[0].metadata.label, None);
}

#[test]
fn text_and_fold_change_in_one_undo_step() {
    let mut graph = Graph::in_memory().unwrap();
    let page = graph.create_page("Fold", &[Outline::new("parent").child(Outline::new("child"))]).unwrap();
    let block = graph.children(page).unwrap()[0].id;
    graph.set_content_and_collapsed(block, "folded parent", true).unwrap();
    let tree = graph.tree(page).unwrap();
    assert_eq!((tree.blocks[0].content.as_str(), tree.blocks[0].collapsed), ("folded parent", true));
    assert!(graph.undo().unwrap());
    let tree = graph.tree(page).unwrap();
    assert_eq!((tree.blocks[0].content.as_str(), tree.blocks[0].collapsed), ("parent", false), "one undo reverts both");
}

#[test]
fn a_namespaced_page_is_filed_under_its_parent() {
    let mut graph = Graph::in_memory().unwrap();
    let page = graph.create_page("Projects / Acme", &[Outline::new("plan")]).unwrap();
    let info = graph.page_by_id(page).unwrap();
    assert_eq!(info.title, "Projects/Acme", "titles are stored canonical");
    let projects = graph.page("Projects").expect("the page above is created").id;
    assert!(info.properties.contains_key("parent"), "filed under {projects}");
    assert!(graph.create_page("projects/acme", &[]).is_err(), "the same page, however it is spaced or cased");
}
