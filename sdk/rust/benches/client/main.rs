/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// What a call costs an SDK user: a loopback gRPC round trip to a served graph, through the host
// queue and back. `kastalia-engine`'s bench measures the same calls without the network, so the
// difference is the transport.

/* === Imports === */

// Standard Library Imports
use std::hint::black_box;

// Third Party Imports
use criterion::{Criterion, criterion_group, criterion_main};

// Local Imports
use kastalia::{Client, Outline, Position};
use kastalia_engine::{Graph, Host};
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
    let (mut client, page) = runtime.block_on(async {
        let mut client = Client::connect(folder.path()).await.expect("connect");
        let outline: Vec<_> =
            (0..200).map(|index| Outline::new(format!("Block {index} about lorem ipsum")).child(Outline::new("A child"))).collect();
        let page = client.create_page("Benchmark", &outline).await.expect("create page");
        (client, page)
    });

    let mut group = criterion.benchmark_group("client");
    group.bench_function("graph_info", |bencher| bencher.iter(|| black_box(runtime.block_on(client.graph()).expect("graph"))));
    group.bench_function("tree", |bencher| bencher.iter(|| black_box(runtime.block_on(client.tree(&page)).expect("tree"))));
    group.bench_function("search", |bencher| bencher.iter(|| black_box(runtime.block_on(client.search("lorem", 50)).expect("search"))));
    group.bench_function("insert_block", |bencher| {
        bencher.iter(|| black_box(runtime.block_on(client.insert_block(&page, Position::Last, "benchmark")).expect("insert")))
    });
    group.finish();
    drop(client);
    server.stop();
}
