/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Spell checking for Kastalia blocks: which words of a block are prose, whether the chosen
//! languages' Hunspell dictionaries and the personal word list know them, and what a misspelled
//! word may have been meant to be.
#![deny(missing_docs)]

/* === Modules === */

pub mod catalog;
mod error;
mod personal;
mod speller;
mod words;

/* === Re-Exports === */

pub use catalog::{BUNDLED, LANGUAGES, Language};
pub use error::{Error, Result};
pub use personal::Personal;
pub use speller::{GUESSES, Speller};
pub use words::{prose, words};

/* === Public Functions === */

/// Loads the dictionaries of `languages` from `folder`, downloading the ones it lacks, into a
/// speller with the `personal` word list. A language that fails is left out and its error returned
/// beside the speller, so the others still check.
pub fn load(languages: &[String], folder: &std::path::Path, personal: Personal) -> (Speller, Vec<Error>) {
    let mut dictionaries = Vec::new();
    let mut errors = Vec::new();
    for code in languages {
        if dictionaries.iter().any(|(known, _)| known == code) {
            continue;
        }
        let loaded = if catalog::installed(code, folder) {
            catalog::load(code, folder)
        } else {
            catalog::download(code, folder).and_then(|_| catalog::load(code, folder))
        };
        match loaded {
            Ok(dictionary) => dictionaries.push((code.clone(), dictionary)),
            Err(error) => errors.push(error),
        }
    }
    (Speller::new(dictionaries, personal), errors)
}
