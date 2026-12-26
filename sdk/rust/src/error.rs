/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Client failures: finding the server, reaching it, and what the graph answered.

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
#[non_exhaustive]
pub enum Error {
    /// Nothing serves the graph: open it in the app, or run `kastalia serve` on it.
    #[error("nothing serves the graph at {}; open it in the app or run `kastalia serve` on it", path.display())]
    NotServed { path: PathBuf },

    /// The endpoint file could not be read.
    #[error("endpoint file {}: {message}", path.display())]
    Endpoint { path: PathBuf, message: String },

    /// An argument the client cannot send, such as a malformed address or header.
    #[error("invalid argument: {0}")]
    Invalid(String),

    /// The connection could not be made.
    #[error("cannot connect: {0}")]
    Connect(#[from] tonic::transport::Error),

    /// An export's files could not be written.
    #[error("cannot write the export: {0}")]
    Write(#[from] std::io::Error),

    /// The graph answered with an error: `NotFound` for a missing page or block,
    /// `FailedPrecondition` for a refused edit or export, `PermissionDenied` for a read-only graph,
    /// `InvalidArgument` for a malformed request and `Unauthenticated` for a wrong token.
    #[error("{}: {}", .0.code(), .0.message())]
    Status(#[from] tonic::Status),
}

/* === Traits === */

/* === Implementations === */

impl Error {
    /// The gRPC status code of an error the graph answered with.
    pub fn code(&self) -> Option<tonic::Code> {
        match self {
            Self::Status(status) => Some(status.code()),
            _ => None,
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
