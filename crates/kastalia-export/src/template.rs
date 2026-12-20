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
use std::fs;
use std::path::{Path, PathBuf};

// Third Party Imports

// Local Imports
use kastalia_domain::layout::BUILT_IN_TEMPLATE;
use kastalia_typst::{self as project, Project};

use crate::{Error, Result};

/* === Constants === */

/// The entry of a template folder and the default at the project root.
pub const ENTRY: &str = project::TEMPLATE;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A template's files by path relative to its root, `template.typ` among them. The default template
/// has none and pages look as the built-in helpers style them.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Template {
    pub files: BTreeMap<String, Vec<u8>>,
}

/// Names with newly installed files and names that could not be migrated.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Migration {
    /// Named templates with at least one newly copied file.
    pub copied: Vec<String>,
    /// Refused paths or names. Retrying the same files cannot fix them.
    pub skipped: Vec<String>,
    /// A choice absent from the old directory. Preserve it for a retry.
    pub missing_selected: Option<String>,
    /// Copy failures by template name. Retry these after correcting the problem.
    pub failed: BTreeMap<String, String>,
    /// The selected template was installed as the root template.
    pub default_copied: bool,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Migration {
    fn problem(&mut self, name: String, error: project::Error) {
        match error {
            project::Error::Path(_) => self.skipped.push(name),
            _ => {
                self.failed.insert(name, error.to_string());
            }
        }
    }
}

impl Template {
    /// A template of one Typst source.
    pub fn from_source(source: impl Into<String>) -> Self {
        Self {
            files: BTreeMap::from([(ENTRY.to_owned(), source.into().into_bytes())]),
        }
    }

    /// Reads the template at `path`: a `.typ` file, or a folder holding `template.typ`.
    pub fn load(path: &Path) -> Result<Self> {
        load_legacy(path).map_err(fail)
    }
}

/* === Public Functions === */

/// Sorted Page Settings choices. The built-in choice has its own reserved property value.
pub fn names(project: &Project) -> Vec<String> {
    project.templates().keys().filter(|name| *name != BUILT_IN_TEMPLATE).cloned().collect()
}

/// Copy every legacy template by name. The selected one also supplies the root default.
/// Install entries last and preserve existing files, including edits made between retries.
pub fn migrate(old: &Path, selected: Option<&str>, user: &Path) -> Result<Migration> {
    let candidates = legacy(old)?;
    let mut report = Migration {
        missing_selected: selected
            .filter(|name| *name != BUILT_IN_TEMPLATE && !candidates.iter().any(|(found, _)| found == name))
            .map(str::to_owned),
        ..Migration::default()
    };
    if candidates.is_empty() {
        return Ok(report);
    }
    project::check_roots(old, user).map_err(fail)?;
    let mut sizes: BTreeMap<_, _> = project::scan(user).map_err(fail)?.files.into_iter().map(|(path, bytes)| (path, bytes.len())).collect();
    for (name, path) in candidates {
        if name.trim() != name {
            report.skipped.push(name);
            continue;
        }
        let template = match load_legacy(&path) {
            Ok(template) => template,
            Err(error) => {
                report.problem(name, error);
                continue;
            }
        };
        let entry = if path.is_dir() { format!("templates/{name}/{ENTRY}") } else { format!("templates/{name}.typ") };
        match install(user, &mut sizes, &template, &entry) {
            Ok(true) => report.copied.push(name.clone()),
            Ok(false) => {}
            Err(error) => {
                report.problem(name, error);
                continue;
            }
        }
        if selected == Some(&name) && name != BUILT_IN_TEMPLATE {
            let had_default = sizes.contains_key(ENTRY);
            match install(user, &mut sizes, &template, ENTRY) {
                Ok(_) => report.default_copied |= !had_default,
                Err(error) => report.problem(name, error),
            }
        }
    }
    report.copied.dedup();
    report.skipped.dedup();
    Ok(report)
}

/// Legacy templates in a settings directory, before migration.
pub fn discover(directory: &Path) -> Vec<(String, PathBuf)> {
    legacy(directory).unwrap_or_default().into_iter().filter(|(name, _)| name.trim() == name).collect()
}

/* === Private Functions === */

pub(crate) fn resolve<'a>(project: &'a Project, choice: Option<&str>) -> Result<Option<&'a str>> {
    match choice {
        None => Ok(project.files().contains_key(ENTRY).then_some(ENTRY)),
        Some(BUILT_IN_TEMPLATE) => Ok(None),
        Some(name) => project
            .templates()
            .get(name)
            .map(|path| Some(path.as_str()))
            .ok_or_else(|| Error::Template(format!("unknown template {name:?}"))),
    }
}

fn fail(error: impl std::fmt::Display) -> Error {
    Error::Template(error.to_string())
}

fn load_legacy(path: &Path) -> project::Result<Template> {
    if path.is_file() {
        let bytes = project::read_file(path, project::MAX_BYTES)?;
        let source = String::from_utf8(bytes).map_err(|_| project::Error::Path(path.display().to_string()))?;
        return Ok(Template::from_source(source));
    }
    let folder = project::scan(path)?;
    if let Some(skipped) = folder.skipped.first() {
        return Err(project::Error::Path(skipped.clone()));
    }
    if !folder.files.contains_key(ENTRY) {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("{} has no {ENTRY}", path.display())).into());
    }
    Ok(Template { files: folder.files })
}

fn legacy(directory: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut templates = Vec::new();
    if !project::directory(directory).map_err(fail)? {
        return Ok(templates);
    }
    for entry in fs::read_dir(directory).map_err(fail)? {
        let entry = entry.map_err(fail)?;
        let path = entry.path();
        let Ok(leaf) = entry.file_name().into_string() else { continue };
        if leaf.starts_with('.') {
            continue;
        }
        if entry.file_type().map_err(fail)?.is_dir() {
            if project::directory(&path).map_err(fail)? {
                match fs::symlink_metadata(path.join(ENTRY)) {
                    Ok(meta) if !meta.is_dir() => templates.push((leaf, path)),
                    Ok(_) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(fail(error)),
                }
            }
        } else if let Some(name) = leaf.strip_suffix(".typ") {
            templates.push((name.to_owned(), path));
        }
    }
    templates.sort();
    Ok(templates)
}

/// Check the destination paths and combined project budget before writing the first file.
fn install(user: &Path, sizes: &mut BTreeMap<String, usize>, template: &Template, entry: &str) -> project::Result<bool> {
    let prefix = entry.strip_suffix(ENTRY).unwrap_or_default();
    let mut files = BTreeMap::new();
    let mut combined = sizes.clone();
    for (relative, bytes) in &template.files {
        let path = if relative == ENTRY { entry.to_owned() } else { format!("{prefix}{relative}") };
        if !project::allowed(&path) {
            return Err(project::Error::Path(path.clone()));
        }
        combined.entry(path.clone()).or_insert(bytes.len());
        files.insert(path, bytes.as_slice());
    }
    if combined.len() > project::MAX_FILES || combined.values().sum::<usize>() > project::MAX_BYTES {
        return Err(project::Error::Limit);
    }
    if let Some(path) = project::collisions(combined.keys().map(String::as_str)).first() {
        return Err(project::Error::Path(path.clone()));
    }
    let mut copied = false;
    for name in files.keys().map(String::as_str).filter(|name| *name != entry).chain([entry]) {
        // A directory or other obstruction at a valid destination can be moved away.
        let path = project::destination(user, name).map_err(|error| std::io::Error::other(error.to_string()))?;
        if !path.try_exists()? {
            let bytes = files[name];
            project::atomic(&path, bytes)?;
            sizes.insert(name.to_owned(), bytes.len());
            copied = true;
        }
    }
    Ok(copied)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_templates_use_the_graph_first_in_either_form() {
        let tmp = tempfile::tempdir().unwrap();
        let user = tmp.path().join("user");
        let graph = tmp.path().join("graph");
        for (root, paths) in [
            (&user, &["Letter.typ", "Plain/template.typ", "Book.typ", "Default.typ"][..]),
            (&graph, &["Letter/template.typ", "Plain.typ", "Book.typ", "Other/module.typ", "built-in.typ"][..]),
        ] {
            for path in paths {
                let path = root.join("templates").join(path);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, root.file_name().unwrap().to_str().unwrap()).unwrap();
            }
        }
        fs::write(graph.join(ENTRY), "root").unwrap();
        let project = Project::load(&user, &graph).unwrap();
        assert_eq!(names(&project), ["Book", "Default", "Letter", "Plain"]);
        assert_eq!(resolve(&project, None).unwrap(), Some(ENTRY));
        assert_eq!(resolve(&project, Some(BUILT_IN_TEMPLATE)).unwrap(), None);
        assert_eq!(resolve(&project, Some("Letter")).unwrap(), Some("templates/Letter/template.typ"));
        assert_eq!(resolve(&project, Some("Plain")).unwrap(), Some("templates/Plain.typ"));
        assert_eq!(project.files()["templates/Book.typ"], b"graph");
        assert!(resolve(&project, Some("Other/module")).is_err());
        assert_eq!(resolve(&Project::default(), None).unwrap(), None);
    }

    #[test]
    fn migration_resumes_without_replacing_edits() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("templates");
        let user = tmp.path().join("typst");
        fs::create_dir_all(old.join("Letter/assets")).unwrap();
        fs::write(old.join("Plain.typ"), "plain").unwrap();
        fs::write(old.join("Letter/template.typ"), "letter").unwrap();
        fs::write(old.join("Letter/assets/logo.svg"), "image").unwrap();
        fs::write(old.join("Letter/lib.typ"), "old").unwrap();
        project::scaffold(&user).unwrap();
        let named = user.join("templates/Letter");
        fs::create_dir_all(&named).unwrap();
        fs::write(named.join("lib.typ"), "edited").unwrap();
        let report = migrate(&old, Some("Letter"), &user).unwrap();
        assert_eq!(report.copied, ["Letter", "Plain"]);
        assert!(report.default_copied && report.skipped.is_empty());
        assert_eq!(fs::read(user.join("assets/logo.svg")).unwrap(), b"image");
        assert_eq!(fs::read(user.join(ENTRY)).unwrap(), b"letter");
        assert_eq!(fs::read(named.join(ENTRY)).unwrap(), b"letter");
        assert_eq!(fs::read(named.join("lib.typ")).unwrap(), b"edited");
        assert_ne!(fs::read(user.join("lib.typ")).unwrap(), b"old");
        fs::write(user.join(ENTRY), "edited").unwrap();
        fs::remove_file(named.join("assets/logo.svg")).unwrap();
        assert_eq!(migrate(&old, Some("Letter"), &user).unwrap().copied, ["Letter"]);
        assert_eq!(fs::read(named.join("assets/logo.svg")).unwrap(), b"image");
        assert_eq!(fs::read(user.join(ENTRY)).unwrap(), b"edited");
        assert_eq!(fs::read(old.join("Letter/template.typ")).unwrap(), b"letter");
        assert_eq!(fs::read(old.join("Letter/lib.typ")).unwrap(), b"old");
        assert_eq!(migrate(&old, Some("Letter"), &user).unwrap(), Migration::default());
    }

    #[test]
    fn migration_reports_refused_templates_and_keeps_going() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("templates");
        let user = tmp.path().join("typst");
        assert_eq!(migrate(&old, None, &user).unwrap(), Migration::default());
        assert!(!user.exists());
        fs::create_dir_all(old.join("Bad")).unwrap();
        fs::write(old.join("Bad/template.typ"), "bad").unwrap();
        fs::write(old.join("Bad/script.exe"), "bad").unwrap();
        fs::write(old.join("Good.typ"), "good").unwrap();
        let report = migrate(&old, None, &user).unwrap();
        assert_eq!(report.skipped, ["Bad"]);
        assert_eq!(report.copied, ["Good"]);
        assert!(!user.join(ENTRY).exists());
        assert!(!user.join("templates/Bad").exists());
        assert_eq!(fs::read(user.join("templates/Good.typ")).unwrap(), b"good");
        assert!(migrate(&old, Some("Good"), &user).unwrap().default_copied);
        assert_eq!(fs::read(user.join(ENTRY)).unwrap(), b"good");
        assert_eq!(fs::read(old.join("Good.typ")).unwrap(), b"good");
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

    #[test]
    fn surrounding_spaces_do_not_create_selectable_names() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("graph");
        fs::create_dir_all(root.join("templates/ Letter")).unwrap();
        for path in ["Brief.typ", "Brief .typ", " Letter/template.typ"] {
            fs::write(root.join("templates").join(path), "body").unwrap();
        }
        let project = Project::load(&tmp.path().join("user"), &root).unwrap();
        assert_eq!(names(&project), ["Brief"]);
        assert!(resolve(&project, Some("Brief ")).is_err());
    }

    #[test]
    fn migration_distinguishes_absence_refusal_and_retry() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("old");
        let user = tmp.path().join("user");
        fs::create_dir_all(old.join("Bad")).unwrap();
        fs::write(old.join("Bad/template.typ"), "bad").unwrap();
        fs::write(old.join("Bad/script.exe"), "bad").unwrap();
        fs::write(old.join("Retry.typ"), "retry").unwrap();
        fs::write(old.join("Good.typ"), "good").unwrap();
        fs::create_dir_all(user.join("templates/Retry.typ")).unwrap();
        let report = migrate(&old, Some("Missing"), &user).unwrap();
        assert_eq!(report.missing_selected.as_deref(), Some("Missing"));
        assert_eq!(report.skipped, ["Bad"]);
        assert!(report.failed.contains_key("Retry"));
        assert_eq!(report.copied, ["Good"]);
        fs::remove_dir(user.join("templates/Retry.typ")).unwrap();
        fs::write(old.join("Missing.typ"), "here").unwrap();
        let report = migrate(&old, Some("Missing"), &user).unwrap();
        assert!(report.failed.is_empty() && report.missing_selected.is_none() && report.default_copied);
    }
}
