/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Errors encountered while reading a book.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

use std::fmt;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/// A book or chapter that cannot be opened.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// Missing or invalid publication data or chapter index.
    Invalid(String),
    /// Encrypted content other than obfuscated fonts.
    Protected,
    /// A pre-paginated publication.
    FixedLayout,
    /// An archive, resource or document exceeded a reader limit.
    TooLarge,
}

/* === Traits === */

/* === Implementations === */

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(reason) => write!(f, "Invalid EPUB: {reason}"),
            Self::Protected => f.write_str("The book is encrypted"),
            Self::FixedLayout => f.write_str("Fixed-layout books are unsupported"),
            Self::TooLarge => f.write_str("The book exceeds a reader limit"),
        }
    }
}

impl std::error::Error for Error {}

/* === Public Functions === */

/* === Private Functions === */

pub(crate) fn invalid(reason: impl fmt::Display) -> Error {
    Error::Invalid(reason.to_string())
}

/* === Tests === */
