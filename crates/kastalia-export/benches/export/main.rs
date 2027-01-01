/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Measure writing a generated page as Typst and exporting it through the PDF worker.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::hint::black_box;

// Third Party Imports
use criterion::{Criterion, criterion_group};

// Local Imports
use kastalia_blobs::Memory;
use kastalia_domain::fixture::{self, Shape};
use kastalia_domain::reading::Answers;
use kastalia_export::{Diagrams, Exporter, Prepared, Standard, Template, document};

/* === Constants === */

/* === Macros === */

criterion_group!(benches, export);

#[global_allocator]
static ALLOCATOR: kastalia_worker::Limited = kastalia_worker::Limited;

/* === Main === */

fn main() -> std::process::ExitCode {
    if let Some(status) = kastalia_export::worker::dispatch() {
        return status;
    }
    benches();
    Criterion::default().configure_from_args().final_summary();
    std::process::ExitCode::SUCCESS
}

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn export(criterion: &mut Criterion) {
    let fixture = fixture::generate(Shape::SMALL);
    let graph = &fixture.graph;
    let page = fixture.pages[fixture.pages.len() / 2];
    let blobs = Memory::default();
    let exporter = Exporter::new();
    let mut group = criterion.benchmark_group("export");
    group.sample_size(20);
    group.bench_function("write_typst", |bencher| bencher.iter(|| black_box(document::write(graph, black_box(page)))));
    group.bench_function("pdf", |bencher| {
        bencher.iter(|| {
            black_box(
                Prepared::new(graph, &[(page, 0)], &blobs, &Answers::new(), &Diagrams::new(), &kastalia_export::Snippets::new())
                    .and_then(|prepared| exporter.export(&prepared, &Template::default(), Standard::Pdf)),
            )
        })
    });
    group.bench_function("pdf_a", |bencher| {
        bencher.iter(|| {
            black_box(
                Prepared::new(graph, &[(page, 0)], &blobs, &Answers::new(), &Diagrams::new(), &kastalia_export::Snippets::new())
                    .and_then(|prepared| exporter.export(&prepared, &Template::default(), Standard::PdfA)),
            )
        })
    });
    group.finish();
}
