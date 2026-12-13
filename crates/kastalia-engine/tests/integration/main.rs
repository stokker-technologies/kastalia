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

mod sharing;

/* === Imports === */

// Local Imports
use kastalia_engine::model::{NodeKind, Position, Value};
use kastalia_engine::{Error, Graph, Outline};
use kastalia_runtime::Workspace;

/* === Tests === */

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
