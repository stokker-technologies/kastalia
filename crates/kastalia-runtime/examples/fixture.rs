/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Writes a generated graph to a database file, for trying the app and profiling it at scale.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports

use kastalia_domain::fixture::{self, Shape};
use kastalia_storage::{Cause, Context, Store};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/// `cargo run --release -p kastalia-runtime --example fixture -- <path> [pages]` writes about twenty
/// blocks per page, a thousand pages by default.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args().skip(1);
    let path = arguments.next().ok_or("usage: fixture <path> [pages]")?;
    let pages = arguments.next().map(|pages| pages.parse()).transpose()?.unwrap_or(Shape::LARGE.pages);
    let shape = Shape { pages, ..Shape::LARGE };
    let fixture = fixture::generate(shape);
    let mut store = Store::open(&path)?;
    let context = Context {
        actor: "fixture",
        ops: &[],
        cause: Cause::Edit,
        edit: "generate",
        remote: None,
        whole: false,
    };
    let written = store.sync(&fixture.graph, context)?;
    println!("wrote {written} nodes to {path}");
    Ok(())
}

/* === Tests === */
