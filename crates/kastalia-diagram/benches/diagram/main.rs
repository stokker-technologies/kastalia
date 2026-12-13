/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Diagram Measurements: drawing a small and a 30-node D2 diagram to SVG in process, as the worker
// does, turning the SVG into an image at a HiDPI scale, as each newly shown diagram costs the app,
// and the cache hit every later view of a diagram costs.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::hint::black_box;
use std::path::PathBuf;

// Third Party Imports
use criterion::{Criterion, criterion_group, criterion_main};

// Local Imports
use kastalia_diagram::{Diagrams, Theme, draw, rasterize};

/* === Constants === */

const SMALL: &str = "client -> api: request\napi -> db: query\ndb -> api: rows\napi -> client: response";

/* === Macros === */

criterion_group!(benches, diagrams);
criterion_main!(benches);

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn diagrams(criterion: &mut Criterion) {
    let theme = Theme::new([("N1", "#1F1F1F"), ("N7", "#FFFFFF"), ("B1", "#2F5DA8"), ("B6", "#EEF3FB")]);
    let large: String = (0..30).map(|node| format!("n{node} -> n{}: e{node}\n", (node * 7 + 3) % 30)).collect();
    let mut group = criterion.benchmark_group("diagram");
    group.bench_function("draw_small", |bencher| bencher.iter(|| black_box(draw(black_box(SMALL), &theme).unwrap())));
    group.bench_function("draw_30_nodes", |bencher| bencher.iter(|| black_box(draw(black_box(&large), &theme).unwrap())));
    let (small, large) = (draw(SMALL, &theme).unwrap(), draw(&large, &theme).unwrap());
    group.bench_function("rasterize_small_2x", |bencher| bencher.iter(|| black_box(rasterize(black_box(&small), 2.).unwrap())));
    group.bench_function("rasterize_30_nodes_2x", |bencher| bencher.iter(|| black_box(rasterize(black_box(&large), 2.).unwrap())));
    // A Folder With the Diagram Already Cached Answers Without a Worker.
    let folder = tempfile::tempdir().unwrap();
    let warm = Diagrams::with_worker(vec![PathBuf::from("/no/such/worker")], Some(folder.path().to_owned()));
    warm.prime(SMALL, &theme, &small).unwrap();
    group.bench_function("cache_hit", |bencher| bencher.iter(|| black_box(warm.svg(black_box(SMALL), &theme).unwrap())));
    group.finish();
}
