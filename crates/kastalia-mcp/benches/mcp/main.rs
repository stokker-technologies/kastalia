/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// What a tool call costs an agent beyond the model: an MCP request through an in-memory transport,
// the tool handler, and the loopback gRPC round trip to a served graph. `kastalia`'s client bench is
// the same gRPC calls without MCP, so the difference is the protocol layer.

/* === Imports === */

// Standard Library Imports
use std::hint::black_box;

// Third Party Imports
use criterion::{Criterion, criterion_group, criterion_main};
use rmcp::model::{CallToolRequestParams, ClientConfig};
use rmcp::service::RunningService;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{Value, json};

// Local Imports
use kastalia::Client;
use kastalia_engine::{Graph, Host};
use kastalia_mcp::{GraphTools, Scope};
use kastalia_server::{GraphOptions, serve_graph};

/* === Macros === */

criterion_group!(benches, calls);
criterion_main!(benches);

/* === Private Functions === */

fn calls(criterion: &mut Criterion) {
    let folder = tempfile::tempdir().expect("temporary folder");
    let path = folder.path().to_owned();
    // The workspace drives its own runtime, so the graph opens outside the bench's.
    let server = std::thread::spawn(move || {
        let graph = Graph::create(&path).expect("create graph");
        let database = graph.path().expect("database path").to_owned();
        let (host, _thread) = Host::spawn(graph).expect("host");
        serve_graph(host, Some(&database), GraphOptions::default()).expect("serve")
    })
    .join()
    .expect("server thread");

    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("runtime");
    let (agent, page) = runtime.block_on(async {
        let client = Client::builder().principal("agent:bench").connect_to_graph(folder.path()).await.expect("connect");
        let (server_side, client_side) = tokio::io::duplex(1 << 20);
        let tools = GraphTools::new(client, Scope::Write);
        tokio::spawn(async move {
            if let Ok(running) = tools.serve(server_side).await {
                let _ = running.waiting().await;
            }
        });
        let agent = ClientConfig::default().serve(client_side).await.expect("mcp client");
        let blocks: Vec<_> = (0..200)
            .map(|index| json!({ "content": format!("Block {index} about lorem ipsum"), "children": [{ "content": "A child" }] }))
            .collect();
        let page = call(&agent, "create_page", json!({ "title": "Benchmark", "blocks": blocks })).await;
        (agent, page["id"].as_str().expect("page id").to_owned())
    });

    let mut group = criterion.benchmark_group("mcp");
    group.bench_function("get_page", |bencher| {
        bencher.iter(|| black_box(runtime.block_on(call(&agent, "get_page", json!({ "page": page })))))
    });
    group.bench_function("search", |bencher| {
        bencher.iter(|| black_box(runtime.block_on(call(&agent, "search", json!({ "query": "lorem", "limit": 20 })))))
    });
    group.bench_function("insert_block", |bencher| {
        bencher.iter(|| black_box(runtime.block_on(call(&agent, "insert_block", json!({ "parent": page, "content": "benchmark" })))))
    });
    group.finish();
    drop(agent);
    server.stop();
}

async fn call(agent: &RunningService<RoleClient, ClientConfig>, name: &str, arguments: Value) -> Value {
    let Value::Object(arguments) = arguments else { unreachable!("arguments are objects") };
    let request = CallToolRequestParams::new(name.to_owned()).with_arguments(arguments);
    let result = agent.call_tool(request).await.expect("call tool");
    assert_ne!(result.is_error, Some(true), "{name} failed: {:?}", result.content);
    result.structured_content.expect("structured result")
}
