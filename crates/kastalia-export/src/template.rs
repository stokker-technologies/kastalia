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
// any helper by defining one of the same name. Project files are served at the virtual root.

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

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A template's files by path relative to its root, `template.typ` among them. The default template
/// has none and pages look as the built-in helpers style them.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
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
        if path.is_file() {
            let bytes = kastalia_typst::read_file(path, kastalia_typst::MAX_BYTES).map_err(|e| Error::Template(e.to_string()))?;
            let source = String::from_utf8(bytes).map_err(|e| Error::Template(format!("{}: {e}", path.display())))?;
            return Ok(Self::from_source(source));
        }
        let template = Self {
            files: kastalia_typst::scan(path).map_err(|e| Error::Template(e.to_string()))?.files,
        };
        if !template.files.contains_key(ENTRY) {
            return Err(Error::Template(format!("{} has no {ENTRY}", path.display())));
        }
        Ok(template)
    }
}

/* === Public Functions === */

/// Migrates one selected legacy template. Keep the old files and install the entry last.
/// An existing project file is never overwritten.
pub fn migrate(selected: &Path, user: &Path) -> Result<bool> {
    let fail = |e: kastalia_typst::Error| Error::Template(e.to_string());
    if kastalia_typst::scan(user).map_err(fail)?.files.contains_key(ENTRY) {
        return Ok(false);
    }
    let mut template = Template::load(selected)?;
    let entry = template.files.remove(ENTRY).ok_or_else(|| Error::Template("missing template.typ".into()))?;
    for (name, bytes) in template.files.into_iter().chain(std::iter::once((ENTRY.into(), entry))) {
        let path = kastalia_typst::destination(user, &name).map_err(fail)?;
        if !path.try_exists().map_err(|e| Error::Template(e.to_string()))? {
            kastalia_typst::atomic(&path, &bytes, false).map_err(fail)?;
        }
    }
    Ok(true)
}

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

    #[test]
    fn migration_preserves_both_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("Letter");
        let new = tmp.path().join("typst");
        std::fs::create_dir_all(old.join("assets")).unwrap();
        std::fs::write(old.join(ENTRY), "letter").unwrap();
        std::fs::write(old.join("assets/logo.svg"), "image").unwrap();
        std::fs::write(old.join("lib.typ"), "old").unwrap();
        kastalia_typst::scaffold(&new).unwrap();
        assert!(migrate(&old, &new).unwrap());
        assert_eq!(std::fs::read(new.join("assets/logo.svg")).unwrap(), b"image");
        assert_eq!(std::fs::read(old.join(ENTRY)).unwrap(), b"letter");
        assert_ne!(std::fs::read(new.join("lib.typ")).unwrap(), b"old");
        std::fs::write(new.join(ENTRY), "edited").unwrap();
        assert!(!migrate(&old, &new).unwrap());
        assert_eq!(std::fs::read(new.join(ENTRY)).unwrap(), b"edited");
    }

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
