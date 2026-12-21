/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Where dictionaries come from. English (United States) ships with the app. Every other language
//! in [`LANGUAGES`] is downloaded once, when it is first chosen, from the `wooorm/dictionaries`
//! collection at a pinned commit, into the dictionaries folder; each keeps its own licence beside it
//! and the app distributes none of them. Any other Hunspell dictionary, an `index.aff` and
//! `index.dic` in a folder of its own there, is offered by its folder's name.

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};
use std::time::Duration;

// Third Party Imports
use spellbook::Dictionary;

// Local Imports
use crate::error::{Error, Result};

/* === Constants === */

/// The language that ships with the app.
pub const BUNDLED: &str = "en";

/// The commit of `wooorm/dictionaries` the downloads are read from, so a dictionary never changes
/// under the app.
const COMMIT: &str = "8cfea406b505e4d7df52d5a19bce525df98c54ab";

/// The files of a dictionary, in its folder: affixes, words and licence.
const AFFIXES: &str = "index.aff";
const WORDS: &str = "index.dic";
const LICENCE: &str = "license";

/// How long a download may take.
const TIMEOUT: Duration = Duration::from_secs(120);

/// Every language that can be downloaded, by its code in the collection.
pub const LANGUAGES: &[Language] = &[
    Language {
        code: "bg",
        name: "Bulgarian",
        licence: "(GPL-2.0 OR LGPL-2.1 OR MPL-1.1)",
    },
    Language {
        code: "br",
        name: "Breton",
        licence: "(GPL-2.0 OR LGPL-2.1 OR MPL-1.1)",
    },
    Language {
        code: "ca",
        name: "Catalan",
        licence: "(GPL-2.0 OR LGPL-2.1)",
    },
    Language {
        code: "ca-valencia",
        name: "Catalan (Valencia)",
        licence: "(GPL-2.0 OR LGPL-2.1)",
    },
    Language {
        code: "cs",
        name: "Czech",
        licence: "GPL-2.0",
    },
    Language {
        code: "cy",
        name: "Welsh",
        licence: "LGPL-3.0",
    },
    Language {
        code: "da",
        name: "Danish",
        licence: "(GPL-2.0 OR LGPL-2.1 OR MPL-1.1)",
    },
    Language {
        code: "de",
        name: "German",
        licence: "(GPL-2.0 OR GPL-3.0)",
    },
    Language {
        code: "de-AT",
        name: "German (Austria)",
        licence: "(GPL-2.0 OR GPL-3.0)",
    },
    Language {
        code: "de-CH",
        name: "German (Switzerland)",
        licence: "(GPL-2.0 OR GPL-3.0)",
    },
    Language {
        code: "el",
        name: "Greek",
        licence: "(GPL-2.0 OR LGPL-2.1 OR MPL-1.1)",
    },
    Language {
        code: "el-polyton",
        name: "Greek (Polyton)",
        licence: "GPL-3.0",
    },
    Language {
        code: "en",
        name: "English (United States)",
        licence: "(MIT AND BSD)",
    },
    Language {
        code: "en-AU",
        name: "English (Australia)",
        licence: "(MIT AND BSD)",
    },
    Language {
        code: "en-CA",
        name: "English (Canada)",
        licence: "(MIT AND BSD)",
    },
    Language {
        code: "en-GB",
        name: "English (United Kingdom)",
        licence: "(MIT AND BSD)",
    },
    Language {
        code: "en-ZA",
        name: "English (South Africa)",
        licence: "LGPL-2.1",
    },
    Language {
        code: "eo",
        name: "Esperanto",
        licence: "GPL-2.0",
    },
    Language {
        code: "es",
        name: "Spanish",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-AR",
        name: "Spanish (Argentina)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-BO",
        name: "Spanish (Bolivia)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-CL",
        name: "Spanish (Chile)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-CO",
        name: "Spanish (Colombia)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-CR",
        name: "Spanish (Costa Rica)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-CU",
        name: "Spanish (Cuba)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-DO",
        name: "Spanish (Dominican Republic)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-EC",
        name: "Spanish (Ecuador)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-GT",
        name: "Spanish (Guatemala)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-HN",
        name: "Spanish (Honduras)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-MX",
        name: "Spanish (Mexico)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-NI",
        name: "Spanish (Nicaragua)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-PA",
        name: "Spanish (Panama)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-PE",
        name: "Spanish (Peru)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-PH",
        name: "Spanish (Philippines)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-PR",
        name: "Spanish (Puerto Rico)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-PY",
        name: "Spanish (Paraguay)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-SV",
        name: "Spanish (El Salvador)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-US",
        name: "Spanish (United States of America)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-UY",
        name: "Spanish (Uruguay)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "es-VE",
        name: "Spanish (Venezuela)",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-1.1)",
    },
    Language {
        code: "et",
        name: "Estonian",
        licence: "LGPL-2.1",
    },
    Language {
        code: "eu",
        name: "Basque",
        licence: "GPL-2.0",
    },
    Language {
        code: "fa",
        name: "Persian",
        licence: "Apache-2.0",
    },
    Language {
        code: "fo",
        name: "Faroese",
        licence: "(GPL-2.0 OR LGPL-2.1 OR MPL-1.1)",
    },
    Language {
        code: "fr",
        name: "French",
        licence: "MPL-2.0",
    },
    Language {
        code: "fur",
        name: "Friulian",
        licence: "GPL-2.0",
    },
    Language {
        code: "fy",
        name: "Western Frisian",
        licence: "GPL-3.0",
    },
    Language {
        code: "ga",
        name: "Irish",
        licence: "GPL-2.0",
    },
    Language {
        code: "gd",
        name: "Scottish Gaelic",
        licence: "GPL-3.0",
    },
    Language {
        code: "gl",
        name: "Galician",
        licence: "GPL-3.0",
    },
    Language {
        code: "he",
        name: "Hebrew",
        licence: "AGPL-3.0",
    },
    Language {
        code: "hr",
        name: "Croatian",
        licence: "(LGPL-2.1 OR SISSL)",
    },
    Language {
        code: "hu",
        name: "Hungarian",
        licence: "(GPL-2.0 OR LGPL-2.1 OR MPL-1.1)",
    },
    Language {
        code: "hy",
        name: "Armenian",
        licence: "(GPL-2.0 OR LGPL-2.1 OR MPL-1.1)",
    },
    Language {
        code: "hyw",
        name: "Western Armenian",
        licence: "(GPL-2.0 OR LGPL-2.1 OR MPL-1.1)",
    },
    Language {
        code: "ia",
        name: "Interlingua",
        licence: "GPL-3.0",
    },
    Language {
        code: "ie",
        name: "Interlingue",
        licence: "Apache-2.0",
    },
    Language {
        code: "is",
        name: "Icelandic",
        licence: "CC-BY-SA-3.0",
    },
    Language {
        code: "it",
        name: "Italian",
        licence: "GPL-3.0",
    },
    Language {
        code: "ka",
        name: "Georgian",
        licence: "MIT",
    },
    Language {
        code: "ko",
        name: "Korean",
        licence: "(GPL-2.0 OR LGPL-2.1 OR MPL-1.1)",
    },
    Language {
        code: "la",
        name: "Latin",
        licence: "GPL-2.0",
    },
    Language {
        code: "lb",
        name: "Luxembourgish",
        licence: "EUPL-1.1",
    },
    Language {
        code: "lt",
        name: "Lithuanian",
        licence: "BSD-3-Clause",
    },
    Language {
        code: "ltg",
        name: "Latgalian",
        licence: "LGPL-2.1",
    },
    Language {
        code: "lv",
        name: "Latvian",
        licence: "LGPL-2.1",
    },
    Language {
        code: "mk",
        name: "Macedonian",
        licence: "GPL-3.0",
    },
    Language {
        code: "mn",
        name: "Mongolian",
        licence: "LPPL-1.3c",
    },
    Language {
        code: "nb",
        name: "Norwegian Bokmål",
        licence: "GPL-2.0",
    },
    Language {
        code: "nds",
        name: "Low German",
        licence: "GPL-3.0",
    },
    Language {
        code: "ne",
        name: "Nepali",
        licence: "LGPL-2.1",
    },
    Language {
        code: "nl",
        name: "Dutch",
        licence: "(BSD-3-Clause OR CC-BY-3.0)",
    },
    Language {
        code: "nn",
        name: "Norwegian Nynorsk",
        licence: "GPL-2.0",
    },
    Language {
        code: "oc",
        name: "Occitan",
        licence: "GPL-2.0",
    },
    Language {
        code: "pl",
        name: "Polish",
        licence: "(GPL-3.0 OR LGPL-3.0 OR MPL-2.0)",
    },
    Language {
        code: "pt",
        name: "Portuguese",
        licence: "(LGPL-3.0 OR MPL-2.0)",
    },
    Language {
        code: "pt-PT",
        name: "Portuguese (Portugal)",
        licence: "(GPL-2.0 OR LGPL-2.1 OR MPL-1.1)",
    },
    Language {
        code: "ro",
        name: "Romanian",
        licence: "(GPL-2.0 OR LGPL-2.1 OR MPL-1.1)",
    },
    Language {
        code: "ru",
        name: "Russian",
        licence: "BSD-3-Clause",
    },
    Language {
        code: "rw",
        name: "Kinyarwanda",
        licence: "GPL-3.0",
    },
    Language {
        code: "sk",
        name: "Slovak",
        licence: "(GPL-2.0 OR LGPL-2.1 OR MPL-1.1)",
    },
    Language {
        code: "sl",
        name: "Slovenian",
        licence: "(GPL-3.0 OR LGPL-2.1)",
    },
    Language {
        code: "sr",
        name: "Serbian",
        licence: "(GPL-2.0 OR LGPL-2.1 OR MPL-1.1 OR CC-BY-SA-3.0)",
    },
    Language {
        code: "sr-Latn",
        name: "Serbian (Latin Script)",
        licence: "(GPL-2.0 OR LGPL-2.1 OR MPL-1.1 OR CC-BY-SA-3.0)",
    },
    Language {
        code: "sv",
        name: "Swedish",
        licence: "LGPL-3.0",
    },
    Language {
        code: "sv-FI",
        name: "Swedish (Finland)",
        licence: "LGPL-3.0",
    },
    Language {
        code: "tk",
        name: "Turkmen",
        licence: "Apache-2.0",
    },
    Language {
        code: "tr",
        name: "Turkish",
        licence: "MIT",
    },
    Language {
        code: "uk",
        name: "Ukrainian",
        licence: "GPL-3.0",
    },
    Language {
        code: "vi",
        name: "Vietnamese",
        licence: "GPL-2.0",
    },
];

/* === Structs === */

/// A language whose dictionary the app knows where to find.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Language {
    /// The language's code, such as `de-CH`, which also names its folder.
    pub code: &'static str,

    /// Its name in English, as menus show it.
    pub name: &'static str,

    /// The licence its dictionary is under, as its source states it.
    pub licence: &'static str,
}

/* === Public Functions === */

/// The language known by `code`.
pub fn language(code: &str) -> Option<&'static Language> {
    LANGUAGES.iter().find(|language| language.code == code)
}

/// The name menus show for `code`: the language's name, or the code of a folder the person added.
pub fn name(code: &str) -> String {
    language(code).map_or_else(|| code.to_owned(), |language| language.name.to_owned())
}

/// The dictionary that ships with the app.
pub fn bundled() -> Result<Dictionary> {
    let affixes = include_str!("../dictionaries/en/index.aff");
    let words = include_str!("../dictionaries/en/index.dic");
    Dictionary::new(affixes, words).map_err(|error| Error::Parse(BUNDLED.to_owned(), error.to_string()))
}

/// Whether the dictionary for `code` can be loaded without a download.
pub fn installed(code: &str, folder: &Path) -> bool {
    code == BUNDLED || installed_folder(code, folder)
}

/// The codes of the dictionaries in `folder` that are not in [`LANGUAGES`]: ones the person added.
pub fn added(folder: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut codes: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|code| code != BUNDLED && language(code).is_none() && installed(code, folder))
        .collect();
    codes.sort();
    codes
}

/// Reads the dictionary for `code`: the bundled one, or the one in its folder under `folder`.
pub fn load(code: &str, folder: &Path) -> Result<Dictionary> {
    if code == BUNDLED && !installed_folder(code, folder) {
        return bundled();
    }
    let dir = folder.join(code);
    let read = |name: &str| -> Result<String> {
        let bytes = std::fs::read(dir.join(name)).map_err(|error| Error::Io(dir.join(name), error))?;
        Ok(String::from_utf8(bytes).unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned()))
    };
    let (affixes, words) = (read(AFFIXES)?, read(WORDS)?);
    Dictionary::new(&affixes, &words).map_err(|error| Error::Parse(code.to_owned(), error.to_string()))
}

/// Downloads the dictionary for `code` into its folder under `folder`, with its licence. The files
/// land under a temporary name first, so an interrupted download never leaves half a dictionary.
pub fn download(code: &str, folder: &Path) -> Result<PathBuf> {
    let language = language(code).ok_or_else(|| Error::Unknown(code.to_owned()))?;
    let client = reqwest::blocking::Client::builder()
        .timeout(TIMEOUT)
        .user_agent(concat!("Kastalia/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|error| Error::Download(code.to_owned(), error.to_string()))?;
    let dir = folder.join(language.code);
    let partial = folder.join(format!(".{}.partial", language.code));
    let _ = std::fs::remove_dir_all(&partial);
    std::fs::create_dir_all(&partial).map_err(|error| Error::Io(partial.clone(), error))?;
    for name in [AFFIXES, WORDS, LICENCE] {
        let url = format!("https://raw.githubusercontent.com/wooorm/dictionaries/{COMMIT}/dictionaries/{}/{name}", language.code);
        let response = client
            .get(&url)
            .send()
            .and_then(reqwest::blocking::Response::error_for_status)
            .and_then(reqwest::blocking::Response::bytes)
            .map_err(|error| Error::Download(code.to_owned(), error.to_string()))?;
        std::fs::write(partial.join(name), &response).map_err(|error| Error::Io(partial.join(name), error))?;
    }
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::rename(&partial, &dir).map_err(|error| Error::Io(dir.clone(), error))?;
    Ok(dir)
}

/* === Private Functions === */

/// Whether `folder` holds a dictionary for `code` of its own, which wins over the bundled one.
fn installed_folder(code: &str, folder: &Path) -> bool {
    folder.join(code).join(AFFIXES).is_file() && folder.join(code).join(WORDS).is_file()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_dictionary_loads() {
        let dictionary = bundled().unwrap();
        assert!(dictionary.check("world") && !dictionary.check("wrold"));
    }

    #[test]
    fn languages_have_unique_codes() {
        let mut codes: Vec<&str> = LANGUAGES.iter().map(|language| language.code).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), LANGUAGES.len());
        assert!(language(BUNDLED).is_some());
    }

    #[test]
    fn added_folders_are_offered_and_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let own = dir.path().join("x-custom");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join(AFFIXES), "SET UTF-8\n").unwrap();
        std::fs::write(own.join(WORDS), "2\nkastalia\nhello\n").unwrap();
        assert_eq!(added(dir.path()), ["x-custom"]);
        assert!(load("x-custom", dir.path()).unwrap().check("kastalia"));
        assert!(load(BUNDLED, dir.path()).unwrap().check("world"));
    }
}
