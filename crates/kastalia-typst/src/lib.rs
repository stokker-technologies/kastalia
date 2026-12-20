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

mod editor;
mod watch;

/* === Re-Exports === */

pub use editor::{Editor, open};
pub use watch::{Watch, watch};

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

// Third Party Imports
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/* === Constants === */

pub const MAX_FILES: usize = 256;
pub const MAX_BYTES: usize = 64 * 1024 * 1024;
pub const USER_LIB: &str = ".kastalia-user-lib.typ";
pub const LIB: &str = "lib.typ";
pub const TEMPLATE: &str = "template.typ";
pub const BIBLIOGRAPHY: &str = "bibliography.yml";
pub const ANKI: &str = "anki.typ";

/// Reserved at the virtual root in every worker, including requests without a project.
pub const HELPERS_PATH: &str = "kastalia.typ";
pub const HELPERS: &str = include_str!("kastalia.typ");

const MAX_PATH_BYTES: usize = 4096;
const MANIFEST: &str = "[package]\nname = \"kastalia\"\nversion = \"0.1.0\"\nentrypoint = \"lib.typ\"\n";
const START: &str = "// Definitions here are available in blocks and PDF exports.\n// #let accent(body) = text(fill: blue, body)\n";

/* === Type Aliases === */

pub type Result<T> = std::result::Result<T, Error>;
pub type Files = BTreeMap<String, Vec<u8>>;

/* === Structs === */

/// A bounded snapshot. Workers receive bytes only, never the host directory.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Project {
    files: Files,
    fingerprint: [u8; 32],
    #[serde(skip)]
    pub skipped: Vec<String>,
}

/// One side of the overlay. A missing directory differs from an empty directory.
#[derive(Default)]
pub struct Folder {
    pub exists: bool,
    pub files: Files,
    pub skipped: Vec<String>,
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
        let Folder { mut files, mut skipped, .. } = scan(user)?;
        let local = scan(graph)?;
        skipped.extend(local.skipped);
        if local.files.contains_key(LIB)
            && let Some(user) = files.remove(LIB)
        {
            files.insert(USER_LIB.into(), user);
        }
        files.extend(local.files);
        for name in collisions(files.keys().map(String::as_str)) {
            files.remove(&name);
            skipped.push(name);
        }
        if files.len() > MAX_FILES || files.values().map(Vec::len).sum::<usize>() > MAX_BYTES {
            return Err(Error::Limit);
        }
        let mut hash = Sha256::new();
        for (name, bytes) in &files {
            for part in [name.as_bytes(), bytes] {
                hash.update((part.len() as u64).to_le_bytes());
                hash.update(part);
            }
        }
        Ok(Self {
            files,
            fingerprint: hash.finalize().into(),
            skipped,
        })
    }

    pub fn files(&self) -> &Files {
        &self.files
    }

    pub fn fingerprint(&self) -> [u8; 32] {
        self.fingerprint
    }

    pub fn imports(&self) -> String {
        imports(&self.files)
    }
}

/* === Public Functions === */

/// The project next to the database. This does not create it.
pub fn folder_for(database: &Path) -> PathBuf {
    if database.file_name().is_some_and(|name| name == "graph.db") {
        database.with_file_name("typst")
    } else {
        database.with_extension("typst")
    }
}

/// The per-user overlay next to settings.toml.
pub fn user_folder(settings: &Path) -> PathBuf {
    settings.with_file_name("typst")
}

/// Private reconciliation state, outside both overlays.
pub fn state_for(database: &Path) -> PathBuf {
    database.with_extension("typst-state")
}

/// Imports are fixed strings. No host filename is interpolated into code.
pub fn imports(files: &Files) -> String {
    [USER_LIB, LIB].into_iter().filter(|name| files.contains_key(*name)).map(|name| format!("#import \"/{name}\": *\n")).collect()
}

/// Creates only missing starter files. In particular, a graph never gets a shadow template.
pub fn scaffold(root: &Path) -> Result<()> {
    for (name, text) in [("typst.toml", MANIFEST), (LIB, START)] {
        let path = destination(root, name)?;
        if !path.try_exists()? {
            atomic(&path, text.as_bytes(), false)?;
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
    fs::File::open(path)?.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(Error::Limit);
    }
    Ok(bytes)
}

/// Reads regular files without traversing links or Windows reparse points.
pub fn scan(root: &Path) -> Result<Folder> {
    let mut out = Folder::default();
    if !directory(root)? {
        return Ok(out);
    }
    out.exists = true;
    let mut remaining = MAX_BYTES;
    let mut pending = vec![String::new()];
    while let Some(prefix) = pending.pop() {
        for entry in fs::read_dir(root.join(&prefix))? {
            let entry = entry?;
            let raw = entry.file_name();
            let name = format!("{prefix}{}", raw.to_string_lossy());
            if name.len() > MAX_PATH_BYTES || !raw.to_str().is_some_and(component) {
                out.skipped.push(name);
                continue;
            }
            let meta = fs::symlink_metadata(entry.path())?;
            if linked(&meta) {
                out.skipped.push(name);
            } else if meta.is_dir() {
                pending.push(format!("{name}/"));
            } else if meta.is_file() && allowed(&name) {
                if out.files.len() >= MAX_FILES {
                    return Err(Error::Limit);
                }
                let bytes = read_file(&entry.path(), remaining)?;
                remaining -= bytes.len();
                out.files.insert(name, bytes);
            } else {
                out.skipped.push(name);
            }
        }
    }
    for name in collisions(out.files.keys().map(String::as_str)) {
        out.files.remove(&name);
        out.skipped.push(name);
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

/// Replaces a file by rename on the same volume, or installs a new file exclusively.
pub fn atomic(path: &Path, bytes: &[u8], replace: bool) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().ok_or_else(|| Error::Path(path.display().to_string()))?)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    if replace { temp.persist(path) } else { temp.persist_noclobber(path) }.map_err(|error| error.error)?;
    Ok(())
}

/* === Private Functions === */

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

fn directory(path: &Path) -> Result<bool> {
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
        let loaded = Project::load(&user, &graph).unwrap();
        assert_eq!(loaded.files()[LIB], b"#let graph = 2");
        assert_eq!(loaded.files()["same.txt"], b"graph");
        assert_eq!(loaded.files()[TEMPLATE], b"user");
        assert!(loaded.files().contains_key(USER_LIB));
        fs::write(user.join("same.txt"), "shadowed").unwrap();
        assert_eq!(loaded.fingerprint(), Project::load(&user, &graph).unwrap().fingerprint());
        fs::write(user.join(LIB), "changed").unwrap();
        assert_ne!(loaded.fingerprint(), Project::load(&user, &graph).unwrap().fingerprint());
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
        assert!(scan(&root).unwrap().files.is_empty());
        assert!(destination(&root, "link/private.txt").is_err());
    }
}
