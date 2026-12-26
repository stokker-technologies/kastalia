/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Blob store failures.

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
    #[error("blob i/o: {0}")]
    Io(#[from] std::io::Error),

    #[error("{0:?} is not a SHA-256 in lowercase hexadecimal")]
    InvalidHash(String),

    #[error("no blob {0}")]
    Missing(String),

    #[error("blob {0} does not match its hash")]
    Corrupt(String),

    #[error("blob exceeds the {0} byte limit")]
    Limit(u64),

    #[error("remote blob store: {0}")]
    Remote(String),

    /// The root holds a layout this build cannot read, such as one a newer build wrote. It is left untouched.
    #[error(transparent)]
    Incompatible(Box<harmos_storage::Incompatible>),
}

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
