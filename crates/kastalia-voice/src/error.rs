/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Failures shared by speech and translation providers.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/// A provider or cache operation's result.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/* === Structs === */

/* === Enums === */

/// Failure of a speech or translation operation.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Input rejected before making a request.
    #[error("{0}")]
    Invalid(&'static str),

    /// The key or the project's API permissions were rejected.
    #[error("provider access denied: {0}")]
    Access(String),

    /// A usage or rate limit was reached.
    #[error("provider quota exceeded: {0}")]
    Quota(String),

    /// The service failed to handle the request.
    #[error("provider error: {0}")]
    Server(String),

    /// Another unsuccessful HTTP response.
    #[error("HTTP {0}: {1}")]
    Http(u16, String),

    /// Transport failure, including timeouts.
    #[error("network error: {0}")]
    Network(&'static str),

    /// The response was incomplete or malformed.
    #[error("invalid provider response: {0}")]
    Response(&'static str),

    /// The clip header or encoding did not match the requested format.
    #[error("invalid audio from speech provider")]
    InvalidAudio,
}

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
