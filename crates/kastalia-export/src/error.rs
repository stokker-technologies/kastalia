/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Why a page could not be exported.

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

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("PDF worker: {0}")]
    Worker(String),

    #[error("the page no longer exists")]
    NoPage,

    #[error("the page does not typeset: {0}")]
    Typst(String),

    #[error("the export template cannot be read: {0}")]
    Template(String),

    #[error("the PDF cannot be written: {0}")]
    Pdf(String),

    #[error("the export cannot be written: {0}")]
    Write(String),
}

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
