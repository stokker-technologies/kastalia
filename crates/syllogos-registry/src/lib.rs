/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The graphs Syllogos knows: each one's name, the database it lives in, and an optional remote.

/* === Modules === */

pub mod error;
pub mod secrets;

/* === Re-Exports === */

pub use error::{Error, Result};
pub use secrets::{Keychain, Saved, Secrets, Session};

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};

// Third Party Imports
use serde::{Deserialize, Serialize};

// Local Imports

/* === Constants === */

/// The registry's file name in the config directory.
pub const FILE: &str = "graphs.toml";

/// A new graph's database name inside its own folder.
pub const DATABASE: &str = "graph.db";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The registered graphs, in the order they were added.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Registry {
    #[serde(default, rename = "graph")]
    pub graphs: Vec<Graph>,
}

/// One graph: its name, its SQLite database (attached files live in the `.files` folder beside it)
/// and the server it syncs with, if any.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Graph {
    pub name: String,
    pub path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<Remote>,
}

/// A server a graph syncs with. The secret is never stored here, only in the keychain.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Remote {
    pub url: String,
    pub account: String,
    pub auth: Auth,
}

/// What a registry load found.
#[derive(Debug)]
pub struct Loaded {
    pub registry: Registry,
    /// Where an unreadable registry file was moved, so it is kept and not overwritten.
    pub set_aside: Option<PathBuf>,
}

/* === Enums === */

/// How a remote checks who is connecting.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Auth {
    #[default]
    Password,
    Token,
}

/* === Traits === */

/* === Implementations === */

impl Registry {
    /// Reads the registry at `path`. A missing file is an empty registry; an unreadable one is moved
    /// aside, never overwritten, and the registry starts empty.
    pub fn load(path: &Path) -> Result<Loaded> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Loaded {
                    registry: Self::default(),
                    set_aside: None,
                });
            }
            Err(error) => return Err(error.into()),
        };
        match toml::from_str(&text) {
            Ok(registry) => Ok(Loaded { registry, set_aside: None }),
            Err(error) => {
                let stamp = time::OffsetDateTime::now_utc().unix_timestamp();
                let aside = path.with_extension(format!("unreadable-{stamp}.toml"));
                std::fs::rename(path, &aside)?;
                tracing::warn!(%error, aside = %aside.display(), "set aside an unreadable graph list");
                Ok(Loaded {
                    registry: Self::default(),
                    set_aside: Some(aside),
                })
            }
        }
    }

    /// Writes the registry to `path` through a temporary file, so a failed write keeps the old list.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let temporary = path.with_extension("toml.tmp");
        std::fs::write(&temporary, toml::to_string_pretty(self)?)?;
        std::fs::rename(&temporary, path)?;
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<&Graph> {
        self.graphs.iter().find(|graph| graph.name.eq_ignore_ascii_case(name))
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Graph> {
        self.graphs.iter_mut().find(|graph| graph.name.eq_ignore_ascii_case(name))
    }

    /// The graph whose database is `path`, if registered.
    pub fn find_path(&self, path: &Path) -> Option<&Graph> {
        self.graphs.iter().find(|graph| same_path(&graph.path, path))
    }

    /// Registers an existing database where it is. Nothing is moved or copied.
    pub fn add(&mut self, name: &str, path: &Path) -> Result<&Graph> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::EmptyName);
        }
        if self.get(name).is_some() {
            return Err(Error::NameTaken(name.to_owned()));
        }
        if let Some(existing) = self.find_path(path) {
            return Err(Error::PathTaken(path.display().to_string(), existing.name.clone()));
        }
        self.graphs.push(Graph {
            name: name.to_owned(),
            path: absolute(path),
            remote: None,
        });
        Ok(self.graphs.last().expect("just pushed"))
    }

    /// Registers a new graph in its own folder under `data`, as `<data>/graphs/<name>/graph.db`. The
    /// folder is created; the database is created when the graph is first opened.
    pub fn create(&mut self, name: &str, data: &Path) -> Result<&Graph> {
        self.create_in(name, &data.join("graphs"))
    }

    /// Registers a new graph in a folder of its own inside `location`, as `<location>/<name>/graph.db`.
    pub fn create_in(&mut self, name: &str, location: &Path) -> Result<&Graph> {
        if name.trim().is_empty() {
            return Err(Error::EmptyName);
        }
        if self.get(name.trim()).is_some() {
            return Err(Error::NameTaken(name.trim().to_owned()));
        }
        let folder = location.join(folder_name(name.trim()));
        std::fs::create_dir_all(&folder)?;
        self.add(name, &folder.join(DATABASE))
    }

    /// The database a chosen path stands for: the path itself, or the `graph.db` inside a folder.
    pub fn database_at(path: &Path) -> PathBuf {
        if path.is_dir() { path.join(DATABASE) } else { path.to_owned() }
    }

    /// Forgets a graph. Its database and files stay where they are.
    pub fn remove(&mut self, name: &str) -> Result<Graph> {
        let index = self
            .graphs
            .iter()
            .position(|graph| graph.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| Error::UnknownGraph(name.to_owned()))?;
        Ok(self.graphs.remove(index))
    }

    /// Sets or clears a graph's remote.
    pub fn set_remote(&mut self, name: &str, remote: Option<Remote>) -> Result<()> {
        self.get_mut(name).ok_or_else(|| Error::UnknownGraph(name.to_owned()))?.remote = remote;
        Ok(())
    }

    /// Registers, in place, every `*.db` directly in `folder` that is not registered yet: the graphs
    /// that predate the registry. Returns the names added.
    pub fn adopt(&mut self, folder: &Path) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
        let mut found: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_file() && path.extension().is_some_and(|extension| extension == "db"))
            .collect();
        found.sort();
        let mut added = Vec::new();
        for path in found {
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else { continue };
            if self.find_path(&path).is_some() {
                continue;
            }
            let name = self.free_name(stem);
            if self.add(&name, &path).is_ok() {
                added.push(name);
            }
        }
        added
    }

    /// `name`, or `name 2`, `name 3` and so on when it is taken.
    pub fn free_name(&self, name: &str) -> String {
        let name = name.trim();
        let name = if name.is_empty() { "graph" } else { name };
        (1..)
            .map(|copy| if copy == 1 { name.to_owned() } else { format!("{name} {copy}") })
            .find(|candidate| self.get(candidate).is_none())
            .expect("some numbered name is free")
    }
}

impl Remote {
    /// The keychain entry that holds this remote's secret for `graph`.
    pub fn secret_key(&self, graph: &str) -> String {
        format!("{graph}|{}|{}", self.url, self.account)
    }
}

/* === Public Functions === */

/// A graph's name for a database opened by path: its folder's name for a `graph.db`, which lives in
/// a folder of its own, or else the file's stem.
pub fn name_for(path: &Path) -> String {
    let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or("graph");
    let folder = path.parent().and_then(Path::file_name).and_then(|folder| folder.to_str());
    match folder {
        Some(folder) if path.file_name().is_some_and(|file| file == DATABASE) => folder.to_owned(),
        _ => stem.to_owned(),
    }
}

/* === Private Functions === */

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_owned())
}

fn same_path(left: &Path, right: &Path) -> bool {
    let (left, right) = (absolute(left), absolute(right));
    if cfg!(windows) { left.to_string_lossy().eq_ignore_ascii_case(&right.to_string_lossy()) } else { left == right }
}

/// A folder name safe on every platform for a graph called `name`.
fn folder_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().trim_end_matches('.').trim();
    match cleaned {
        "" | "." | ".." => "graph".to_owned(),
        cleaned => cleaned.to_owned(),
    }
}

/* === Tests === */
