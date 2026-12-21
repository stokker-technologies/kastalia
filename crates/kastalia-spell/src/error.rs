/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;

/* === Type Aliases === */

/// A spell-checking result.
pub type Result<T> = std::result::Result<T, Error>;

/* === Enums === */

/// Why a dictionary could not be had.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A dictionary file could not be read or written.
    #[error("{0}: {1}")]
    Io(PathBuf, #[source] std::io::Error),

    /// A dictionary's files are not a Hunspell dictionary this can read.
    #[error("the {0} dictionary cannot be read: {1}")]
    Parse(String, String),

    /// A dictionary could not be downloaded.
    #[error("the {0} dictionary could not be downloaded: {1}")]
    Download(String, String),

    /// No dictionary is known by this code.
    #[error("no dictionary is known for {0}")]
    Unknown(String),
}
