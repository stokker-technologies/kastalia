/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Imports graphs from other outliners into a Kastalia workspace, one checked edit per page.

/* === Modules === */

pub mod error;
mod links;
pub mod logseq;
pub mod markdown;
pub mod markup;
pub mod outline;
pub mod task;
pub mod transit;

/* === Re-Exports === */

pub use error::{Error, Result};
pub use outline::{Import, Outline, Report, apply};

/* === Imports === */

// Standard Library Imports
use std::path::Path;

// Third Party Imports

// Local Imports
use kastalia_runtime::Workspace;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Imports the Logseq DB graph at `path`, its `db.sqlite` or its folder, into `workspace`.
pub fn import_logseq(workspace: &mut Workspace, path: &Path) -> Result<Report> {
    let outline = logseq::database::read(path)?;
    apply(workspace, logseq::ORIGIN, outline)
}

/// Imports the Markdown folder at `path`, a Logseq file graph or an Obsidian vault, or one Markdown
/// file, into `workspace`, with the files its blocks embed attached.
pub fn import_markdown(workspace: &mut Workspace, path: &Path) -> Result<Report> {
    let outline = markdown::read(path)?;
    apply(workspace, markdown::ORIGIN, outline)
}

/// Imports the outline folder at `path`, laid out like a Markdown folder but with its block text in
/// Kastalia's own markup, into `workspace`.
pub fn import_outline(workspace: &mut Workspace, path: &Path) -> Result<Report> {
    let outline = markdown::read_as(path, markdown::Dialect::Kastalia)?;
    apply(workspace, markdown::OUTLINE_ORIGIN, outline)
}

/* === Private Functions === */

/* === Tests === */
