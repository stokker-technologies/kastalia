/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Diagram failures. `Invalid` is the author's to fix and is shown under the block's source; the
// others are the machine's.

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

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The source does not parse or compile; the message names the line.
    #[error("{0}")]
    Invalid(String),

    /// The worker stopped without a diagram, so D2 itself failed on this source.
    #[error("D2 could not draw this diagram")]
    Failed,

    /// The worker took longer than its time limit and was stopped.
    #[error("D2 took too long to draw this diagram")]
    Timeout,

    #[error("diagram worker: {0}")]
    Worker(String),

    #[error("diagram image: {0}")]
    Image(String),
}

/* === Traits === */

/* === Implementations === */

impl From<kastalia_worker::Error> for Error {
    fn from(error: kastalia_worker::Error) -> Self {
        match error {
            kastalia_worker::Error::Timeout => Self::Timeout,
            kastalia_worker::Error::Stopped => Self::Failed,
            kastalia_worker::Error::Failed(message) => Self::Worker(message),
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */
