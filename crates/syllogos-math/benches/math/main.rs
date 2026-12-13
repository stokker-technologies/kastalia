/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Formula Measurements: loading the math font, typesetting a formula the first time a block shows
// it, and the cache lookup every later frame pays.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::hint::black_box;

// Third Party Imports
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};

// Local Imports
use syllogos_math::{Formulas, Request, Typesetter};

/* === Constants === */

/// An inline formula of the usual kind.
const INLINE: &str = "a^2 + b^2 = c^2";

/// A display formula with a fraction, limits and a matrix, the worst case of one layout.
const DISPLAY: &str = " sum_(i=1)^n i = (n(n+1))/2 quad mat(1, 2; 3, 4) ";

/* === Macros === */

criterion_group!(benches, typeset);
criterion_main!(benches);

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn request(source: &str) -> Request<'_> {
    Request { source, size: 16., scale: 2. }
}

fn typeset(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("math");
    group.bench_function("load_fonts", |bencher| bencher.iter(|| black_box(Typesetter::new())));

    // A Fresh Source Each Time, So Typst's Own Memoization Cannot Answer for the Layout.
    let typesetter = Typesetter::new();
    let mut counter = 0u64;
    for (name, source) in [("first_inline", INLINE), ("first_display", DISPLAY)] {
        group.bench_function(name, |bencher| {
            bencher.iter_batched(
                || {
                    counter += 1;
                    format!("{source} + {counter}")
                },
                |source| black_box(typesetter.typeset(&request(&source))),
                BatchSize::SmallInput,
            )
        });
    }

    let formulas = Formulas::new();
    formulas.get(&request(DISPLAY));
    group.bench_function("cached", |bencher| bencher.iter(|| black_box(formulas.get(black_box(&request(DISPLAY))))));
    group.finish();
}
