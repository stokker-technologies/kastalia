/* ***
 *
 * Syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Composes the Syllogos graph, its Harmos edit history and SQLite persistence into one workspace.

/* === Modules === */

pub mod application;
pub mod error;
pub mod journal;
pub mod workspace;

/* === Re-Exports === */

pub use error::{Result, WorkspaceError};
pub use workspace::Workspace;

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
