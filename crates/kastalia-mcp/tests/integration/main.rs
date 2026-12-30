/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// End-to-end journeys: an MCP client talks to `GraphTools` over an in-memory transport, and the
// tools reach a real graph served by the engine on a loopback port, as an agent's calls would.

/* === Imports === */

// Standard Library Imports
use std::path::Path;

// Third Party Imports
use rmcp::model::{CallToolRequestParams, ClientConfig, ReadResourceRequestParams};
use rmcp::service::RunningService;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

// Local Imports
use kastalia::Client;
use kastalia_engine::{Graph, Host};
use kastalia_mcp::{GraphTools, HttpServer, Scope};
use kastalia_server::{GraphOptions, Serving, serve_graph};

/* === Structs === */

/// A graph served in a temporary folder.
struct Served {
    folder: TempDir,
    _server: Serving,
}

/// An MCP client connected to tools for a served graph.
struct Agent {
    client: RunningService<RoleClient, ClientConfig>,
}

/* === Implementations === */

impl Served {
    /// The workspace drives its own runtime, so the graph opens on a plain thread.
    fn start() -> Self {
        Self::with_graph(|_| {})
    }

    fn with_graph(seed: impl FnOnce(&mut Graph<'_>) + Send + 'static) -> Self {
        std::thread::spawn(move || {
            let folder = tempfile::tempdir().unwrap();
            let mut graph = Graph::create(folder.path()).unwrap();
            seed(&mut graph);
            let database = graph.path().unwrap().to_owned();
            let (host, _thread) = Host::spawn(graph).unwrap();
            let server = serve_graph(host, Some(&database), GraphOptions::default()).unwrap();
            Self { folder, _server: server }
        })
        .join()
        .unwrap()
    }

    fn path(&self) -> &Path {
        self.folder.path()
    }

    async fn client(&self, principal: &str) -> Client {
        Client::builder().principal(principal).connect_to_graph(self.path()).await.unwrap()
    }

    async fn tools(&self, scope: Scope) -> GraphTools {
        GraphTools::new(self.client("agent:mcp").await, scope)
    }

    async fn agent(&self, scope: Scope) -> Agent {
        let (server_side, client_side) = tokio::io::duplex(1 << 20);
        let tools = self.tools(scope).await;
        tokio::spawn(async move {
            if let Ok(running) = tools.serve(server_side).await {
                let _ = running.waiting().await;
            }
        });
        Agent {
            client: ClientConfig::default().serve(client_side).await.unwrap(),
        }
    }
}

impl Agent {
    /// Calls a tool; a tool error comes back as its text.
    async fn call(&self, name: &str, arguments: Value) -> Result<Value, String> {
        let Value::Object(arguments) = arguments else { panic!("arguments must be an object") };
        let mut request = CallToolRequestParams::new(name.to_owned());
        if !arguments.is_empty() {
            request = request.with_arguments(arguments);
        }
        let result = self.client.call_tool(request).await.map_err(|error| error.to_string())?;
        let text = || result.content.iter().filter_map(|content| content.as_text()).map(|text| text.text.clone()).collect::<String>();
        match result.is_error {
            Some(true) => Err(text()),
            _ => Ok(result.structured_content.clone().unwrap_or_else(|| serde_json::from_str(&text()).unwrap())),
        }
    }

    async fn ok(&self, name: &str, arguments: Value) -> Value {
        self.call(name, arguments).await.unwrap_or_else(|error| panic!("{name} failed: {error}"))
    }

    async fn tools(&self) -> Vec<String> {
        let tools = self.client.list_tools(None).await.unwrap().tools;
        let mut names: Vec<_> = tools.into_iter().map(|tool| tool.name.into_owned()).collect();
        names.sort();
        names
    }
}

/* === Tests === */

#[tokio::test]
async fn plugin_properties_private() {
    use kastalia_engine::plugin::{Property, SetOwnPropertiesRequest};
    let served = Served::with_graph(|graph| {
        let page = graph.ensure_page("Cards").unwrap();
        let block = graph.children(page).unwrap()[0].id;
        graph.set_principal("plugin:org.notes");
        let device = "a".repeat(32);
        let entry = Property {
            block: block.to_string(),
            device_key: device.clone(),
            card_key: "front".into(),
            value: Some("secret".into()),
        };
        let expected_revision = graph.workspace_mut().unwrap().revision();
        graph.set_own_properties("org.notes", &device, SetOwnPropertiesRequest { changes: vec![entry], expected_revision }).unwrap();
    });
    let agent = served.agent(Scope::Write).await;
    let page = agent.ok("get_page", json!({"page":"Cards"})).await;
    let block = &page["blocks"][0]["id"];
    let view = agent.ok("get_block", json!({"id":block})).await;
    let uri = format!("kastalia://page/{}", page["id"].as_str().unwrap());
    let resource = agent.client.read_resource(ReadResourceRequestParams::new(uri)).await.unwrap();
    for output in [page.to_string(), view.to_string(), format!("{resource:?}")] {
        assert!(!output.contains("secret") && !output.contains("plugin/"));
    }
    let key = format!("plugin/org.notes.{}.front", "a".repeat(32));
    for value in [json!("overwrite"), json!(null)] {
        assert!(agent.call("set_property", json!({"node":block, "key":key, "value":value})).await.is_err());
    }
    assert!(agent.call("create_page", json!({"title":"Fake", "blocks":[{"content":"x","properties":{"plugin":"secret"}}]})).await.is_err());
}

#[tokio::test]
async fn read_only_servers_offer_only_reading_tools() {
    let served = Served::start();
    let writer = served.agent(Scope::Write).await;
    let reader = served.agent(Scope::Read).await;
    let all = writer.tools().await;
    let reading = reader.tools().await;
    assert_eq!(all.len(), 25);
    assert_eq!(
        reading,
        [
            "export_pages",
            "get_backlinks",
            "get_block",
            "get_block_references",
            "get_journal",
            "get_page",
            "get_tagged",
            "list_journals",
            "list_pages",
            "list_tags",
            "list_tasks",
            "query",
            "search"
        ]
    );
    assert!(reader.call("create_page", json!({ "title": "Nope" })).await.is_err());
    assert!(served.client("agent:check").await.page("Nope").await.unwrap().is_none());
}

#[tokio::test]
async fn agents_write_and_read_outlines() {
    let served = Served::start();
    let agent = served.agent(Scope::Write).await;
    agent.ok("create_page", json!({ "title": "Homer" })).await;

    let created = agent
        .ok(
            "create_page",
            json!({
                "title": "Reading List",
                "blocks": [
                    { "content": "Books #reading", "children": [
                        { "content": "The Odyssey", "properties": { "rating": 5 } },
                        { "content": "The Iliad" }
                    ]},
                    { "content": "Articles about [[Homer]]" }
                ]
            }),
        )
        .await;
    let page = created["id"].as_str().unwrap().to_owned();

    let view = agent.ok("get_page", json!({ "page": "Reading List" })).await;
    assert_eq!(view["id"], page);
    assert_eq!(view["blocks"][0]["content"], "Books #reading");
    assert_eq!(view["blocks"][0]["children"][0]["properties"]["rating"], 5.0);
    let iliad = view["blocks"][0]["children"][1]["id"].as_str().unwrap().to_owned();
    let articles = view["blocks"][1]["id"].as_str().unwrap().to_owned();

    agent.ok("update_block", json!({ "id": iliad, "content": "The Iliad #epic" })).await;
    agent.ok("move_block", json!({ "id": iliad, "parent": page, "first": true })).await;
    agent.ok("set_property", json!({ "node": page, "key": "due", "value": { "date": "2026-12-24" } })).await;
    agent.ok("insert_block", json!({ "parent": page, "content": "Between", "after": iliad })).await;

    let view = agent.ok("get_page", json!({ "page": page })).await;
    let contents: Vec<_> = view["blocks"].as_array().unwrap().iter().map(|block| block["content"].as_str().unwrap()).collect();
    assert_eq!(contents, ["The Iliad #epic", "Between", "Books #reading", "Articles about [[Homer]]"]);
    assert_eq!(view["properties"]["due"], json!({ "date": "2026-12-24" }));

    let block = agent.ok("get_block", json!({ "id": iliad })).await;
    assert_eq!((block["parent"].as_str(), block["index"].as_u64()), (Some(page.as_str()), Some(0)));

    let hits = agent.ok("search", json!({ "query": "odyssey" })).await;
    assert_eq!(hits["hits"][0]["text"], "The Odyssey");
    let tagged = agent.ok("get_tagged", json!({ "tag": "#epic" })).await;
    assert_eq!(tagged["blocks"][0]["id"], iliad);
    let tags = agent.ok("list_tags", json!({})).await;
    assert!(tags["tags"].as_array().unwrap().iter().any(|tag| tag["name"] == "reading"));
    let backlinks = agent.ok("get_backlinks", json!({ "page": "Homer" })).await;
    assert_eq!(backlinks["linked"][0]["blocks"][0]["id"], articles);
    agent.ok("insert_block", json!({ "parent": page, "content": format!("Quoting (({iliad}))") })).await;
    let quoted = agent.ok("get_block_references", json!({ "id": iliad })).await;
    assert_eq!(quoted["references"][0]["blocks"][0]["content"], format!("Quoting (({iliad}))"));
    let pages = agent.ok("list_pages", json!({ "prefix": "read" })).await;
    assert_eq!(pages["pages"][0]["title"], "Reading List");

    agent.ok("set_property", json!({ "node": page, "key": "due", "value": null })).await;
    agent.ok("delete_block", json!({ "id": articles })).await;
    let view = agent.ok("get_page", json!({ "page": page })).await;
    assert!(view.get("properties").is_none());
    assert_eq!(view["blocks"].as_array().unwrap().len(), 4);
}

#[tokio::test]
async fn agents_tag_describe_and_query_pages() {
    let served = Served::start();
    let agent = served.agent(Scope::Write).await;
    let odyssey = agent.ok("create_page", json!({ "title": "The Odyssey" })).await["id"].as_str().unwrap().to_owned();
    let iliad = agent.ok("create_page", json!({ "title": "Iliad", "blocks": [{ "content": "Wrath #epic" }] })).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    agent.ok("set_description", json!({ "page": "the-odyssey", "description": "Homecoming" })).await;
    agent.ok("set_tags", json!({ "node": odyssey, "tags": ["Epic", "#Homer"] })).await;
    agent.ok("set_tags", json!({ "node": "Iliad", "tags": ["epic"] })).await;
    agent.ok("set_property", json!({ "node": iliad, "key": "rating", "value": 5 })).await;
    agent.ok("set_property", json!({ "node": odyssey, "key": "rating", "value": 4 })).await;

    let view = agent.ok("get_page", json!({ "page": "the-odyssey" })).await;
    assert_eq!(view["identifier"], "the-odyssey");
    assert_eq!(view["description"], "Homecoming");
    assert_eq!(view["tags"], json!(["Epic", "Homer"]));
    assert_eq!(view["properties"], json!({ "rating": 4.0 }));
    assert!(view["created_at"].as_str().unwrap().ends_with('Z'));

    let ids = |pages: &serde_json::Value| -> Vec<String> {
        pages["pages"].as_array().unwrap().iter().map(|page| page["id"].as_str().unwrap().to_owned()).collect()
    };
    let epic = agent.ok("list_pages", json!({ "tags": ["EPIC"], "sort": "rating", "descending": true })).await;
    assert_eq!(ids(&epic), [iliad.clone(), odyssey.clone()]);
    let rated = agent.ok("list_pages", json!({ "properties": { "rating": "4" } })).await;
    assert_eq!(ids(&rated), std::slice::from_ref(&odyssey));
    let newest = agent.ok("list_pages", json!({ "sort": "created_at", "descending": true, "created_after": "2000-01-01" })).await;
    assert_eq!(ids(&newest), [iliad.clone(), odyssey.clone()]);
    assert!(agent.call("list_pages", json!({ "updated_after": "yesterday" })).await.is_err());

    let table = agent.ok("query", json!({ "query": "table title, rating\nfrom #epic and pages\nsort rating desc" })).await;
    assert_eq!(table["columns"], json!(["title", "rating"]));
    let rows = table["rows"].as_array().unwrap();
    assert_eq!(rows.iter().map(|row| row["id"].as_str().unwrap()).collect::<Vec<_>>(), [iliad.as_str(), odyssey.as_str()]);
    assert_eq!(rows[0]["values"]["title"], "Iliad");
    assert_eq!(rows[0]["kind"], "page");
    let blocks = agent.ok("query", json!({ "query": "list\nfrom #epic and blocks" })).await;
    assert_eq!(blocks["rows"].as_array().unwrap().len(), 1, "{blocks}");
    let broken = agent.call("query", json!({ "query": "table title\nwher rating > 3" })).await;
    assert!(broken.is_err(), "{broken:?}");

    let tagged = agent.ok("get_tagged", json!({ "tag": "epic" })).await;
    assert_eq!(tagged["pages"].as_array().unwrap().len(), 2);
    assert_eq!(tagged["blocks"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn agents_undo_only_their_own_edits() {
    let served = Served::start();
    let agent = served.agent(Scope::Write).await;
    let mut person = served.client("agent:person").await;

    agent.ok("create_page", json!({ "title": "Agent Page" })).await;
    person.create_page("Other Page", &[]).await.unwrap();

    assert_eq!(agent.ok("undo", json!({})).await["changed"], true);
    assert!(person.page("Agent Page").await.unwrap().is_none());
    assert!(person.page("Other Page").await.unwrap().is_some());
    assert_eq!(agent.ok("undo", json!({})).await["changed"], false);
    assert_eq!(agent.ok("redo", json!({})).await["changed"], true);
    assert!(person.page("Agent Page").await.unwrap().is_some());

    let changes = person.changes_since(0).await.unwrap();
    assert!(changes.iter().any(|change| change.actor == "agent:mcp"));

    // Text and fold change as one edit, so one undo takes both back.
    let ids = agent
        .ok("append_blocks", json!({ "page": "Agent Page", "blocks": [{ "content": "Draft", "children": [{ "content": "Child" }] }] }))
        .await;
    let block = ids["blocks"][0].as_str().unwrap().to_owned();
    agent.ok("update_block", json!({ "id": block, "content": "Final", "collapsed": true })).await;
    assert_eq!(agent.ok("undo", json!({})).await["changed"], true);
    let found = person.block(&block).await.unwrap().unwrap();
    assert_eq!((found.content.as_str(), found.collapsed), ("Draft", false));
}

#[tokio::test]
async fn journals_are_read_and_appended() {
    let served = Served::start();
    let agent = served.agent(Scope::Write).await;
    assert!(agent.call("get_journal", json!({})).await.unwrap_err().contains("no journal page"));

    let appended =
        agent.ok("append_blocks", json!({ "blocks": [{ "content": "Standup notes", "children": [{ "content": "Ship MCP" }] }] })).await;
    let today = agent.ok("get_journal", json!({})).await;
    assert_eq!(today["id"], appended["page"]);
    assert!(today["journal"].as_str().unwrap().starts_with("20"));
    let contents: Vec<_> = today["blocks"].as_array().unwrap().iter().map(|block| block["content"].as_str().unwrap()).collect();
    assert!(contents.contains(&"Standup notes"));

    let journals = agent.ok("list_journals", json!({ "limit": 3 })).await;
    assert_eq!(journals["pages"][0]["id"], appended["page"]);
    assert!(agent.call("get_journal", json!({ "date": "24.12.2026" })).await.unwrap_err().contains("not a date"));
}

#[tokio::test]
async fn pages_are_markdown_resources() {
    let served = Served::start();
    let agent = served.agent(Scope::Write).await;
    let page = agent
        .ok("create_page", json!({ "title": "Notes", "blocks": [{ "content": "First", "children": [{ "content": "Nested" }] }] }))
        .await;
    let page = page["id"].as_str().unwrap();

    let resources = agent.client.list_resources(None).await.unwrap().resources;
    let uri = format!("kastalia://page/{page}");
    assert!(resources.iter().any(|resource| resource.uri == uri && resource.name == "Notes"));
    let templates = agent.client.list_resource_templates(None).await.unwrap().resource_templates;
    assert_eq!(templates[0].uri_template, "kastalia://page/{id}");

    let read = agent.client.read_resource(ReadResourceRequestParams::new(uri.clone())).await.unwrap();
    let text = match &read.contents[0] {
        rmcp::model::ResourceContents::TextResourceContents { text, .. } => text.clone(),
        other => panic!("expected text, got {other:?}"),
    };
    assert!(text.starts_with("# Notes\n"));
    assert!(text.contains("- First <!-- "));
    assert!(text.contains("\n  - Nested <!-- "));
    assert!(agent.client.read_resource(ReadResourceRequestParams::new("kastalia://page/missing")).await.is_err());
}

#[tokio::test]
async fn service_errors_come_back_as_tool_errors() {
    let served = Served::start();
    let agent = served.agent(Scope::Write).await;
    assert!(agent.call("get_page", json!({ "page": "Missing" })).await.unwrap_err().contains("no page"));

    let page = agent
        .ok("create_page", json!({ "title": "Tree", "blocks": [{ "content": "Parent", "children": [{ "content": "Child" }] }] }))
        .await;
    let view = agent.ok("get_page", json!({ "page": page["id"] })).await;
    let parent = view["blocks"][0]["id"].as_str().unwrap();
    let child = view["blocks"][0]["children"][0]["id"].as_str().unwrap();
    let refused = agent.call("move_block", json!({ "id": parent, "parent": child })).await.unwrap_err();
    assert!(refused.contains("refused"), "{refused}");
    assert!(agent.call("insert_block", json!({ "parent": parent, "content": "x", "first": true, "index": 1 })).await.is_err());
    assert!(agent.call("set_property", json!({ "node": parent, "key": "k", "value": [1] })).await.is_err());
}

#[tokio::test]
async fn http_requires_its_token() {
    let served = Served::start();
    let tools = served.tools(Scope::Read).await;
    let server = HttpServer::start(tools, "127.0.0.1:0".parse().unwrap(), Some("secret".into())).await.unwrap();
    let initialize = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } }
    })
    .to_string();

    let status = |response: &str| response.split_whitespace().nth(1).unwrap_or("").to_owned();
    let refused = post(server.address(), &initialize, None, None).await;
    assert_eq!(status(&refused), "401", "{refused}");
    let accepted = post(server.address(), &initialize, Some("secret"), None).await;
    assert_eq!(status(&accepted), "200", "{accepted}");
    assert!(accepted.contains("kastalia-mcp") && accepted.contains("\"title\":\"Kastalia\""), "{accepted}");
    let browser = post(server.address(), &initialize, Some("secret"), Some("https://evil.example")).await;
    assert_eq!(status(&browser), "403", "{browser}");
    server.stop().await;
}

/* === Private Functions === */

/// Sends one HTTP/1.1 POST to `/mcp` and returns the raw response.
async fn post(address: std::net::SocketAddr, body: &str, token: Option<&str>, origin: Option<&str>) -> String {
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let mut request = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n",
        address.port(),
        body.len()
    );
    if let Some(token) = token {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    if let Some(origin) = origin {
        request.push_str(&format!("Origin: {origin}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body);
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.unwrap();
    String::from_utf8_lossy(&response).into_owned()
}

#[tokio::test]
async fn agents_track_tasks_and_their_time() {
    let served = Served::start();
    let agent = served.agent(Scope::Write).await;
    let page = agent.ok("create_page", json!({ "title": "Chores", "blocks": [{ "content": "water the plants" }] })).await;
    let page = page["id"].as_str().unwrap().to_owned();
    let block = served.client("agent:check").await.children(&page).await.unwrap()[0].id.clone();
    agent.ok("set_task_status", json!({ "id": block, "status": "doing" })).await;
    let open = agent.ok("list_tasks", json!({})).await;
    assert_eq!(open["tasks"][0]["status"], "doing");
    assert_eq!(open["tasks"][0]["running"], true);
    agent.ok("set_task_status", json!({ "id": block, "status": "done" })).await;
    assert_eq!(agent.ok("list_tasks", json!({})).await["tasks"].as_array().unwrap().len(), 0, "done tasks are not open");
    let all = agent.ok("list_tasks", json!({ "statuses": [] })).await;
    assert_eq!(all["tasks"][0]["running"], false);
    assert_eq!(all["tasks"][0]["log"][0]["principal"], "agent:mcp");
    assert!(agent.call("set_task_status", json!({ "id": block, "status": "someday" })).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_serves_mcp_to_paired_agents_on_the_graph_it_offers() {
    use kastalia_server::{Config, Server};

    let server = Server::open(Config::memory("test")).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let serving = server.clone();
    tokio::spawn(async move { serving.serve_on(listener, std::future::pending()).await });
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_owned();
    let (host, database) = std::thread::spawn(move || {
        let graph = Graph::create(&path).unwrap();
        let database = graph.path().unwrap().to_owned();
        (Host::spawn(graph).unwrap().0, database)
    })
    .join()
    .unwrap();
    let mut attached = server.attach(host, Some(&database), &format!("http://{address}"), None, true).unwrap();
    assert_eq!(server.mcp_url().as_deref(), Some(format!("http://{address}/mcp").as_str()));

    // Only a Paired Agent's Token Opens a Session, and Its Edits Are Its Own.
    let token = server.pair_agent("agent:claude-code", false).unwrap();
    assert!(server.pair_agent("claude-code", false).is_err(), "agents are named agent:<name>");
    assert_eq!(rpc(address, None, None, &initialize()).await.status, 401);
    assert_eq!(rpc(address, Some("kst_wrong"), None, &initialize()).await.status, 401);
    let session = open_session(address, &token).await;
    let none = call(address, &token, &session, "create_page", json!({ "title": "Plans" })).await;
    assert!(none.contains("no graph is open"), "{none}");
    server.offer_to_agents(&mut attached);
    let created = call(address, &token, &session, "create_page", json!({ "title": "Plans", "blocks": [{ "content": "ship it" }] })).await;
    assert!(!created.contains("\"isError\":true"), "{created}");
    let mut client = served_client(&folder).await;
    assert!(client.page("Plans").await.unwrap().is_some());
    let actors: Vec<_> = client.changes_since(0).await.unwrap().into_iter().map(|change| change.actor).collect();
    assert!(actors.iter().all(|actor| actor == "agent:claude-code"), "{actors:?}");

    // Another Agent's Token Cannot Use This Session; a Read-Only Agent Gets Only Reading Tools.
    let reader = server.pair_agent("agent:reader", true).unwrap();
    assert_eq!(rpc(address, Some(&reader), Some(&session), &tools_list()).await.status, 404);
    let reading = open_session(address, &reader).await;
    let tools = rpc(address, Some(&reader), Some(&reading), &tools_list()).await.body;
    assert!(tools.contains("\"search\"") && !tools.contains("create_page"), "{tools}");

    // Closing the Graph Withdraws It, and Unpairing Stops the Token at Once.
    drop(attached);
    let closed = call(address, &token, &session, "search", json!({ "query": "ship" })).await;
    assert!(closed.contains("no graph is open"), "{closed}");
    assert!(server.unpair_agent("agent:claude-code").unwrap());
    assert_eq!(rpc(address, Some(&token), Some(&session), &tools_list()).await.status, 401);
    assert_eq!(server.paired_agents().unwrap().iter().map(|agent| agent.principal.as_str()).collect::<Vec<_>>(), ["agent:reader"]);
}

/// One HTTP exchange with `/mcp`.
struct Reply {
    status: u16,
    session: Option<String>,
    body: String,
}

fn initialize() -> String {
    json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } }
    })
    .to_string()
}

fn tools_list() -> String {
    json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }).to_string()
}

async fn served_client(folder: &TempDir) -> Client {
    Client::builder().principal("agent:check").connect_to_graph(folder.path()).await.unwrap()
}

/// Initializes an MCP session with `token` and returns its id.
async fn open_session(address: std::net::SocketAddr, token: &str) -> String {
    let opened = rpc(address, Some(token), None, &initialize()).await;
    assert_eq!(opened.status, 200, "{}", opened.body);
    let session = opened.session.expect("a session id");
    let initialized = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string();
    assert_eq!(rpc(address, Some(token), Some(&session), &initialized).await.status, 202);
    session
}

/// Calls a tool and returns the response body.
async fn call(address: std::net::SocketAddr, token: &str, session: &str, name: &str, arguments: Value) -> String {
    let request = json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": name, "arguments": arguments } });
    let reply = rpc(address, Some(token), Some(session), &request.to_string()).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    reply.body
}

async fn rpc(address: std::net::SocketAddr, token: Option<&str>, session: Option<&str>, body: &str) -> Reply {
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let mut request = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2025-06-18\r\nContent-Length: {}\r\nConnection: close\r\n",
        address.port(),
        body.len()
    );
    if let Some(token) = token {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    if let Some(session) = session {
        request.push_str(&format!("Mcp-Session-Id: {session}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body);
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.unwrap();
    let response = String::from_utf8_lossy(&response).into_owned();
    let (head, body) = response.split_once("\r\n\r\n").unwrap_or((&response, ""));
    let status = head.split_whitespace().nth(1).and_then(|code| code.parse().ok()).unwrap_or(0);
    let session = head.lines().find_map(|line| {
        line.split_once(':').filter(|(name, _)| name.eq_ignore_ascii_case("mcp-session-id")).map(|(_, value)| value.trim().to_owned())
    });
    Reply { status, session, body: body.to_owned() }
}
