/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Drawing Measurements: reading a drawing of 200 strokes, as every view of a changed drawing block
// costs, outlining its strokes, as each paint of the canvas costs, and rasterizing it at 2x, as Copy
// costs.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::hint::black_box;

// Third Party Imports
use criterion::{Criterion, criterion_group, criterion_main};

// Local Imports
use kastalia_ink::{Colour, Drawing, Item, Point, Stroke, Tool, outline, png};

/* === Constants === */

/* === Macros === */

criterion_group!(benches, ink);
criterion_main!(benches);

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/// A drawing of 200 wavy strokes of 60 points each, about a page of handwriting.
fn handwriting() -> Drawing {
    let mut drawing = Drawing::new();
    drawing.set_height(600.);
    for index in 0..200 {
        let (left, top) = ((index % 10) as f32 * 70., (index / 10) as f32 * 28.);
        drawing.items.push(Item::Stroke(Stroke {
            tool: if index % 25 == 0 { Tool::Highlighter } else { Tool::Pen },
            colour: Colour::ALL[index % Colour::ALL.len()],
            width: 2.5,
            points: (0..60)
                .map(|step| {
                    let t = step as f32;
                    Point {
                        x: left + t,
                        y: top + (t / 4.).sin() * 8.,
                        pressure: 0.5 + (t / 7.).sin() * 0.3,
                    }
                })
                .collect(),
        }));
    }
    drawing
}

fn ink(c: &mut Criterion) {
    let drawing = handwriting();
    let body = drawing.body();
    let mut group = c.benchmark_group("ink");
    group.bench_function("parse_200_strokes", |b| b.iter(|| Drawing::parse(black_box(&body))));
    group.bench_function("outline_200_strokes", |b| {
        b.iter(|| black_box(&drawing).strokes().map(outline).map(|shape| shape.len()).sum::<usize>())
    });
    group.bench_function("png_200_strokes_2x", |b| b.iter(|| png(black_box(&drawing), 2., Colour::light, Some([255, 255, 255]), |_| None)));
    group.finish();
}

/* === Tests === */
