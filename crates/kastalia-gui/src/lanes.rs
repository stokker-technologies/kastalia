/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// What a key press costs on the UI thread as the shown page and the graph grow. GPUI's test platform
// shapes text more cheaply than a real one and paints nothing, so these are lower bounds.
//
// cargo test --release -p kastalia-gui lanes -- --ignored --nocapture --test-threads 1

/* === Imports === */

// Standard Library Imports
use std::time::{Duration, Instant};

// Third Party Imports
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt;

// Local Imports
use crate::app::tests::{act, open};
use crate::app::{Route, key};
use kastalia_domain::{EditBlock, InsertBlock, NodeId};

/* === Private Functions === */

fn report(name: &str, mut taken: Vec<Duration>) {
    taken.sort();
    let at = |share: f64| taken[((taken.len() - 1) as f64 * share) as usize].as_secs_f64() * 1e3;
    println!("{name:<56} n={:<4} p50={:>9.2} p95={:>9.2} max={:>9.2} ms", taken.len(), at(0.5), at(0.95), at(1.));
}

fn timed(call: impl FnOnce()) -> Duration {
    let started = Instant::now();
    call();
    started.elapsed()
}

/* === Tests === */

/// Types into the first block of a page of `blocks` blocks, in a graph with `others` other pages.
fn typing(cx: &mut TestAppContext, blocks: usize, others: usize) {
    let (window, outliner) = open(cx);
    let (page, first) = outliner.update(cx, |this, _| {
        for other in 0..others {
            let page = this.workspace.page(&format!("Other {other:05}")).unwrap();
            let block = this.workspace.read(|graph| graph.node(page).unwrap().children[0]);
            let content = format!("Mentions [[Long]] and *bold* words about item {other}");
            this.workspace.apply(EditBlock { block, content }).unwrap();
        }
        let page = this.workspace.page("Long").unwrap();
        let first = this.workspace.read(|graph| graph.node(page).unwrap().children[0]);
        for at in 1..blocks {
            let order = this.workspace.read(|graph| graph.order_at(page, at, None));
            let content = format!("Block {at} with *bold* text, a [[Other 00001]] link, #tag(\"work\") and enough words to fill a line");
            this.workspace
                .apply(InsertBlock {
                    block: NodeId::generate(),
                    parent: page,
                    order,
                    content,
                })
                .unwrap();
        }
        (page, first)
    });
    let name = format!("{blocks} blocks, {others} other pages");
    let shown = timed(|| act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.navigate(Route::Page(page), window, cx))));
    report(&format!("{name}: open the page"), vec![shown]);
    act(window, cx, |window, cx| window.click(("block", key(first)), cx));
    outliner.read_with(cx, |this, _| assert_eq!(this.editing, Some(first)));
    let typed = (0..30).map(|_| timed(|| act(window, cx, |window, cx| window.input("a", cx)))).collect();
    report(&format!("{name}: key press to laid out frame"), typed);
    let mut saves = Vec::new();
    for _ in 0..5 {
        act(window, cx, |window, cx| window.input("b", cx));
        cx.executor().advance_clock(Duration::from_millis(1600));
        saves.push(timed(|| cx.run_until_parked()));
    }
    report(&format!("{name}: autosave and the frame after it"), saves);
    let enters = (0..5).map(|_| timed(|| act(window, cx, |window, cx| window.press("enter", cx)))).collect();
    report(&format!("{name}: Enter"), enters);
}

#[gpui_kit::test]
#[ignore = "a measurement"]
fn lanes_typing_50(cx: &mut TestAppContext) {
    typing(cx, 50, 100);
}

#[gpui_kit::test]
#[ignore = "a measurement"]
fn lanes_typing_300(cx: &mut TestAppContext) {
    typing(cx, 300, 100);
}

#[gpui_kit::test]
#[ignore = "a measurement"]
fn lanes_typing_1000(cx: &mut TestAppContext) {
    typing(cx, 1_000, 100);
}

#[gpui_kit::test]
#[ignore = "a measurement"]
fn lanes_typing_big_graph(cx: &mut TestAppContext) {
    typing(cx, 50, 5_000);
}

/// Draws strokes on a drawing that already holds `strokes`.
fn drawing(cx: &mut TestAppContext, strokes: usize) {
    use kastalia_ink::Point;
    let (window, outliner) = open(cx);
    let first = outliner.update(cx, |this, _| {
        let today = this.workspace.today().unwrap();
        this.workspace.read(|graph| graph.node(today).unwrap().children[0])
    });
    act(window, cx, |window, cx| window.click(("block", key(first)), cx));
    act(window, cx, |window, cx| window.input("/drawing", cx));
    act(window, cx, |window, cx| window.press("enter", cx));
    let at = |x: f32, y: f32| Point { x, y, pressure: 0.5 };
    let (mut drags, mut releases) = (Vec::new(), Vec::new());
    for stroke in 0..strokes {
        let (left, top) = ((stroke % 40) as f32 * 12., (stroke / 40 % 30) as f32 * 9.);
        let measured = stroke + 20 >= strokes;
        outliner.update(cx, |this, cx| this.sketch_press(at(left, top), cx));
        for step in 1..=60 {
            let moved = timed(|| {
                outliner
                    .update(cx, |this, cx| this.sketch_drag(at(left + step as f32, top + (step % 7) as f32), gpui_kit::px(0.), false, cx));
                if measured {
                    cx.run_until_parked();
                }
            });
            if measured {
                drags.push(moved);
            }
        }
        let released = timed(|| {
            outliner.update(cx, |this, cx| this.sketch_release(cx));
            if measured {
                cx.run_until_parked();
            }
        });
        if measured {
            releases.push(released);
        }
    }
    report(&format!("drawing with {strokes} strokes: one pen move"), drags);
    report(&format!("drawing with {strokes} strokes: end of a stroke"), releases);
}

#[gpui_kit::test]
#[ignore = "a measurement"]
fn lanes_drawing_50(cx: &mut TestAppContext) {
    drawing(cx, 50);
}

#[gpui_kit::test]
#[ignore = "a measurement"]
fn lanes_drawing_500(cx: &mut TestAppContext) {
    drawing(cx, 500);
}

/// Imports a folder of Markdown files the way File > Import does, on this thread.
#[gpui_kit::test]
#[ignore = "a measurement"]
fn lanes_import(cx: &mut TestAppContext) {
    let (_, outliner) = open(cx);
    let folder = tempfile::tempdir().unwrap();
    for page in 0..1_000 {
        let text: String =
            (0..20).map(|line| format!("- line {line} links [[Page {}]] and says **more**\n", (page + line) % 1_000)).collect();
        std::fs::write(folder.path().join(format!("Page {page}.md")), text).unwrap();
    }
    let taken = timed(|| {
        outliner.update(cx, |this, _| kastalia_import::import_markdown(&mut this.workspace, folder.path()).unwrap());
    });
    report("import 1,000 Markdown files", vec![taken]);
}
