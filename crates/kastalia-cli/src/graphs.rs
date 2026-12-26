/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// `kastalia graphs`: the app's graph list, one graph a line.

/* === Imports === */

// Local Imports
use crate::target::registry;

/* === Public Functions === */

pub fn run() -> Result<(), String> {
    let registry = registry()?;
    let width = registry.graphs.iter().map(|graph| graph.name.chars().count()).max().unwrap_or(0);
    for graph in &registry.graphs {
        let default = if registry.is_default(&graph.name) { "  (default)" } else { "" };
        println!("{:width$}  {}{default}", graph.name, graph.path.display());
    }
    if registry.graphs.is_empty() {
        eprintln!("no graphs yet; opening Kastalia makes the first one");
    }
    Ok(())
}
