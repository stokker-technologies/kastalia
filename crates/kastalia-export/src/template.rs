/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// An export template: a Typst file, or a folder whose `template.typ` is the entry and whose other
// files (logos, imported modules) it may read by relative path. Every export imports the built-in
// helpers (`kastalia.typ`) and then the template, so a template defines `template` and may replace
// any helper by defining one of the same name. Its files are served under `/template/`.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;
use std::path::Path;

// Third Party Imports

// Local Imports
use crate::{Error, Result};

/* === Constants === */

/// The entry file of a template folder, and the name a single-file template is served under.
pub const ENTRY: &str = "template.typ";

/// The most files a template folder may hold, so a mistaken folder cannot load a whole disk.
const MAX_FILES: usize = 256;

/// The most bytes a template may hold in all.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A template's files by path relative to its root, `template.typ` among them. The default template
/// has none and pages look as the built-in helpers style them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Template {
    pub files: BTreeMap<String, Vec<u8>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Template {
    /// A template of one Typst source.
    pub fn from_source(source: impl Into<String>) -> Self {
        Self {
            files: BTreeMap::from([(ENTRY.to_owned(), source.into().into_bytes())]),
        }
    }

    /// Reads the template at `path`: a `.typ` file, or a folder holding `template.typ`.
    pub fn load(path: &Path) -> Result<Self> {
        let failed = |error: std::io::Error| Error::Template(format!("{}: {error}", path.display()));
        if path.is_file() {
            return Ok(Self::from_source(std::fs::read_to_string(path).map_err(failed)?));
        }
        let mut template = Self::default();
        let mut bytes = 0;
        let mut pending = vec![(path.to_path_buf(), String::new())];
        while let Some((folder, prefix)) = pending.pop() {
            for entry in std::fs::read_dir(&folder).map_err(failed)? {
                let entry = entry.map_err(failed)?;
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
                if name.starts_with('.') {
                    continue;
                }
                let relative = format!("{prefix}{name}");
                let kind = entry.file_type().map_err(failed)?;
                if kind.is_dir() {
                    pending.push((entry.path(), format!("{relative}/")));
                    continue;
                }
                if !kind.is_file() {
                    continue;
                }
                bytes += entry.metadata().map_err(failed)?.len();
                if template.files.len() >= MAX_FILES || bytes > MAX_BYTES {
                    return Err(Error::Template(format!("{} holds more than {MAX_FILES} files or 64 MB", path.display())));
                }
                template.files.insert(relative, std::fs::read(entry.path()).map_err(failed)?);
            }
        }
        if !template.files.contains_key(ENTRY) {
            return Err(Error::Template(format!("{} has no {ENTRY}", path.display())));
        }
        Ok(template)
    }
}

/* === Public Functions === */

/// The templates in `directory`, by name, sorted: each `.typ` file by its stem and each folder that
/// holds `template.typ` by its name.
pub fn discover(directory: &Path) -> Vec<(String, std::path::PathBuf)> {
    let Ok(entries) = std::fs::read_dir(directory) else { return Vec::new() };
    let mut templates: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter_map(|path| {
            let usable = match path.is_dir() {
                true => path.join(ENTRY).is_file(),
                false => path.extension().is_some_and(|extension| extension == "typ"),
            };
            let name = match path.is_dir() {
                true => path.file_name()?.to_str()?,
                false => path.file_stem()?.to_str()?,
            };
            (usable && !name.starts_with('.')).then(|| (name.to_owned(), path.clone()))
        })
        .collect();
    templates.sort();
    templates
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn files_and_folders_are_templates() {
        let root = std::env::temp_dir().join(format!("kastalia-templates-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Letter/assets")).unwrap();
        std::fs::create_dir_all(root.join("Empty")).unwrap();
        std::fs::write(root.join("Plain.typ"), "#let template(body) = body").unwrap();
        std::fs::write(root.join("notes.txt"), "").unwrap();
        std::fs::write(root.join("Letter/template.typ"), "#let template(body) = body").unwrap();
        std::fs::write(root.join("Letter/assets/logo.svg"), "<svg/>").unwrap();
        let found: Vec<String> = discover(&root).into_iter().map(|(name, _)| name).collect();
        assert_eq!(found, ["Letter", "Plain"]);
        let letter = Template::load(&root.join("Letter")).unwrap();
        assert_eq!(letter.files.keys().collect::<Vec<_>>(), ["assets/logo.svg", "template.typ"]);
        assert_eq!(Template::load(&root.join("Plain.typ")).unwrap().files.len(), 1);
        assert!(matches!(Template::load(&root.join("Empty")), Err(Error::Template(_))));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
