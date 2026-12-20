/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Query Refresh Measurements over a generated graph of about 100,000 blocks, one in ten a task: the
// query blocks a page shows, each run as a refresh after a save runs it (parse included). Every
// median must stay under the 10 ms budget `tools/scripts/bench.py` enforces for `query/`.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::hint::black_box;
use std::time::Duration;

// Third Party Imports
use criterion::{Criterion, criterion_group, criterion_main};

// Local Imports
use kastalia_domain::fixture::{self, Shape};
use kastalia_domain::query::{self, Context};
use kastalia_domain::task::Day;
use kastalia_runtime::{QueryScope, Workspace};
use kastalia_storage::{Cause, Context as Change, Store};

/* === Constants === */

/// The queries measured, by name.
const QUERIES: [(&str, &str); 7] = [
    (
        "project_table",
        "table title, status, deadline, priority\nfrom #rust\nwhere status in (todo, doing)\n  and deadline <= today + 7d\n  and not #undo\nsort deadline asc, priority desc\nlimit 50",
    ),
    ("doing", "tasks\nwhere status = doing"),
    ("overdue", "tasks\nwhere status in (todo, doing) and deadline < today\nsort deadline"),
    ("journal_follow_up", "list\nfrom journals\nwhere contains(\"follow up\")"),
    ("linked_page", "list\nfrom [[Render 7]]"),
    ("grouped_by_page", "table title, status, priority\nwhere status = todo and priority in (urgent, high)\ngroup by page"),
    ("due_this_month", "table title, deadline\nwhere deadline in this-month\nsort deadline, title"),
];

/* === Macros === */

criterion_group!(benches, queries);
criterion_main!(benches);

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn queries(criterion: &mut Criterion) {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("graph.db");
    let mut fixture = fixture::generate(Shape::HUGE);
    fixture::add_tasks(&mut fixture);
    {
        let mut store = Store::open(&path).expect("open store");
        let context = Change {
            actor: "fixture",
            ops: &[],
            cause: Cause::Edit,
            edit: "generate",
            remote: None,
            whole: false,
        };
        store.sync(&fixture.graph, context).expect("write fixture");
    }
    let workspace = Workspace::open(&path).expect("open workspace");
    let scope = QueryScope {
        context: Context::new(Day { year: 2026, month: 12, day: 20 }),
        ..QueryScope::now()
    };
    let mut group = criterion.benchmark_group("query");
    group.measurement_time(Duration::from_secs(5));
    for (name, text) in QUERIES {
        let found = workspace.run_query(&query::parse(text).statement, scope).expect("query runs");
        assert!(!found.rows.is_empty(), "{name} finds results");
        group.bench_function(name, |bencher| {
            bencher.iter(|| {
                let parsed = query::parse(black_box(text));
                black_box(workspace.run_query(&parsed.statement, scope).expect("query runs"))
            })
        });
    }
    group.finish();
}
