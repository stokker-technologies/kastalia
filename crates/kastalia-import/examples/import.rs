/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Imports a Logseq DB graph into a Kastalia graph from the command line:
// `cargo run -p kastalia-import --example import -- <graph.db> <logseq graph folder or db.sqlite>`.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;

// Third Party Imports

// Local Imports
use kastalia_import::import_logseq;
use kastalia_runtime::Workspace;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let (Some(target), Some(source)) = (args.next(), args.next()) else {
        return Err("usage: import <graph.db> <logseq graph folder or db.sqlite>".into());
    };
    let mut workspace = Workspace::open(&target)?;
    let started = std::time::Instant::now();
    let report = import_logseq(&mut workspace, &source)?;
    println!("{} ({} ms)", report.summary(), started.elapsed().as_millis());
    workspace.close()?;
    Ok(())
}

/* === Private Functions === */

/* === Tests === */
