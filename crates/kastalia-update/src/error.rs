/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Update failures: reaching the feed, reading it, a signature that does not hold, or an install
// this build cannot replace.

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
    #[error("update i/o: {0}")]
    Io(#[from] std::io::Error),

    #[error("cannot reach the update feed: {0}")]
    Network(String),

    #[error("the update feed is not valid: {0}")]
    Feed(String),

    #[error("the update is not signed by the expected key: {0}")]
    Signature(String),

    #[error("the download is larger than {0} bytes")]
    TooLarge(u64),

    #[error("{0}")]
    Unsupported(&'static str),
}

/* === Traits === */

/* === Implementations === */

impl From<reqwest::Error> for Error {
    fn from(error: reqwest::Error) -> Self {
        Self::Network(error.without_url().to_string())
    }
}

impl From<minisign_verify::Error> for Error {
    fn from(error: minisign_verify::Error) -> Self {
        Self::Signature(error.to_string())
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
