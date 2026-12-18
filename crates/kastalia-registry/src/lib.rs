/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The graphs Kastalia knows: each one's name, the database it lives in, and an optional remote.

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
    /// The graph opened on start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,

    #[serde(default, rename = "graph")]
    pub graphs: Vec<Graph>,

    /// The servers this device is signed in to. Each one's graphs sync here automatically, except
    /// those stopped on this device.
    #[serde(default, rename = "server", skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<Server>,
}

/// A server account this device is signed in to. Its token lives in the keychain, never here.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Server {
    pub url: String,
    pub account: String,

    /// The account's display name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,

    /// The server's own name, as it introduces itself.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,

    /// Ids of the account's graphs this device does not sync: removed from this device, still on
    /// the server.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stopped: Vec<String>,
}

/// One graph: its name, its SQLite database and the server it syncs with, if any. A graph lives in a
/// folder of its own: `graph.db` with its journal files, `files` for attachments and its backups.
/// Older graphs may still be a loose `<name>.db` with `<name>.files` beside it.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Graph {
    pub name: String,
    pub path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<Remote>,
}

/// A server a graph syncs with. The secret is never stored here, only in the keychain.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Remote {
    pub url: String,
    pub account: String,
    pub auth: Auth,

    /// The account's display name, shown instead of its id; empty when the server gave none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,

    /// The graph's id on a server; empty for peers and for graphs joined before ids were kept.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub graph: String,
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

    /// A graph joined through an invite: the host knows this device by its key, so no secret.
    Invite,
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
        if self.is_default(name) {
            self.default = None;
        }
        Ok(self.graphs.remove(index))
    }

    /// Makes `name` the graph opened on start.
    pub fn set_default(&mut self, name: &str) -> Result<()> {
        let graph = self.get(name).ok_or_else(|| Error::UnknownGraph(name.to_owned()))?;
        self.default = Some(graph.name.clone());
        Ok(())
    }

    pub fn is_default(&self, name: &str) -> bool {
        self.default.as_deref().is_some_and(|default| default.eq_ignore_ascii_case(name))
    }

    /// Moves a loose graph (`<name>.db` with `<name>.files` beside it) into a folder of its own,
    /// `<library>/<new name>/`, and registers it there under `new_name`. The database and its journal
    /// files are copied to `<backups>/<name>-<time>/` first. Every move is a rename, so nothing is
    /// rewritten, and a failed move puts back what was moved. The graph must not be open.
    pub fn move_into_folder(&mut self, name: &str, new_name: &str, library: &Path, backups: &Path) -> Result<PathBuf> {
        let graph = self.get(name).ok_or_else(|| Error::UnknownGraph(name.to_owned()))?.clone();
        if !new_name.eq_ignore_ascii_case(name) && self.get(new_name).is_some() {
            return Err(Error::NameTaken(new_name.to_owned()));
        }
        let target = library.join(folder_name(new_name));
        if target.exists() && std::fs::read_dir(&target)?.next().is_some() {
            return Err(Error::FolderTaken(target.display().to_string()));
        }
        let database = &graph.path;
        let journals = [suffixed(database, "-wal"), suffixed(database, "-shm")];
        let stamp = time::OffsetDateTime::now_utc().unix_timestamp();
        let backup = backups.join(format!("{}-{stamp}", folder_name(name)));
        std::fs::create_dir_all(&backup)?;
        for source in std::iter::once(database).chain(&journals).filter(|path| path.exists()) {
            std::fs::copy(source, backup.join(source.file_name().expect("a file")))?;
        }
        std::fs::create_dir_all(&target)?;
        let stem = database.file_stem().and_then(|stem| stem.to_str()).unwrap_or("graph").to_owned();
        let mut moves = vec![(database.clone(), target.join(DATABASE))];
        for (journal, suffix) in journals.iter().zip(["-wal", "-shm"]) {
            if journal.exists() {
                moves.push((journal.clone(), target.join(format!("{DATABASE}{suffix}"))));
            }
        }
        let files = database.with_file_name(format!("{stem}.files"));
        if files.exists() {
            moves.push((files, target.join("files")));
        }
        if let Some(parent) = database.parent() {
            for entry in std::fs::read_dir(parent)?.filter_map(std::result::Result::ok) {
                let file = entry.file_name().to_string_lossy().into_owned();
                if is_backup_of(&file, &stem) {
                    moves.push((entry.path(), target.join(file.replacen(&stem, "graph", 1))));
                }
            }
        }
        let size = std::fs::metadata(database)?.len();
        let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
        for (from, to) in moves {
            if let Err(error) = std::fs::rename(&from, &to) {
                for (from, to) in done.iter().rev() {
                    std::fs::rename(to, from).ok();
                }
                return Err(error.into());
            }
            done.push((from, to));
        }
        let moved = target.join(DATABASE);
        if std::fs::metadata(&moved)?.len() != size {
            return Err(Error::Moved(format!("{} changed size while moving", moved.display())));
        }
        let was_default = self.is_default(name);
        let entry = self.get_mut(name).expect("checked above");
        entry.name = new_name.to_owned();
        entry.path = moved.clone();
        if was_default {
            self.default = Some(new_name.to_owned());
        }
        Ok(moved)
    }

    /// Everything that belongs to `graph` on disk: its folder when it has one of its own, or else its
    /// database, journal files, files folder and backups.
    pub fn data_of(graph: &Graph) -> Vec<PathBuf> {
        let database = &graph.path;
        let Some(folder) = database.parent() else { return vec![database.clone()] };
        if is_graph_folder(database) {
            return vec![folder.to_owned()];
        }
        let stem = database.file_stem().and_then(|stem| stem.to_str()).unwrap_or("graph").to_owned();
        let mut paths = vec![
            database.clone(),
            suffixed(database, "-wal"),
            suffixed(database, "-shm"),
            database.with_file_name(format!("{stem}.files")),
        ];
        if let Ok(entries) = std::fs::read_dir(folder) {
            paths.extend(
                entries
                    .filter_map(std::result::Result::ok)
                    .filter(|entry| is_backup_of(&entry.file_name().to_string_lossy(), &stem))
                    .map(|entry| entry.path()),
            );
        }
        paths.retain(|path| path.exists());
        paths
    }

    /// Forgets a graph and moves all of its data to the system's trash, from where it can still be
    /// restored. The graph must not be open.
    pub fn delete(&mut self, name: &str) -> Result<Graph> {
        let graph = self.get(name).ok_or_else(|| Error::UnknownGraph(name.to_owned()))?.clone();
        let paths = Self::data_of(&graph);
        if !paths.is_empty() {
            trash::delete_all(&paths).map_err(|error| Error::Trash(error.to_string()))?;
        }
        self.remove(name)
    }

    /// Sets or clears a graph's remote.
    pub fn set_remote(&mut self, name: &str, remote: Option<Remote>) -> Result<()> {
        self.get_mut(name).ok_or_else(|| Error::UnknownGraph(name.to_owned()))?.remote = remote;
        Ok(())
    }

    /// The server account `url` and `account` name, if this device is signed in to it.
    pub fn server(&self, url: &str, account: &str) -> Option<&Server> {
        self.servers.iter().find(|server| server.url == url && server.account == account)
    }

    /// Records a sign-in to a server account, keeping the graphs already stopped on this device.
    pub fn sign_in(&mut self, server: Server) {
        match self.servers.iter_mut().find(|known| known.url == server.url && known.account == server.account) {
            Some(known) => {
                known.name = server.name;
                known.title = server.title;
            }
            None => self.servers.push(server),
        }
    }

    /// Forgets a server account, and with it which of its graphs were stopped here.
    pub fn sign_out(&mut self, url: &str, account: &str) -> Option<Server> {
        let index = self.servers.iter().position(|server| server.url == url && server.account == account)?;
        Some(self.servers.remove(index))
    }

    /// Stops or resumes syncing the server graph `graph` on this device.
    pub fn set_stopped(&mut self, url: &str, account: &str, graph: &str, stopped: bool) {
        let Some(server) = self.servers.iter_mut().find(|server| server.url == url && server.account == account) else { return };
        server.stopped.retain(|id| id != graph);
        if stopped {
            server.stopped.push(graph.to_owned());
        }
    }

    /// The registered graph that is the server graph `graph`, named `name` there. Graphs joined
    /// before ids were kept are matched by name.
    pub fn synced(&self, url: &str, account: &str, graph: &str, name: &str) -> Option<&Graph> {
        let remotes = || {
            self.graphs.iter().filter(move |known| {
                known.remote.as_ref().is_some_and(|remote| remote.auth == Auth::Token && remote.url == url && remote.account == account)
            })
        };
        remotes()
            .find(|known| known.remote.as_ref().is_some_and(|remote| remote.graph == graph))
            .or_else(|| remotes().find(|known| known.remote.as_ref().is_some_and(|remote| remote.graph.is_empty()) && known.name == name))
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
    /// Who this graph syncs as, for people: the account's name, else its id.
    pub fn who(&self) -> &str {
        if self.name.is_empty() { &self.account } else { &self.name }
    }

    /// The server's address without its scheme, such as `notes.example.com`.
    pub fn host(&self) -> &str {
        self.url.split_once("://").map_or(self.url.as_str(), |(_, rest)| rest).trim_end_matches('/')
    }

    /// Whether this graph syncs with a server account, as opposed to a peer.
    pub fn is_server(&self) -> bool {
        self.auth == Auth::Token
    }

    /// The keychain entry that holds this remote's secret for `graph`.
    pub fn secret_key(&self, graph: &str) -> String {
        format!("{graph}|{}|{}", self.url, self.account)
    }
}

impl Server {
    /// The keychain entry that holds this account's device token.
    pub fn secret_key(&self) -> String {
        format!("server|{}|{}", self.url, self.account)
    }

    /// The server's name for people: its own, else its address.
    pub fn label(&self) -> &str {
        if self.title.is_empty() { self.url.split_once("://").map_or(self.url.as_str(), |(_, rest)| rest) } else { &self.title }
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

/// Whether `database` is a `graph.db` alone in a folder of its own, holding nothing but its journal
/// files, `files` and backups, so the whole folder is the graph.
fn is_graph_folder(database: &Path) -> bool {
    if database.file_name().is_none_or(|file| file != DATABASE) {
        return false;
    }
    let Some(Ok(entries)) = database.parent().map(std::fs::read_dir) else { return false };
    entries.filter_map(std::result::Result::ok).all(|entry| {
        let file = entry.file_name().to_string_lossy().into_owned();
        matches!(file.as_str(), "graph.db" | "graph.db-wal" | "graph.db-shm" | "files") || is_backup_of(&file, "graph")
    })
}

/// Whether `file` is one of the migration backups of the database named `<stem>.db`.
fn is_backup_of(file: &str, stem: &str) -> bool {
    file.strip_prefix(stem).is_some_and(|rest| rest.starts_with(".v") && rest.contains("-backup.db.bak"))
}

/// `path` with `suffix` added to its file name, as SQLite names its journal files.
fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(suffix);
    path.with_file_name(name)
}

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
