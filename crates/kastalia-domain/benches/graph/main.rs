/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Graph Query and Markup Measurements over a generated graph of about 20,000 blocks: the queries a
// page render runs (outline, backlinks, unlinked references, tags) and the markup parse every block
// render runs.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::hint::black_box;

// Third Party Imports
use criterion::{Criterion, Throughput, criterion_group, criterion_main};

// Local Imports
use kastalia_domain::fixture::{self, Shape};
use kastalia_domain::{Index, markup};

/* === Constants === */

/// A block with every inline form, the worst case of one parse.
const RICH: &str =
    "Read *ownership* and _borrowing_ in [[The Rust Book]] with `cargo test`, $a^2 + b^2$ and #rust #tag(\"Systems Programming\").";

/// A D2 diagram block: the parse must find the fence and leave the body as one raw run.
const FENCE: &str = "```d2\nclient -> api: request\napi -> db: query\ndb -> api: rows\napi -> client: response\n```";

/* === Macros === */

criterion_group!(benches, queries, markup_parse);
criterion_main!(benches);

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn queries(criterion: &mut Criterion) {
    let fixture = fixture::generate(Shape::LARGE);
    let graph = &fixture.graph;
    let page = fixture.pages[fixture.pages.len() / 2];
    let mut group = criterion.benchmark_group("graph");
    group.throughput(Throughput::Elements(Shape::LARGE.blocks() as u64));
    group.bench_function("backlinks", |bencher| bencher.iter(|| black_box(graph.backlinks(black_box(fixture.popular)))));
    group.bench_function("unlinked", |bencher| bencher.iter(|| black_box(graph.unlinked(black_box(page)))));
    group.bench_function("tags", |bencher| bencher.iter(|| black_box(graph.tags())));
    group.bench_function("find_page", |bencher| bencher.iter(|| black_box(graph.find_page(black_box("Reference 999")))));
    group.bench_function("pages", |bencher| bencher.iter(|| black_box(graph.pages())));
    group.bench_function("index_build", |bencher| bencher.iter(|| black_box(Index::build(graph))));
    group.finish();

    let index = Index::build(graph);
    let mut group = criterion.benchmark_group("index");
    group.bench_function("backlinks", |bencher| bencher.iter(|| black_box(index.backlinks(graph, black_box(fixture.popular)))));
    group.bench_function("unlinked", |bencher| bencher.iter(|| black_box(index.unlinked(graph, black_box(page)))));
    group.bench_function("tags", |bencher| bencher.iter(|| black_box(index.tags())));
    group.bench_function("find_page", |bencher| bencher.iter(|| black_box(index.find_page(black_box("Reference 999")))));
    group.finish();

    let mut group = criterion.benchmark_group("page");
    group.throughput(Throughput::Elements(Shape::LARGE.blocks_per_page as u64));
    group.bench_function("visible", |bencher| bencher.iter(|| black_box(graph.visible(black_box(page)))));
    group.bench_function("page_of", |bencher| {
        let block = *graph.visible(page).last().map(|(id, _)| id).expect("page has blocks");
        bencher.iter(|| black_box(graph.page_of(black_box(block))));
    });
    group.finish();
}

fn markup_parse(criterion: &mut Criterion) {
    let fixture = fixture::generate(Shape::SMALL);
    let contents: Vec<&str> =
        fixture.graph.nodes.values().map(|node| node.content.as_str()).filter(|content| !content.is_empty()).collect();
    let mut group = criterion.benchmark_group("markup");
    group.throughput(Throughput::Bytes(RICH.len() as u64));
    group.bench_function("parse_rich", |bencher| bencher.iter(|| black_box(markup::parse(black_box(RICH)))));
    group.bench_function("references_rich", |bencher| bencher.iter(|| black_box(markup::references(black_box(RICH)))));
    group.throughput(Throughput::Bytes(FENCE.len() as u64));
    group.bench_function("parse_fence", |bencher| bencher.iter(|| black_box(markup::parse(black_box(FENCE)))));
    group.throughput(Throughput::Elements(contents.len() as u64));
    group.bench_function("parse_outline", |bencher| {
        bencher.iter(|| contents.iter().map(|content| markup::parse(black_box(content)).len()).sum::<usize>())
    });
    group.finish();
}

/* === Tests === */
