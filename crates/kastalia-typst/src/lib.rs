/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Files shared by a graph's Typst snippets and PDF exports.

/* === Modules === */

mod cards;
mod editor;
mod snippets;
mod watch;

/* === Re-Exports === */

pub use cards::{StartAnki, start_anki};
pub use editor::{Editor, open};
pub use snippets::{Expansion, SNIPPETS, SNIPPETS_START, Snippet, Snippets, expand};
pub use watch::{Watch, watch};

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

// Third Party Imports
use kastalia_bibliography::{Bibliography, Citation, DEFAULT_STYLE, Form, Problem, Run};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/* === Constants === */

pub const MAX_FILES: usize = 256;
pub const MAX_BYTES: usize = 64 * 1024 * 1024;
pub const USER_LIB: &str = ".kastalia-user-lib.typ";
/// Local proof of ownership. Never a project file.
pub const OWNER: &str = ".kastalia-owner";
pub const LIB: &str = "lib.typ";
pub const TEMPLATE: &str = "template.typ";
pub const BIBLIOGRAPHY: &str = "bibliography.yml";
pub const ANKI: &str = "anki.typ";
/// Optional starting point for the graph's note kinds. Scaffolding leaves it alone.
pub const ANKI_STARTER: &str = include_str!("anki-starter.typ");

/// Reserved at the virtual root in every worker, including requests without a project.
pub const HELPERS_PATH: &str = "kastalia.typ";
pub const HELPERS: &str = include_str!("kastalia.typ");

const MAX_PATH_BYTES: usize = 4096;
const MANIFEST: &str = "[package]\nname = \"kastalia\"\nversion = \"0.1.0\"\nentrypoint = \"lib.typ\"\n";
const START: &str = "\
// Definitions here are available in blocks and PDF exports.
// #let accent(body) = text(fill: blue, body)
// To show cards after creating anki.typ, uncomment the next line.
// #import \"anki.typ\": *
";

/* === Type Aliases === */

pub type Result<T> = std::result::Result<T, Error>;
pub type Files = BTreeMap<String, Vec<u8>>;
type Citations = HashMap<([u8; 32], String, Option<String>), Arc<[Run]>>;

/* === Structs === */

/// A bounded snapshot. Workers receive bytes only, never the host directory.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Project {
    files: Files,
    templates: BTreeMap<String, String>,
    fingerprint: [u8; 32],
    snippet_fingerprint: [u8; 32],
    without_anki: [u8; 32],
    #[serde(skip)]
    personal_sources: bool,
    #[serde(skip)]
    bibliography: Arc<OnceLock<Bibliography>>,
    #[serde(skip)]
    citations: Arc<Mutex<Citations>>,
    #[serde(skip)]
    pub skipped: Vec<String>,

    /// The slash snippets of both `snippets.json` files, which typesetting never reads.
    #[serde(skip)]
    snippets: Arc<Snippets>,

    #[serde(skip)]
    cards: Arc<Snippets>,
}

/// One side of the overlay. A missing directory differs from an empty directory.
#[derive(Default)]
pub struct Folder {
    /// Present on disk but outside this pass's read budget. Never interpret as deletions.
    pub limited: Vec<String>,
    pub stamp: Stamp,
    pub exists: bool,
    pub files: Files,
    pub skipped: Vec<String>,
}

/// Metadata captured before each read. Validate without reopening file contents.
#[derive(Default)]
pub struct Stamp(Vec<(PathBuf, Option<fs::Metadata>)>);

impl Stamp {
    pub fn record(&mut self, path: &Path) -> Result<()> {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => Some(meta),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        self.0.push((path.into(), meta));
        Ok(())
    }

    pub fn current(&self) -> bool {
        self.0.iter().all(|(path, old)| match (old, fs::symlink_metadata(path)) {
            (Some(a), Ok(b)) => {
                a.file_type() == b.file_type()
                    && a.len() == b.len()
                    && a.modified().ok() == b.modified().ok()
                    && a.created().ok() == b.created().ok()
                    && !linked(&b)
            }
            (None, Err(e)) => e.kind() == io::ErrorKind::NotFound,
            _ => false,
        })
    }
}

/* === Enums === */

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] io::Error),

    #[error("unsafe project path: {0}")]
    Path(String),

    #[error("project exceeds 256 files or 64 MiB")]
    Limit,

    #[error("project watcher: {0}")]
    Watch(#[from] notify::Error),

    #[error("{0:?} is not installed")]
    NotInstalled(Editor),
}

/* === Implementations === */

impl Project {
    /// Loads the user's files first. A second library shares the same virtual root.
    pub fn load(user: &Path, graph: &Path) -> Result<Self> {
        Self::overlay(scan(user)?, scan(graph)?)
    }

    /// Combine two already scanned trees without reading the project again.
    pub fn overlay(user: Folder, local: Folder) -> Result<Self> {
        let Folder { mut files, mut skipped, .. } = user;
        skipped.extend(local.skipped);
        if local.files.contains_key(LIB)
            && let Some(user) = files.remove(LIB)
        {
            files.insert(USER_LIB.into(), user);
        }
        // In Each Layer the Folder Entry Sorts After the Single File.
        let candidates: Vec<_> = files
            .keys()
            .chain(local.files.keys())
            .filter_map(|path| template_name(path).map(|name| (name.to_owned(), path.clone())))
            .collect();
        let personal_sources = !local.files.contains_key(BIBLIOGRAPHY) && files.contains_key(BIBLIOGRAPHY);
        let snippets = Arc::new(Snippets::read(files.get(SNIPPETS).map(Vec::as_slice), local.files.get(SNIPPETS).map(Vec::as_slice)));
        files.extend(local.files);
        for name in collisions(files.keys().map(String::as_str)) {
            files.remove(&name);
            skipped.push(name);
        }
        if files.len() > MAX_FILES || files.values().map(Vec::len).sum::<usize>() > MAX_BYTES {
            return Err(Error::Limit);
        }
        let templates: BTreeMap<_, _> = candidates.into_iter().filter(|(_, path)| files.contains_key(path)).collect();
        let mut hash = Sha256::new();
        for (name, bytes) in &files {
            // Snippets Only Feed the Slash Menu, So Editing Them Typesets Nothing Again.
            if name == BIBLIOGRAPHY || name == ANKI || name == SNIPPETS {
                continue;
            }
            for part in [name.as_bytes(), bytes] {
                hash.update((part.len() as u64).to_le_bytes());
                hash.update(part);
            }
        }
        // The Winning Form Can Change While All Virtual File Bytes Stay the Same.
        for path in templates.values() {
            hash.update((path.len() as u64).to_le_bytes());
            hash.update(path.as_bytes());
        }
        let without_anki = hash.clone().finalize().into();
        if let Some(bytes) = files.get(ANKI) {
            hash.update(ANKI);
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        }
        let snippet_fingerprint = hash.clone().finalize().into();
        if let Some(bytes) = files.get(BIBLIOGRAPHY) {
            hash.update(BIBLIOGRAPHY);
            hash.update([u8::from(personal_sources)]);
            hash.update(bytes);
        }
        let project = Self {
            cards: Arc::new(files.get(ANKI).map_or_else(Snippets::default, |bytes| cards::read(bytes))),
            files,
            templates,
            snippet_fingerprint,
            without_anki,
            personal_sources,
            bibliography: Arc::default(),
            citations: Arc::default(),
            fingerprint: hash.finalize().into(),
            skipped,
            snippets,
        };
        // The project pass runs off the UI thread. Format each key independently
        // so an unrelated work never changes the citation's disambiguation.
        for key in project.bibliography().keys() {
            project.citation(key, None);
        }
        Ok(project)
    }

    pub fn files(&self) -> &Files {
        &self.files
    }

    /// The slash snippets of the person's and the graph's `snippets.json`, the graph's winning by name.
    pub fn snippets(&self) -> &Snippets {
        &self.snippets
    }

    /// Slash commands for note kinds in the effective `anki.typ`, in declaration order.
    pub fn cards(&self) -> &Snippets {
        &self.cards
    }

    /// Named PDF templates and the winning entry path for each name.
    pub fn templates(&self) -> &BTreeMap<String, String> {
        &self.templates
    }

    pub fn fingerprint(&self) -> [u8; 32] {
        self.fingerprint
    }

    /// The effective sources, parsed once per overlay.
    pub fn bibliography(&self) -> &Bibliography {
        // A selected worker snapshot normally goes straight to Typst. Only parse
        // its subset if the caller uses that snapshot for a further selection.
        self.bibliography.get_or_init(|| {
            let Some(bytes) = self.files.get(BIBLIOGRAPHY) else { return Bibliography::default() };
            match std::str::from_utf8(bytes) {
                Ok(text) => Bibliography::read(text),
                Err(e) => {
                    let mut result = Bibliography::default();
                    result.problems.push(Problem {
                        key: None,
                        line: None,
                        message: e.to_string(),
                    });
                    result
                }
            }
        })
    }

    /// Chicago author-date runs for an outline reference. The cache belongs to this
    /// immutable project snapshot and is shared by its clones.
    pub fn citation(&self, key: &str, supplement: Option<&str>) -> Option<Arc<[Run]>> {
        let bibliography = self.bibliography();
        bibliography.get(key)?;
        let id = (self.fingerprint(), key.to_owned(), supplement.map(str::to_owned));
        let cache = || self.citations.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(runs) = cache().get(&id) {
            return Some(runs.clone());
        }
        let runs: Arc<[Run]> = bibliography.cite(Citation { key, supplement, form: Form::Normal }, DEFAULT_STYLE)?.into();
        let mut entries = cache();
        // Only supplements can grow without bound. Keep all warmed entries.
        if entries.len() >= bibliography.entries().count() + 2048 {
            entries.retain(|(_, _, supplement), _| supplement.is_none());
        }
        entries.insert(id, runs.clone());
        Some(runs)
    }

    /// Whether adding a graph bibliography would shadow the user's file.
    pub fn personal_sources(&self) -> bool {
        self.personal_sources
    }

    /// Snippets key the selected citations separately.
    pub fn snippet_fingerprint(&self) -> [u8; 32] {
        self.snippet_fingerprint
    }

    /// Cache identity for snippets that did not access the optional card module.
    pub fn without_anki(&self) -> [u8; 32] {
        self.without_anki
    }

    /// Worker snapshot containing only the selected entries of the bibliography.
    pub fn for_snippet(&self, yaml: Option<&str>) -> Self {
        let mut files: Files =
            self.files.iter().filter(|(path, _)| path.as_str() != BIBLIOGRAPHY).map(|(path, data)| (path.clone(), data.clone())).collect();
        // Reuse the digest of all non-bibliography files, even for nested selections.
        let mut hash = Sha256::new();
        hash.update(self.snippet_fingerprint);
        if let Some(yaml) = yaml {
            files.insert(BIBLIOGRAPHY.into(), yaml.as_bytes().to_vec());
            hash.update(BIBLIOGRAPHY);
            hash.update(yaml);
        }
        Self {
            files,
            fingerprint: hash.finalize().into(),
            snippet_fingerprint: self.snippet_fingerprint,
            without_anki: self.without_anki,
            ..Self::default()
        }
    }

    pub fn imports(&self) -> String {
        imports(&self.files)
    }
}

/* === Public Functions === */

/// The project next to the database. This does not create it.
pub fn folder_for(database: &Path) -> PathBuf {
    if database.file_name().is_some_and(|name| name == "graph.db") { database.with_file_name("typst") } else { companion(database, false) }
}

/// The per-user overlay next to settings.toml.
pub fn user_folder(settings: &Path) -> PathBuf {
    settings.with_file_name("typst")
}

/// Private reconciliation state, outside both overlays.
pub fn state_for(database: &Path) -> PathBuf {
    companion(database, true)
}

fn companion(database: &Path, state: bool) -> PathBuf {
    if database.extension().is_some_and(|ext| ext == "db") {
        database.with_extension(if state { "typst-state" } else { "typst" })
    } else {
        database.with_added_extension(if state { "typst-project-state" } else { "typst-project" })
    }
}

/// Reject overlap even before either directory has been created.
pub fn check_roots(user: &Path, graph: &Path) -> Result<()> {
    fn resolve(path: &Path) -> Result<PathBuf> {
        let path = std::path::absolute(path)?;
        let mut existing = path.as_path();
        while let Err(error) = fs::symlink_metadata(existing) {
            if error.kind() != io::ErrorKind::NotFound {
                return Err(error.into());
            }
            existing = existing.parent().ok_or(error)?;
        }
        let mut resolved = existing.canonicalize()?;
        for part in path.strip_prefix(existing).expect("ancestor").components() {
            if !matches!(part, std::path::Component::Normal(_)) {
                return Err(Error::Path(path.display().to_string()));
            }
            resolved.push(part);
        }
        #[cfg(any(windows, target_os = "macos"))]
        let resolved = PathBuf::from(resolved.to_string_lossy().to_lowercase());
        Ok(resolved)
    }
    let (user, graph) = (resolve(user)?, resolve(graph)?);
    if user.starts_with(&graph) || graph.starts_with(&user) {
        return Err(Error::Path("user and graph Typst folders overlap".into()));
    }
    Ok(())
}

/// Imports are fixed strings. No host filename is interpolated into code.
pub fn imports(files: &Files) -> String {
    [USER_LIB, LIB].into_iter().filter(|name| files.contains_key(*name)).map(|name| format!("#import \"/{name}\": *\n")).collect()
}

/// Writes the starter snippets file into `root` unless it has one; true when it wrote it.
pub fn start_snippets(root: &Path) -> Result<bool> {
    let path = destination(root, SNIPPETS)?;
    if path.try_exists()? {
        return Ok(false);
    }
    atomic(&path, SNIPPETS_START.as_bytes())?;
    Ok(true)
}

/// Creates only missing starter files. In particular, a graph never gets a shadow template.
pub fn scaffold(root: &Path) -> Result<()> {
    scaffold_except(root, |_| false)
}

/// Leave paths with an incoming graph version alone, including outstanding downloads.
pub fn scaffold_except(root: &Path, reserved: impl Fn(&str) -> bool) -> Result<()> {
    for (name, text) in [("typst.toml", MANIFEST), (LIB, START)] {
        if reserved(name) {
            continue;
        }
        let path = destination(root, name)?;
        if !path.try_exists()? {
            atomic(&path, text.as_bytes())?;
        }
    }
    Ok(())
}

/// Reject aliases as well as traversal. Apply the same policy on every host.
pub fn allowed(name: &str) -> bool {
    name.len() <= MAX_PATH_BYTES
        && name.split('/').all(component)
        && !name.eq_ignore_ascii_case(HELPERS_PATH)
        && name.rsplit('/').next().and_then(|part| part.rsplit_once('.')).is_some_and(|(_, ext)| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "typ"
                    | "toml"
                    | "yml"
                    | "yaml"
                    | "bib"
                    | "csl"
                    | "json"
                    | "csv"
                    | "txt"
                    | "md"
                    | "markdown"
                    | "png"
                    | "jpg"
                    | "jpeg"
                    | "gif"
                    | "webp"
                    | "svg"
                    | "bmp"
                    | "tif"
                    | "tiff"
                    | "ttf"
                    | "otf"
                    | "ttc"
            )
        })
}

/// All names that disagree in case, including the names of intervening directories.
pub fn collisions<'a>(names: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    let mut seen = BTreeMap::new();
    let mut bad = BTreeSet::new();
    let names: Vec<_> = names.into_iter().collect();
    for &name in &names {
        for (end, _) in name.match_indices('/').chain(std::iter::once((name.len(), ""))) {
            let prefix = &name[..end];
            let key = prefix.to_uppercase().to_lowercase();
            if seen.insert(key.clone(), (prefix, end == name.len())).is_some_and(|old| old != (prefix, end == name.len())) {
                bad.insert(key);
            }
        }
    }
    names
        .into_iter()
        .filter(|name| {
            let name = name.to_uppercase().to_lowercase();
            bad.iter().any(|key| name == *key || name.strip_prefix(key).is_some_and(|tail| tail.starts_with('/')))
        })
        .map(str::to_owned)
        .collect()
}

/// Reads a single regular file within the remaining byte budget, including legacy templates.
pub fn read_file(path: &Path, budget: usize) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    if linked(&meta) || !meta.is_file() {
        return Err(Error::Path(path.display().to_string()));
    }
    let mut bytes = Vec::new();
    let limit = budget.min(MAX_BYTES);
    if meta.len() > limit as u64 {
        return Err(Error::Limit);
    }
    fs::File::open(path)?.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(Error::Limit);
    }
    Ok(bytes)
}

/// Reads regular files without traversing links or Windows reparse points.
pub fn scan(root: &Path) -> Result<Folder> {
    scan_tree(root, None)
}

/// Read shrinking edits before unchanged files and additions. Leave overflow on disk.
pub fn scan_for_sync(root: &Path, sizes: &BTreeMap<String, u64>) -> Result<Folder> {
    scan_tree(root, Some(sizes))
}

fn scan_tree(root: &Path, sizes: Option<&BTreeMap<String, u64>>) -> Result<Folder> {
    let mut out = Folder::default();
    out.stamp.record(root)?;
    if !directory(root)? {
        return Ok(out);
    }
    out.exists = true;
    let mut candidates = Vec::new();
    let mut remaining = MAX_BYTES;
    let mut pending = vec![String::new()];
    while let Some(prefix) = pending.pop() {
        for entry in fs::read_dir(root.join(&prefix))? {
            let entry = entry?;
            let raw = entry.file_name();
            let name = format!("{prefix}{}", raw.to_string_lossy());
            if name == OWNER || name.starts_with(".kastalia-displaced-") {
                continue;
            }
            if name.len() > MAX_PATH_BYTES || !raw.to_str().is_some_and(component) {
                out.skipped.push(name);
                continue;
            }
            let meta = fs::symlink_metadata(entry.path())?;
            if linked(&meta) {
                out.skipped.push(name);
            } else if meta.is_dir() {
                out.stamp.0.push((entry.path(), Some(meta)));
                pending.push(format!("{name}/"));
            } else if meta.is_file() && allowed(&name) {
                if sizes.is_none() && candidates.len() >= MAX_FILES {
                    return Err(Error::Limit);
                }
                let priority = match sizes.and_then(|sizes| sizes.get(&name)) {
                    Some(&size) if meta.len() < size => 0,
                    Some(_) => 1,
                    None => 2,
                };
                candidates.push((priority, name, meta.len()));
                out.stamp.0.push((entry.path(), Some(meta)));
            } else {
                out.skipped.push(name);
            }
        }
    }
    let bad = collisions(candidates.iter().map(|(_, name, _)| name.as_str()));
    candidates.sort();
    for (_, name, len) in candidates {
        if bad.contains(&name) {
            out.skipped.push(name);
            continue;
        }
        if out.files.len() >= MAX_FILES || len > remaining as u64 {
            if sizes.is_none() {
                return Err(Error::Limit);
            }
            out.limited.push(name);
            continue;
        }
        let bytes = read_file(&root.join(&name), remaining)?;
        remaining -= bytes.len();
        out.files.insert(name, bytes);
    }
    Ok(out)
}

/// Validates every existing component before creating missing directories.
pub fn destination(root: &Path, name: &str) -> Result<PathBuf> {
    if !allowed(name) {
        return Err(Error::Path(name.into()));
    }
    if !directory(root)? {
        fs::create_dir_all(root)?;
    }
    let path = root.join(name);
    let mut dir = root.to_path_buf();
    for part in name.split('/').take(name.matches('/').count()) {
        dir.push(part);
        if !directory(&dir)? {
            fs::create_dir(&dir)?;
        }
    }
    match fs::symlink_metadata(&path) {
        Ok(meta) if linked(&meta) || !meta.is_file() => return Err(Error::Path(name.into())),
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    Ok(path)
}

/// Install a new file exclusively. Never overwrite an intervening save.
pub fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    stage(path, bytes)?.persist_noclobber(path).map_err(|error| error.error)?;
    Ok(())
}

/// Flush on the worker thread. The final install only needs a rename.
pub fn stage(path: &Path, bytes: &[u8]) -> Result<tempfile::NamedTempFile> {
    let mut temp =
        tempfile::Builder::new().prefix(".kastalia-").tempfile_in(path.parent().ok_or_else(|| Error::Path(path.display().to_string()))?)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    Ok(temp)
}

/* === Private Functions === */

fn template_name(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("templates/")?;
    match rest.split_once('/') {
        Some((name, TEMPLATE)) => Some(name),
        Some(_) => None,
        None => rest.strip_suffix(".typ"),
    }
    .filter(|name| !name.is_empty() && name.trim() == *name)
}

fn component(part: &str) -> bool {
    if part.is_empty()
        || part.len() > 255
        || part.starts_with('.')
        || part.ends_with(['.', ' '])
        || part.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
        || part.contains(char::is_control)
    {
        return false;
    }
    let stem = part.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$")
        && !["LPT", "COM"].iter().any(|prefix| {
            stem.strip_prefix(prefix)
                .is_some_and(|digit| matches!(digit, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
        })
}

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.is_symlink()
}

/// Check a project or migration root without following links or reparse points.
pub fn directory(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if !linked(&meta) && meta.is_dir() => Ok(true),
        Ok(_) => Err(Error::Path(path.display().to_string())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roots_are_disjoint_and_database_specific() {
        let temp = tempfile::tempdir().unwrap();
        let user = temp.path().join("typst");
        assert!(check_roots(&user, &user).is_err());
        assert!(check_roots(&user, &user.join("sub")).is_err());
        assert!(check_roots(&user.join("sub"), &user).is_err());
        fs::create_dir(&user).unwrap();
        assert!(check_roots(&user, &user.join("../typst")).is_err());
        assert!(check_roots(&user, &temp.path().join("typst2")).is_ok());
        for other in ["notes.db", "notes.sqlite.db"] {
            assert_ne!(folder_for(Path::new(other)), folder_for(Path::new("notes.sqlite")));
            assert_ne!(state_for(Path::new(other)), state_for(Path::new("notes.sqlite")));
        }
    }

    #[test]
    fn overlay_has_parsed_the_sources_before_the_first_lookup() {
        let graph = Folder {
            files: Files::from([(BIBLIOGRAPHY.into(), b"book: {type: Book}".to_vec())]),
            ..Folder::default()
        };
        let mut snapshot = Project::overlay(Folder::default(), graph).unwrap();
        snapshot.files.clear();
        assert!(snapshot.bibliography().get("book").is_some());
    }

    #[test]
    fn snippet_fingerprints() {
        let project = |value| {
            let graph = Folder {
                files: Files::from([(LIB.into(), vec![value])]),
                ..Folder::default()
            };
            Project::overlay(Folder::default(), graph).unwrap()
        };
        let a = project(b'a');
        let first = a.for_snippet(Some("a: {type: Book}"));
        let second = a.for_snippet(Some("b: {type: Book}"));
        assert_ne!(first.fingerprint(), second.fingerprint());
        assert_ne!(first.fingerprint(), a.for_snippet(None).fingerprint());
        assert_ne!(a.for_snippet(None).fingerprint(), project(b'b').for_snippet(None).fingerprint());
        assert_eq!(first.for_snippet(None).fingerprint(), a.for_snippet(None).fingerprint());
    }

    #[test]
    fn overlay_warms_every_unsupplemented_citation() {
        let files = Files::from([(BIBLIOGRAPHY.into(), b"a: {type: Book, author: Adams}\nb: {type: Book, author: Bell}".to_vec())]);
        let project = Project::overlay(Folder::default(), Folder { files, ..Folder::default() }).unwrap();
        let cached = project.citations.lock().unwrap().clone();
        for key in ["a", "b"] {
            let runs = &cached[&(project.fingerprint(), key.to_owned(), None)];
            assert!(Arc::ptr_eq(runs, &project.citation(key, None).unwrap()));
        }
    }

    #[test]
    fn citation_runs_are_cached_per_snapshot_and_supplement() {
        let load = |year| {
            Project::overlay(
                Folder::default(),
                Folder {
                    files: Files::from([(BIBLIOGRAPHY.into(), format!("k: {{type: Book, author: Adams, date: {year}}}").into_bytes())]),
                    ..Folder::default()
                },
            )
            .unwrap()
        };
        let project = load(2020);
        let runs = project.citation("k", Some("p. 7")).unwrap();
        assert!(Arc::ptr_eq(&runs, &project.clone().citation("k", Some("p. 7")).unwrap()));
        assert_ne!(runs, project.citation("k", None).unwrap());
        assert_ne!(runs, load(2021).citation("k", Some("p. 7")).unwrap());
        assert!(project.citation("unknown", None).is_none());
    }

    #[test]
    fn identical_graph_copy_changes_the_bibliography_origin() {
        let sources = || Folder {
            files: Files::from([(BIBLIOGRAPHY.into(), b"book: {type: Book}".to_vec())]),
            ..Folder::default()
        };
        let personal = Project::overlay(sources(), Folder::default()).unwrap();
        let shared = Project::overlay(sources(), sources()).unwrap();
        assert_eq!(personal.files(), shared.files());
        assert!(personal.personal_sources() && !shared.personal_sources());
        assert_ne!(personal.fingerprint(), shared.fingerprint());
    }

    #[test]
    fn template_precedence_participates_in_the_fingerprint() {
        let user = || Folder {
            files: Files::from([("templates/Note.typ".into(), vec![]), ("templates/Note/template.typ".into(), vec![])]),
            ..Folder::default()
        };
        let graph = Folder {
            files: Files::from([("templates/Note.typ".into(), vec![])]),
            ..Folder::default()
        };
        let before = Project::overlay(user(), Folder::default()).unwrap();
        let after = Project::overlay(user(), graph).unwrap();
        assert_eq!(before.files(), after.files());
        assert_eq!(before.templates()["Note"], "templates/Note/template.typ");
        assert_eq!(after.templates()["Note"], "templates/Note.typ");
        assert_ne!(before.fingerprint(), after.fingerprint());
    }

    #[test]
    fn portable_names() {
        for name in [
            "",
            "/a.typ",
            "//host/a.typ",
            "a//b.typ",
            "../a.typ",
            "a/../b.typ",
            "C:a.typ",
            "C:/a.typ",
            "\\\\host\\a.typ",
            "x\\a.typ",
            "a\0.typ",
            "a\n.typ",
            "a\u{7f}.typ",
            "aux.txt",
            "NUL.typ",
            "com1.txt",
            "lpt².txt",
            "CON.foo.txt",
            "x./a.typ",
            "x /a.typ",
            "a.typ.",
            "a.typ ",
            ".vscode/tasks.json",
            "kastalia.typ",
            "KASTALIA.TYP",
            "a/.b/x.csv",
            "x.cmd",
            "a.exe",
            "a.txt:run.typ",
        ] {
            assert!(!allowed(name), "{name:?}");
        }
        for name in ["lib.typ", "modules/kastalia.typ", "data/a.YML", "A/Été.ttf", "styles/ieee.csl", "refs.bib", "chart.svg"] {
            assert!(allowed(name), "{name}");
        }
        assert_eq!(collisions(["A/foo.typ", "a/bar.typ", "c.typ", "C.TYP", "c.md"]).len(), 4);
    }

    #[test]
    fn overlay_and_scaffold() {
        let temp = tempfile::tempdir().unwrap();
        let graph = folder_for(&temp.path().join("graph.db"));
        let user = temp.path().join("user");
        assert_eq!(folder_for(&temp.path().join("note.db")), temp.path().join("note.typst"));
        assert!(Project::load(&user, &graph).unwrap().files().is_empty());
        assert!(!graph.exists());
        scaffold(&user).unwrap();
        fs::write(user.join(TEMPLATE), "user").unwrap();
        fs::write(user.join("same.txt"), "user").unwrap();
        scaffold(&graph).unwrap();
        fs::write(graph.join(LIB), "#let graph = 2").unwrap();
        fs::write(graph.join("same.txt"), "graph").unwrap();
        scaffold(&graph).unwrap();
        assert!(!graph.join(TEMPLATE).exists());
        assert!(!graph.join(ANKI).exists());
        let loaded = Project::load(&user, &graph).unwrap();
        assert_eq!(loaded.files()[LIB], b"#let graph = 2");
        assert_eq!(loaded.files()["same.txt"], b"graph");
        assert_eq!(loaded.files()[TEMPLATE], b"user");
        assert!(loaded.files().contains_key(USER_LIB));
        fs::write(user.join("same.txt"), "shadowed").unwrap();
        assert_eq!(loaded.fingerprint(), Project::load(&user, &graph).unwrap().fingerprint());
        fs::write(user.join(LIB), "changed").unwrap();
        assert_ne!(loaded.fingerprint(), Project::load(&user, &graph).unwrap().fingerprint());
        let loaded = Project::load(&user, &graph).unwrap();
        assert!(start_snippets(&graph).unwrap() && !start_snippets(&graph).unwrap());
        fs::write(user.join(SNIPPETS), r#"{"Mine": {"prefix": "mine", "body": "x"}}"#).unwrap();
        let with_snippets = Project::load(&user, &graph).unwrap();
        assert_eq!(with_snippets.snippets().list.len(), 1);
        assert!(with_snippets.snippets().problems.is_empty(), "{:?}", with_snippets.snippets().problems);
        assert_eq!(loaded.fingerprint(), with_snippets.fingerprint(), "snippets typeset nothing");
    }

    #[test]
    fn folder_budgets() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("file.txt");
        fs::write(&path, "abc").unwrap();
        assert!(matches!(read_file(&path, 2), Err(Error::Limit)));
        for index in 0..MAX_FILES {
            fs::write(tmp.path().join(format!("{index}.typ")), "").unwrap();
        }
        assert!(matches!(scan(tmp.path()), Err(Error::Limit)));
        let sizes = BTreeMap::from([("file.txt".into(), 4)]);
        let partial = scan_for_sync(tmp.path(), &sizes).unwrap();
        assert_eq!(partial.files["file.txt"], b"abc");
        assert_eq!(partial.files.len(), MAX_FILES);
        assert_eq!(partial.limited.len(), 1);
        assert!(tmp.path().join(&partial.limited[0]).exists());
    }

    #[test]
    fn skips_links() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("typst");
        fs::create_dir(&root).unwrap();
        let outside = temp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("private.txt"), "private").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        #[cfg(windows)]
        if let Err(e) = std::os::windows::fs::symlink_dir(&outside, root.join("link")) {
            if e.raw_os_error() == Some(1314) {
                return;
            }
            panic!("{e}");
        }
        assert!(check_roots(&outside, &root.join("link")).is_err());
        assert!(check_roots(&outside, &root.join("link/missing")).is_err());
        assert!(scan(&root).unwrap().files.is_empty());
        assert!(destination(&root, "link/private.txt").is_err());
    }
}
