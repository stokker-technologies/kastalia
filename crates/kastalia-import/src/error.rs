/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Errors an import reports.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;

// Third Party Imports

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

pub type Result<T, E = Error> = std::result::Result<T, E>;

/* === Structs === */

/* === Enums === */

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0} is not a Logseq graph: expected db.sqlite or a folder holding it")]
    NotAGraph(PathBuf),

    #[error("this Logseq graph uses schema {found}, which this build cannot read (it reads {supported})")]
    UnsupportedSchema { found: String, supported: &'static str },

    #[error("the Logseq graph is damaged: {0}")]
    Corrupt(String),

    #[error("{0} holds no Markdown files")]
    NotMarkdown(PathBuf),

    #[error("transit: {0}")]
    Transit(String),

    #[error("json: {0}")]
    Json(#[from] serde_json::Error),

    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error(transparent)]
    Workspace(#[from] kastalia_runtime::Error),
}

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
