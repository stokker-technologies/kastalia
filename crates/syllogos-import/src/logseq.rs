/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Logseq graphs.

/* === Modules === */

pub mod database;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;

// Third Party Imports

// Local Imports

/* === Constants === */

/// The origin imported ids derive from, so a Logseq id maps to the same Syllogos id on every import.
pub const ORIGIN: &str = "logseq";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Where Logseq keeps DB graphs: `logseq/graphs` in the home folder.
pub fn graphs_folder() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join("logseq").join("graphs"))
}

/* === Private Functions === */

/* === Tests === */
