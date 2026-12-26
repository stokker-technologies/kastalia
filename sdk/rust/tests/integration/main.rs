/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// End-to-end journeys: a real graph served by the engine on a loopback port, driven through the
// client as an SDK user would.

/* === Modules === */

/* === Imports === */

// Standard Library Imports
use std::path::Path;
use std::time::Duration;

// Third Party Imports
use tempfile::TempDir;

// Local Imports
use kastalia::{Client, Error, ExportFormat, ExportPagesRequest, Outline, Position, Value, properties, proto};
use kastalia_engine::export::Exporter;
use kastalia_engine::{Access, Graph, Host};
use kastalia_server::{GraphOptions, Serving, serve_graph};

/* === Structs === */

/// A served graph in a temporary folder.
struct Served {
    folder: TempDir,
    server: Option<Serving>,
}

/* === Implementations === */

impl Served {
    /// Serves a fresh graph. The workspace drives its own runtime, so it opens on a plain thread
    /// rather than inside the test's.
    fn start(read_only: bool) -> Self {
        std::thread::spawn(move || Self::open(read_only)).join().unwrap()
    }

    fn open(read_only: bool) -> Self {
        let folder = tempfile::tempdir().unwrap();
        Graph::create(folder.path()).unwrap().close().unwrap();
        let graph = Graph::options().read_only(read_only).open(folder.path()).unwrap();
        let database = graph.path().unwrap().to_owned();
        let (host, _thread) = Host::spawn(graph).unwrap();
        // No Test Here Typesets, So the Program Named for the Workers Never Starts.
        let host = host.exporting(Exporter::new(Path::new("unused"), None, None));
        let server = serve_graph(host, Some(&database), GraphOptions::default()).unwrap();
        Self { folder, server: Some(server) }
    }

    fn path(&self) -> &Path {
        self.folder.path()
    }

    async fn client(&self, principal: &str) -> Client {
        Client::builder().principal(principal).connect_to_graph(self.path()).await.unwrap()
    }
}

/* === Tests === */

#[tokio::test]
async fn pages_and_outlines_round_trip() {
    let served = Served::start(false);
    let mut graph = served.client("agent:test").await;
    let info = graph.graph().await.unwrap();
    assert_eq!(info.principal, "agent:test");
    assert!(!info.read_only);

    let outline = [Outline::new("Books").child(Outline::new("The Odyssey")).child(Outline::new("The Iliad")), Outline::new("Articles")];
    let page = graph.create_page("Reading List", &outline).await.unwrap();
    let tree = graph.tree(&page).await.unwrap();
    assert_eq!(tree.info.as_ref().unwrap().title, "Reading List");
    assert_eq!(tree.blocks.len(), 2);
    assert_eq!(tree.blocks[0].children.iter().map(|block| block.content.as_str()).collect::<Vec<_>>(), ["The Odyssey", "The Iliad"]);

    let first = graph.insert_block(&page, Position::First, "Top").await.unwrap();
    let after = graph.insert_block(&page, Position::After(first.clone()), "Second").await.unwrap();
    let contents: Vec<_> = graph.children(&page).await.unwrap().into_iter().map(|block| block.content).collect();
    assert_eq!(contents, ["Top", "Second", "Books", "Articles"]);

    let books = tree.blocks[0].id.clone();
    graph.move_block(&after, &books, Position::Index(0)).await.unwrap();
    assert_eq!(graph.block(&after).await.unwrap().unwrap().parent, books);
    graph.set_content(&after, "Moved").await.unwrap();
    graph.edit_block(&books, "Folded Books", Some(true)).await.unwrap();
    assert!(graph.undo().await.unwrap(), "text and fold are one edit");
    let books_now = graph.block(&books).await.unwrap().unwrap();
    assert_eq!((books_now.content.as_str(), books_now.collapsed), ("Books", false));
    graph.delete_block(&first).await.unwrap();
    assert!(graph.block(&first).await.unwrap().is_none());
    assert!(graph.undo().await.unwrap(), "the delete is undone");
    assert!(graph.block(&first).await.unwrap().is_some());

    assert_eq!(graph.page("reading list").await.unwrap().unwrap().id, page);
    assert_eq!(graph.ensure_page("Reading List").await.unwrap(), page);
}

#[tokio::test]
async fn typed_properties_round_trip() {
    let served = Served::start(false);
    let mut graph = served.client("agent:test").await;
    let page = graph.create_page("Typed", &[Outline::new("block").property("rating", 4.5)]).await.unwrap();
    graph.set_property(&page, "status", "draft").await.unwrap();
    graph.set_property(&page, "done", true).await.unwrap();
    graph.set_property(&page, "due", Value::date(2026, 12, 24)).await.unwrap();
    graph.set_property(&page, "related", Value::Node(page.clone())).await.unwrap();
    let info = graph.page_by_id(&page).await.unwrap().unwrap();
    let values = properties(&info.properties);
    assert_eq!(values["status"], Value::Text("draft".into()));
    assert_eq!(values["done"], Value::Checkbox(true));
    assert_eq!(values["due"], Value::date(2026, 12, 24));
    assert_eq!(values["related"], Value::Node(page.clone()));
    let block = &graph.tree(&page).await.unwrap().blocks[0];
    assert_eq!(properties(&block.properties)["rating"], Value::Number(4.5));

    graph.remove_property(&page, "status").await.unwrap();
    assert!(!graph.page_by_id(&page).await.unwrap().unwrap().properties.contains_key("status"));
    graph.set_favorite(&page, true).await.unwrap();
    assert_eq!(graph.favorites().await.unwrap().len(), 1);
}

#[tokio::test]
async fn search_tags_and_references() {
    let served = Served::start(false);
    let mut graph = served.client("agent:test").await;
    let homer = graph.create_page("Homer", &[Outline::new("Poet")]).await.unwrap();
    graph
        .create_page(
            "Notes",
            &[Outline::new("Read [[Homer]] #todo"), Outline::new("homer was blind"), Outline::new("#todo #tag(\"Big Idea\")")],
        )
        .await
        .unwrap();

    let hits = graph.search("homer", 10).await.unwrap();
    assert_eq!(hits[0].kind, proto::NodeKind::Page as i32, "pages come first");
    assert_eq!(hits.len(), 3);
    let tags = graph.tags().await.unwrap();
    assert!(tags.iter().any(|tag| tag.name == "todo" && tag.count == 2));
    assert_eq!(graph.tagged("#todo").await.unwrap().len(), 2);
    assert_eq!(graph.tagged("big idea").await.unwrap().len(), 1);

    let backlinks = graph.backlinks(&homer).await.unwrap();
    assert_eq!(backlinks.len(), 1);
    assert_eq!(backlinks[0].title, "Notes");
    let unlinked = graph.unlinked_references(&homer).await.unwrap();
    assert_eq!(unlinked[0].blocks[0].content, "homer was blind");
    let block = &backlinks[0].blocks[0];
    assert_eq!(graph.references(&block.id).await.unwrap(), ["Homer", "todo"]);
}

#[tokio::test]
async fn metadata_queries_sort_and_filter() {
    let served = Served::start(false);
    let mut graph = served.client("agent:test").await;
    let odyssey = graph.create_page("The Odyssey", &[]).await.unwrap();
    let iliad = graph.create_page("Iliad", &[Outline::new("War #epic")]).await.unwrap();
    graph.set_description(&odyssey, "Homecoming").await.unwrap();
    graph.set_tags(&odyssey, &["Epic", "#Homer"]).await.unwrap();
    graph.set_tags(&iliad, &["epic"]).await.unwrap();

    let found = graph.page_by_identifier("the-odyssey").await.unwrap().unwrap();
    let metadata = found.metadata.unwrap();
    assert_eq!(metadata.label.as_deref(), Some("The Odyssey"));
    assert_eq!(metadata.description.as_deref(), Some("Homecoming"));
    assert_eq!(metadata.tags, ["Epic", "Homer"]);
    assert!(metadata.created_at_ms > 0 && metadata.updated_at_ms >= metadata.created_at_ms);

    let epic = proto::NodeQuery {
        tags: vec!["EPIC".into()],
        sort: proto::QuerySort::CreatedAt as i32,
        descending: true,
        ..proto::NodeQuery::default()
    };
    let pages: Vec<String> = graph.query_pages(epic.clone()).await.unwrap().into_iter().map(|page| page.id).collect();
    assert_eq!(pages, [iliad.clone(), odyssey.clone()]);
    let blocks = graph.query_blocks(epic).await.unwrap();
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].metadata.as_ref().unwrap().tags, ["epic"]);
    assert_eq!(graph.tagged_pages("homer").await.unwrap().len(), 1);
    let missing = proto::NodeQuery {
        sort: proto::QuerySort::Attribute as i32,
        ..proto::NodeQuery::default()
    };
    assert!(graph.query_pages(missing).await.is_err(), "an attribute sort needs its attribute");
}

#[tokio::test]
async fn edits_belong_to_their_principal() {
    let served = Served::start(false);
    let mut alice = served.client("agent:alice").await;
    let mut bob = served.client("agent:bob").await;
    let page = alice.create_page("Shared", &[Outline::new("one")]).await.unwrap();
    let mine = alice.insert_block(&page, Position::Last, "alice").await.unwrap();
    let theirs = bob.insert_block(&page, Position::Last, "bob").await.unwrap();

    assert!(alice.undo().await.unwrap());
    assert!(alice.block(&mine).await.unwrap().is_none(), "alice's latest edit is undone");
    assert!(alice.block(&theirs).await.unwrap().is_some(), "bob's edit stays");
    assert!(alice.redo().await.unwrap());

    let changes = alice.changes_since(0).await.unwrap();
    let actors: Vec<_> = changes.iter().map(|change| change.actor.as_str()).collect();
    assert!(actors.contains(&"agent:alice") && actors.contains(&"agent:bob"));
    let undo = changes.iter().find(|change| change.cause == proto::ChangeCause::Undo as i32).unwrap();
    assert_eq!(undo.actor, "agent:alice");
}

#[tokio::test]
async fn watch_streams_other_writers() {
    let served = Served::start(false);
    let mut watcher = served.client("agent:watcher").await;
    let mut writer = served.client("agent:writer").await;
    let start = watcher.changes_since(0).await.unwrap().last().map_or(0, |change| change.seq);
    let mut watch = watcher.watch(start).await.unwrap();
    let page = writer.create_page("Live", &[]).await.unwrap();
    let batch = tokio::time::timeout(Duration::from_secs(5), watch.next()).await.unwrap().unwrap().unwrap();
    assert!(batch.iter().all(|change| change.actor == "agent:writer"));
    assert!(batch.iter().any(|change| change.node == page));
}

#[tokio::test]
async fn attachments_round_trip() {
    let served = Served::start(false);
    let mut graph = served.client("agent:test").await;
    let page = graph.create_page("Files", &[]).await.unwrap();
    let file = graph.attach(&page, "notes.txt", b"hello".to_vec()).await.unwrap();
    assert_eq!((file.name.as_str(), file.mime.as_str(), file.size), ("notes.txt", "text/plain", 5));
    assert_eq!(graph.read_file(&file).await.unwrap(), b"hello");
    let tree = graph.tree(&page).await.unwrap();
    assert!(tree.blocks.iter().all(|block| block.files.is_empty()));
    graph.detach(&page, &file.id).await.unwrap();
    assert!(graph.undo().await.unwrap(), "the detach is undone");
}

#[tokio::test]
async fn pages_export_to_files() {
    let served = Served::start(false);
    let mut graph = served.client("agent:test").await;
    let plans = graph.create_page("Plans", &["Sail home".into()]).await.unwrap();
    graph.create_page("Plans/Crew", &["Eurylochus".into()]).await.unwrap();
    graph.attach(&plans, "map.txt", vec![7; 600_000]).await.unwrap();
    let out = tempfile::tempdir().unwrap();
    let request = |pages: &[&String], child_pages| ExportPagesRequest {
        pages: pages.iter().map(|page| page.to_string()).collect(),
        child_pages,
        format: ExportFormat::Markdown.into(),
        ..ExportPagesRequest::default()
    };

    let alone = graph.export(request(&[&plans], false), out.path().join("Plans.md")).await.unwrap();
    assert_eq!((alone.folder, alone.title.as_str(), alone.pages), (false, "Plans", 1));
    assert!(std::fs::read_to_string(out.path().join("Plans.md")).unwrap().contains("Sail home"));
    assert_eq!(std::fs::read(out.path().join("assets/map.txt")).unwrap(), vec![7; 600_000], "a file longer than one message arrives whole");

    let all = graph.export(request(&[], false), out.path().join("all")).await.unwrap();
    let branch = graph.export(request(&[&plans], true), out.path().join("branch")).await.unwrap();
    assert!(all.folder && all.pages == 2 && branch.pages == 2);
    assert!(out.path().join("branch/pages/Plans/Crew.md").is_file());

    let site = ExportPagesRequest {
        format: ExportFormat::Website.into(),
        ..request(&[], false)
    };
    let refused = graph.export(site, out.path().join("site")).await.unwrap_err();
    assert!(refused.to_string().contains("public"), "every page starts private: {refused}");
    assert!(!out.path().join("site").exists());

    let missing = "01890a5d-ac96-774b-bcce-b302099a8057".to_owned();
    let error = graph.export(request(&[&missing], false), out.path().join("missing.md")).await.unwrap_err();
    assert_eq!(error.code(), Some(kastalia::Code::NotFound));
    assert!(!out.path().join("missing.md").exists());
}

#[tokio::test]
async fn journals_get_the_apps_ids() {
    let served = Served::start(false);
    let mut graph = served.client("agent:test").await;
    let day = kastalia::Date { year: 2026, month: 12, day: 13 };
    assert!(graph.journal_page(day).await.unwrap().is_none(), "looking a journal up does not create it");
    let page = graph.journal(day).await.unwrap();
    assert_eq!(graph.journal(day).await.unwrap(), page);
    assert_eq!(graph.journal_page(day).await.unwrap().unwrap().id, page);
    let journals = graph.journals().await.unwrap();
    assert_eq!(journals[0].journal, Some(day));
    assert_eq!(journals[0].title, "Dec 13th, 2026");
}

#[tokio::test]
async fn refusals_have_status_codes() {
    let served = Served::start(false);
    let mut graph = served.client("agent:test").await;
    let page = graph.create_page("Taken", &[]).await.unwrap();
    let taken = graph.create_page("taken", &[]).await.unwrap_err();
    assert_eq!(taken.code(), Some(tonic::Code::FailedPrecondition));
    let missing = graph.tree("019b1b59-0000-7000-8000-000000000000").await.unwrap_err();
    assert_eq!(missing.code(), Some(tonic::Code::NotFound));
    let malformed = graph.tree("not an id").await.unwrap_err();
    assert_eq!(malformed.code(), Some(tonic::Code::InvalidArgument));
    let children = graph.children(&page).await.unwrap();
    let cycle = graph.move_block(&children[0].id, &children[0].id, Position::Last).await.unwrap_err();
    assert_eq!(cycle.code(), Some(tonic::Code::FailedPrecondition));
}

#[tokio::test]
async fn servers_check_tokens_and_principals() {
    let served = Served::start(false);
    let url = served.server.as_ref().unwrap().url().to_owned();
    let mut stranger = Client::builder().token("wrong").connect_to_url(url.clone()).await.unwrap();
    assert_eq!(stranger.pages().await.unwrap_err().code(), Some(tonic::Code::Unauthenticated));
    let mut impostor = Client::builder().principal("local").connect_to_graph(served.path()).await.unwrap();
    assert_eq!(impostor.pages().await.unwrap_err().code(), Some(kastalia::Code::PermissionDenied));
}

#[tokio::test]
async fn read_only_servers_refuse_edits() {
    let served = Served::start(true);
    let mut graph = served.client("agent:test").await;
    assert!(graph.graph().await.unwrap().read_only);
    assert!(graph.pages().await.unwrap().is_empty());
    let refused = graph.create_page("Nope", &[]).await.unwrap_err();
    assert_eq!(refused.code(), Some(kastalia::Code::PermissionDenied));
}

#[tokio::test]
async fn owners_can_decline_writes() {
    // An owner like the app: reads always run; writes from `agent:denied` are declined.
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_owned();
    let server = std::thread::spawn(move || {
        let graph = Graph::create(&path).unwrap();
        let database = graph.path().unwrap().to_owned();
        let (host, mut jobs) = Host::channel();
        std::thread::spawn(move || {
            let mut graph = graph;
            while let Some(job) = jobs.blocking_next() {
                match job.access() == Access::Write && job.principal() == "agent:denied" {
                    true => job.decline(),
                    false => job.run(&mut graph),
                }
            }
        });
        serve_graph(host, Some(&database), GraphOptions::default()).unwrap()
    })
    .join()
    .unwrap();
    let connect = |principal: &'static str| Client::builder().principal(principal).connect_to_graph(folder.path());
    let mut denied = connect("agent:denied").await.unwrap();
    let error = denied.create_page("Nope", &[]).await.unwrap_err();
    assert_eq!(error.code(), Some(kastalia::Code::PermissionDenied), "{error}");
    assert!(denied.pages().await.unwrap().is_empty(), "reads still run");
    let mut allowed = connect("agent:allowed").await.unwrap();
    allowed.create_page("Yes", &[]).await.unwrap();
    assert!(denied.page("Yes").await.unwrap().is_some());
    server.stop();
}

#[tokio::test]
async fn stopping_removes_the_endpoint() {
    let mut served = Served::start(false);
    assert!(kastalia::Endpoint::find(served.path()).unwrap().is_some());
    served.server.take().unwrap().stop();
    assert!(matches!(Client::connect(served.path()).await, Err(Error::NotServed { .. })));
}
