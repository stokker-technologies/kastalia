/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Why a formula could not be typeset. The view falls back to showing its source.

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
    #[error("the formula is empty")]
    Empty,

    #[error("formulas cannot use Typst code; write \\# for a literal hash")]
    Code,

    #[error("{0}")]
    Typst(String),

    #[error("Typst took longer than {} seconds and was stopped", crate::snippet::TIME_LIMIT.as_secs())]
    Timeout,

    #[error("Typst stopped before it finished, most likely past its memory limit of {} MB", crate::snippet::MEMORY_LIMIT / (1024 * 1024))]
    Stopped,

    #[error("the result is too large to show")]
    TooLarge,

    #[error("cannot start Typst: {0}")]
    Worker(String),
}

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
