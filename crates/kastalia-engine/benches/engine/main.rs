/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// What one graph-service call costs on the engine side, without the network: reads over a generated
// graph of about 20,000 blocks, and an insert with its SQLite write. `kastalia`'s client bench adds
// the gRPC round trip on top.

/* === Imports === */

// Standard Library Imports
use std::hint::black_box;

// Third Party Imports
use criterion::{Criterion, criterion_group, criterion_main};

// Local Imports
use kastalia_domain::fixture::{self, Shape};
use kastalia_engine::Graph;
use kastalia_engine::model::Position;
use kastalia_storage::{Cause, Context, Store};

/* === Macros === */

criterion_group!(benches, calls);
criterion_main!(benches);

/* === Private Functions === */

fn calls(criterion: &mut Criterion) {
    let folder = tempfile::tempdir().expect("temporary folder");
    let database = folder.path().join("graph.db");
    let fixture = fixture::generate(Shape::LARGE);
    let context = Context {
        actor: "fixture",
        ops: &[],
        cause: Cause::Edit,
        edit: "generate",
        remote: None,
        whole: false,
    };
    Store::open(&database).expect("open store").sync(&fixture.graph, context).expect("write fixture");
    let mut graph = Graph::open(&database).expect("open graph");
    let page = fixture.pages[fixture.pages.len() / 2];
    let title = graph.page_by_id(page).expect("page").title;

    let mut group = criterion.benchmark_group("engine");
    group.bench_function("page_by_title", |bencher| bencher.iter(|| black_box(graph.page(&title))));
    group.bench_function("tree", |bencher| bencher.iter(|| black_box(graph.tree(page).expect("tree"))));
    group.bench_function("search", |bencher| bencher.iter(|| black_box(graph.search("lorem", 50))));
    group.bench_function("insert_block", |bencher| {
        bencher.iter(|| black_box(graph.insert_block(page, Position::Last, "benchmark").expect("insert")))
    });
    group.finish();
}
