/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Workspace failures.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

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
    #[error("the graph is read-only")]
    ReadOnly,

    #[error("the original graph is no longer open")]
    StaleSession,

    #[error("the graph changed since the plugin read it")]
    StaleRevision,

    #[error("Typst project: {0}")]
    Project(String),

    #[error(transparent)]
    ProjectFolder(#[from] kastalia_typst::Error),

    #[error(transparent)]
    Storage(#[from] kastalia_storage::Error),

    #[error("edit refused: {0}")]
    Refused(#[from] kastalia_domain::Error),

    #[error("edit history: {0}")]
    History(String),

    #[error("async executor: {0}")]
    Executor(#[from] std::io::Error),

    #[error("the graph {} is open for writing in another workspace or process", path.display())]
    Locked { path: std::path::PathBuf },

    #[error("graph lock: {0}")]
    Lock(std::io::Error),

    #[error(transparent)]
    Blob(#[from] kastalia_blobs::Error),

    #[error("storage layout: {0}")]
    Layout(String),
}

/* === Traits === */

/* === Implementations === */

impl Error {
    pub(crate) fn history(error: impl std::fmt::Display) -> Self {
        Self::History(error.to_string())
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
