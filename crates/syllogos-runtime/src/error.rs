/* ***
 *
 * Syllogos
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
use syllogos_domain::GraphError;
use syllogos_storage::StorageError;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

pub type Result<T, E = WorkspaceError> = std::result::Result<T, E>;

/* === Structs === */

/* === Enums === */

#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
    #[error(transparent)]
    Storage(#[from] StorageError),

    #[error("edit refused: {0}")]
    Refused(#[from] GraphError),

    #[error("edit history: {0}")]
    History(String),

    #[error("async executor: {0}")]
    Executor(#[from] std::io::Error),
}

/* === Traits === */

/* === Implementations === */

impl WorkspaceError {
    pub(crate) fn history(error: impl std::fmt::Display) -> Self {
        Self::History(error.to_string())
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
