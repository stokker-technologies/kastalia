/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// How long the calls the desktop app makes on its UI thread hold it, on a real disk. Criterion's means
// hide the slow tail a person feels, so this prints percentiles.
//
// cargo run --release -p kastalia-runtime --example lanes

/* === Imports === */

// Standard Library Imports
use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

// Local Imports
use kastalia_domain::fixture::{self, Fixture, Shape};
use kastalia_domain::{EditBlock, NodeId};
use kastalia_runtime::Workspace;
use kastalia_storage::{Cause, Context, Store};

/* === Private Functions === */

fn database(path: &Path, shape: Shape) -> Fixture {
    let fixture = fixture::generate(shape);
    let mut store = Store::open(path).expect("open store");
    let context = Context {
        actor: "fixture",
        ops: &[],
        cause: Cause::Edit,
        edit: "generate",
        remote: None,
        whole: false,
    };
    store.sync(&fixture.graph, context).expect("write fixture");
    fixture
}

fn report(name: &str, mut taken: Vec<Duration>) {
    taken.sort();
    let at = |share: f64| taken[((taken.len() - 1) as f64 * share) as usize].as_secs_f64() * 1e3;
    let over = taken.iter().filter(|time| time.as_secs_f64() > 1. / 60.).count();
    println!(
        "{name:<44} n={:<5} p50={:>9.3} p95={:>9.3} p99={:>9.3} max={:>9.3} ms  over 16.7 ms: {over}",
        taken.len(),
        at(0.5),
        at(0.95),
        at(0.99),
        at(1.)
    );
}

fn timed<R>(call: impl FnOnce() -> R) -> (R, Duration) {
    let started = Instant::now();
    let result = call();
    (result, started.elapsed())
}

/// Commits `count` text edits spaced like autosaves in a hurry, so the disk is not already busy.
fn commits(workspace: &mut Workspace, blocks: &[NodeId], count: usize) -> Vec<Duration> {
    (0..count)
        .map(|at| {
            std::thread::sleep(Duration::from_millis(10));
            let edit = EditBlock {
                block: blocks[at % blocks.len()],
                content: format!("typing {at} with [[Reference 9]] and some more words"),
            };
            timed(|| workspace.apply(edit).expect("edit")).1
        })
        .collect()
}

/// Writes 700 MiB files with a flush at the end, as adding a large file does, until told to stop.
fn load(folder: &Path, stop: Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
    let path = folder.join("large.bin");
    std::thread::spawn(move || {
        let piece = vec![0x5a_u8; 1 << 20];
        while !stop.load(Ordering::Relaxed) {
            let mut file = std::fs::File::create(&path).expect("create");
            for _ in 0..700 {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                file.write_all(&piece).expect("write");
            }
            file.sync_all().expect("sync");
        }
        let _ = std::fs::remove_file(&path);
    })
}

fn measure(name: &str, shape: Shape) {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("graph.db");
    let fixture = database(&path, shape);
    let blocks: Vec<NodeId> = fixture.pages.iter().filter_map(|page| fixture.graph.node(*page)?.children.first().copied()).collect();
    println!("\n{name}: {} pages, {} blocks", shape.pages, shape.blocks());

    // The First Open Converts the Fixture; the Later Ones Are What Switching Graphs Costs.
    Workspace::open(&path).expect("open").close().expect("close");
    let opened: Vec<_> = (0..5)
        .map(|_| {
            timed(|| {
                let workspace = Workspace::open(&path).expect("open");
                workspace.collect_blobs().expect("collect");
                workspace.close().expect("close");
            })
            .1
        })
        .collect();
    report("open, collect blobs, close", opened);

    let mut workspace = Workspace::open(&path).expect("open");
    report("save one text edit, idle disk", commits(&mut workspace, &blocks, 500));
    let stop = Arc::new(AtomicBool::new(false));
    let writer = load(folder.path(), stop.clone());
    std::thread::sleep(Duration::from_millis(500));
    report("save one text edit, while a file is written", commits(&mut workspace, &blocks, 500));
    stop.store(true, Ordering::Relaxed);
    writer.join().expect("writer");
    workspace.close().expect("close");

    // A Second Device: a Copy of the Database Takes Its Own Device Id.
    let copy = folder.path().join("peer.db");
    std::fs::copy(&path, &copy).expect("copy");
    let mut peer = Workspace::open(&copy).expect("open peer");
    for at in 0..6_000 {
        let edit = EditBlock {
            block: blocks[at % blocks.len()],
            content: format!("from another device {at}"),
        };
        peer.apply(edit).expect("edit");
    }
    let device = peer.store().device_id();
    let envelopes: Vec<_> = peer.store().unsent(1, 100_000).expect("unsent").into_iter().filter(|e| e.device == device).collect();
    let mut workspace = Workspace::open(&path).expect("open");
    workspace.start_hosting().expect("host");
    for (size, skip, pages) in [(1, 0, 10), (100, 10, 5), (500, 510, 5), (1_000, 3_010, 2)] {
        let taken = envelopes[skip..]
            .chunks(size)
            .take(pages)
            .map(|page| timed(|| workspace.apply_remote(None, page).expect("apply")).1)
            .collect::<Vec<_>>();
        report(&format!("apply {size} synced operations"), taken);
    }

    let popular = fixture.popular;
    let index = |call: &dyn Fn(&Workspace)| (0..20).map(|_| timed(|| call(&workspace)).1).collect::<Vec<_>>();
    report("hierarchy", index(&|w| _ = std::hint::black_box(w.read(|g| g.hierarchy()))));
    report("journals", index(&|w| _ = std::hint::black_box(w.read(|g| g.journals()))));
    report("favorites", index(&|w| _ = std::hint::black_box(w.read(|g| g.favorites()))));
    report("linked references, popular page", index(&|w| _ = std::hint::black_box(w.read(|g| w.index().backlinks(g, popular)))));
    report("unlinked references, popular page", index(&|w| _ = std::hint::black_box(w.read(|g| w.index().unlinked(g, popular)))));
    report("search \"a\"", index(&|w| _ = std::hint::black_box(w.read(|g| w.index().search(g, "a", 50)))));
    report("search \"graph outline\"", index(&|w| _ = std::hint::black_box(w.read(|g| w.index().search(g, "graph outline", 50)))));
    workspace.close().expect("close");
    peer.close().expect("close peer");
}

/* === Main === */

fn main() {
    measure("LARGE", Shape::LARGE);
    measure("HUGE", Shape::HUGE);
}
