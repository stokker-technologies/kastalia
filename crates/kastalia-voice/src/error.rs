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

    /// The clip exceeds the synchronous recognition limit.
    #[error("Recordings over a minute need a shorter clip")]
    RecordingTooLong,

    /// A model could not be read, verified or installed.
    #[error("Whisper model: {0}")]
    Model(String),

    /// A model download was cancelled before publication.
    #[error("model download cancelled")]
    Cancelled,

    /// Local recognition or communication with the worker failed.
    #[error("Whisper worker: {0}")]
    Worker(String),

    /// The provider rejected the credential.
    #[error("invalid API key: {0}")]
    InvalidKey(String),

    /// The project has not enabled the requested API.
    #[error("API not enabled: {0}")]
    ApiNotEnabled(String),

    /// The caller lacks permission for this operation.
    #[error("permission denied: {0}")]
    PermissionDenied(String),

    /// The provider rejected the request parameters.
    #[error("invalid request: {0}")]
    InvalidRequest(String),

    /// The cache could not be checked or locked before synthesis.
    #[error("speech cache unavailable: {0}")]
    Cache(std::io::ErrorKind),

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
