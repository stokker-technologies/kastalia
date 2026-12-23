/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// SDK failures. Each variant names what a caller can act on: a missing graph, a lock held by the app,
// a refused edit, or a write on a read-only graph.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;

// Third Party Imports

// Local Imports
use crate::model::NodeId;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

pub type Result<T, E = Error> = std::result::Result<T, E>;

/* === Structs === */

/* === Enums === */

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// No graph at the path, and the options did not ask to create one.
    #[error("no graph at {}", path.display())]
    NotFound { path: PathBuf },

    /// Another process, such as the desktop app, has the graph open for writing. Open it read-only
    /// to read alongside it.
    #[error("the graph {} is open for writing elsewhere, such as in the app; open it read-only to read it", path.display())]
    Locked { path: PathBuf },

    /// The graph was opened read-only.
    #[error("the graph is open read-only")]
    ReadOnly,

    /// No live node has the id, or it is not the kind the call needs.
    #[error("no {kind} {id}")]
    Missing { kind: &'static str, id: NodeId },

    /// The graph refused the edit, such as a move into the block's own subtree.
    #[error("edit refused: {0}")]
    Refused(kastalia_domain::Error),

    /// An argument the graph cannot hold, such as an empty page title.
    #[error("invalid argument: {0}")]
    Invalid(String),

    #[error(transparent)]
    Storage(#[from] kastalia_storage::Error),

    #[error(transparent)]
    Blob(#[from] kastalia_blobs::Error),

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Runtime(kastalia_runtime::Error),

    /// Pages could not be exported, such as when the export template does not compile.
    #[error("{0}")]
    Export(String),

    /// Syncing with a shared graph's host failed, such as when it cannot be reached.
    #[error("sync: {0}")]
    Sync(String),

    #[error("sign in again")]
    SignIn,

    /// Someone's keys were replaced without their Recovery Phrase, so a person has to compare the new
    /// ones with them first.
    #[error("the keys of {0} changed without their Recovery Phrase; compare the new number with them in Share first")]
    Unconfirmed(String),

    /// The host of a shared graph refused this device.
    #[error("the host refused: {0}")]
    Denied(String),
}

/* === Traits === */

/* === Implementations === */

impl From<kastalia_runtime::Error> for Error {
    fn from(error: kastalia_runtime::Error) -> Self {
        match error {
            kastalia_runtime::Error::Locked { path } => Self::Locked { path },
            kastalia_runtime::Error::Refused(error) => Self::Refused(error),
            kastalia_runtime::Error::Storage(error) => Self::Storage(error),
            kastalia_runtime::Error::Blob(error) => Self::Blob(error),
            error => Self::Runtime(error),
        }
    }
}

impl From<kastalia_domain::Error> for Error {
    fn from(error: kastalia_domain::Error) -> Self {
        Self::Refused(error)
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
