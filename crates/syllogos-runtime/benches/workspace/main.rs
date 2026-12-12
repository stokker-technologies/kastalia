/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Workspace Edit, Undo and Open Measurements against SQLite over a generated graph of about 20,000
// blocks. Each edit measures the whole path a key press takes: the check, the Harmos commit and
// history entry, the graph refresh and the SQLite write with its change-log row.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::hint::black_box;
use std::path::Path;
use std::time::Duration;

// Third Party Imports
use criterion::{Criterion, criterion_group, criterion_main};
use tempfile::TempDir;

// Local Imports
use syllogos_domain::fixture::{self, Fixture, Shape};
use syllogos_domain::{EditBlock, MoveBlock};
use syllogos_runtime::Workspace;
use syllogos_storage::{Cause, Context, Store};

/* === Constants === */

/* === Macros === */

criterion_group!(benches, edits, open);
criterion_main!(benches);

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/// Writes a generated graph to a fresh database in a temporary directory.
fn database(shape: Shape) -> (TempDir, Fixture) {
    let directory = tempfile::tempdir().expect("temporary directory");
    let fixture = fixture::generate(shape);
    let mut store = Store::open(path(&directory)).expect("open store");
    let context = Context {
        actor: "fixture",
        ops: &[],
        cause: Cause::Edit,
        edit: "generate",
    };
    store.sync(&fixture.graph, context).expect("write fixture");
    (directory, fixture)
}

fn path(directory: &TempDir) -> std::path::PathBuf {
    directory.path().join("graph.db")
}

fn edits(criterion: &mut Criterion) {
    let (directory, fixture) = database(Shape::LARGE);
    let mut workspace = Workspace::open(path(&directory)).expect("open workspace");
    let page = fixture.pages[fixture.pages.len() / 2];
    let blocks: Vec<_> = fixture.graph.node(page).expect("page").children.clone();
    let (first, second) = (blocks[0], blocks[1]);

    let mut group = criterion.benchmark_group("workspace");
    group.measurement_time(Duration::from_secs(8));
    let mut typed = 0_u64;
    group.bench_function("edit_block", |bencher| {
        bencher.iter(|| {
            typed += 1;
            workspace
                .apply(EditBlock {
                    block: first,
                    content: format!("typing {typed}"),
                })
                .expect("edit");
        })
    });
    let mut indented = false;
    group.bench_function("indent_outdent", |bencher| {
        bencher.iter(|| {
            let edit = if indented {
                MoveBlock {
                    block: second,
                    parent: page,
                    order: workspace.graph().order_at(page, 1, Some(second)),
                }
            } else {
                MoveBlock {
                    block: second,
                    parent: first,
                    order: workspace.graph().order_at(first, 0, Some(second)),
                }
            };
            indented = !indented;
            workspace.apply(edit).expect("move");
        })
    });
    group.bench_function("undo_redo", |bencher| {
        bencher.iter(|| {
            black_box(workspace.undo().expect("undo"));
            black_box(workspace.redo().expect("redo"));
        })
    });
    group.finish();
}

fn open(criterion: &mut Criterion) {
    let (directory, _fixture) = database(Shape::LARGE);
    let location = path(&directory);
    let mut group = criterion.benchmark_group("workspace");
    group.sample_size(10);
    group.bench_function("open", |bencher| bencher.iter(|| black_box(open_at(&location))));
    group.finish();
}

fn open_at(location: &Path) -> usize {
    let workspace = Workspace::open(location).expect("open workspace");
    let nodes = workspace.graph().nodes.len();
    workspace.close().expect("close workspace");
    nodes
}

/* === Tests === */
