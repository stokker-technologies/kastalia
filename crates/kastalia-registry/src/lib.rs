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

    /// Whether every graph of the account is copied to this device as it appears. Off by default:
    /// graphs come here one at a time, from Add Graph.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sync_all: bool,

    /// Ids of the account's graphs this device does not sync: removed from this device, still on
    /// the server.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stopped: Vec<String>,
}

/// One graph: its name, its SQLite database and the servers it syncs with. A graph lives in a
/// folder of its own: `graph.db` with its journal files, `files` for attachments and its backups.
/// Older graphs may still be a loose `<name>.db` with `<name>.files` beside it.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Graph {
    pub name: String,
    pub path: PathBuf,

    /// One entry per server account. Older single tables still read.
    #[serde(default, rename = "remote", deserialize_with = "one_or_many", skip_serializing_if = "Vec::is_empty")]
    pub remotes: Vec<Remote>,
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
            remotes: Vec::new(),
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
        std::fs::create_dir_all(location)?;
        std::fs::create_dir(&folder)?;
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

    /// Everything that belongs to `graph` on disk: its folder when it has one of its own, or else its
    /// database, journal files, blobs, Typst folder, local state and backups.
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
            kastalia_typst::folder_for(database),
            kastalia_typst::state_for(database),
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

    /// Moves all of a graph's data to the system's trash, from where it can still be restored. The
    /// graph must not be open, and stays listed until [`Registry::remove`]. This blocks, and on
    /// Windows dispatches window messages meanwhile, so a window calls it only off the main thread.
    pub fn trash(graph: &Graph) -> Result<()> {
        let paths = Self::data_of(graph);
        if paths.is_empty() {
            return Ok(());
        }
        trash::delete_all(&paths).map_err(|error| Error::Trash(error.to_string()))
    }

    /// Renames the graph `name` to `to`; a change of case alone is allowed. With `move_folder`, a
    /// graph in a folder of its own named after it moves to a folder named after `to` beside it,
    /// unless that folder exists; the graph must then be closed. Returns the graph as renamed.
    pub fn rename(&mut self, name: &str, to: &str, move_folder: bool) -> Result<&Graph> {
        let to = to.trim();
        if to.is_empty() {
            return Err(Error::EmptyName);
        }
        let index = self
            .graphs
            .iter()
            .position(|graph| graph.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| Error::UnknownGraph(name.to_owned()))?;
        if self.graphs.iter().enumerate().any(|(other, graph)| other != index && graph.name.eq_ignore_ascii_case(to)) {
            return Err(Error::NameTaken(to.to_owned()));
        }
        let old = self.graphs[index].name.clone();
        let database = self.graphs[index].path.clone();
        let folder = database.parent().filter(|folder| folder.file_name().is_some_and(|file| file.to_string_lossy() == folder_name(&old)));
        if move_folder
            && let Some(folder) = folder.filter(|_| is_graph_folder(&database))
            && folder_name(&old) != folder_name(to)
        {
            let target = folder.with_file_name(folder_name(to));
            // A Folder of That Name Holds Something Else, or a Change of Case on a Disk That Ignores It: the Graph Stays Put.
            if !target.exists() {
                std::fs::rename(folder, &target)?;
                self.graphs[index].path = target.join(DATABASE);
            }
        }
        self.graphs[index].name = to.to_owned();
        if self.default.as_deref().is_some_and(|default| default.eq_ignore_ascii_case(&old)) {
            self.default = Some(to.to_owned());
        }
        Ok(&self.graphs[index])
    }

    /// Publish to one account without replacing any other destination.
    pub fn add_remote(&mut self, name: &str, remote: Remote) -> Result<()> {
        let graph = self.get_mut(name).ok_or_else(|| Error::UnknownGraph(name.to_owned()))?;
        graph.remotes.retain(|r| r.url != remote.url || r.account != remote.account);
        graph.remotes.push(remote);
        Ok(())
    }

    pub fn remove_remote(&mut self, name: &str, url: &str, account: &str) -> Result<()> {
        let graph = self.get_mut(name).ok_or_else(|| Error::UnknownGraph(name.to_owned()))?;
        graph.remotes.retain(|r| r.url != url || r.account != account);
        Ok(())
    }

    /// Replaces the entire list, for a newly joined graph.
    pub fn set_remote(&mut self, name: &str, remote: Option<Remote>) -> Result<()> {
        self.get_mut(name).ok_or_else(|| Error::UnknownGraph(name.to_owned()))?.remotes = remote.into_iter().collect();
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

    /// Turns copying every graph of a server account here on or off.
    pub fn set_sync_all(&mut self, url: &str, account: &str, sync_all: bool) {
        if let Some(server) = self.servers.iter_mut().find(|server| server.url == url && server.account == account) {
            server.sync_all = sync_all;
        }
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
        let matches =
            |known: &&Graph, id: &str| known.remotes.iter().any(|r| r.is_server() && r.url == url && r.account == account && r.graph == id);
        self.graphs.iter().find(|g| matches(g, graph)).or_else(|| self.graphs.iter().find(|g| g.name == name && matches(g, "")))
    }

    /// `name`, or `name 2`, `name 3` and so on when it is taken.
    pub fn free_name(&self, name: &str) -> String {
        let name = folder_name(name.trim());
        let name = name.as_str();
        (1..)
            .map(|copy| if copy == 1 { name.to_owned() } else { format!("{name} {copy}") })
            .find(|candidate| self.get(candidate).is_none())
            .expect("some numbered name is free")
    }
}

impl Graph {
    /// The sole remote for actions which require a single destination.
    pub fn remote(&self) -> Option<&Remote> {
        match self.remotes.as_slice() {
            [remote] => Some(remote),
            _ => None,
        }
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

/// Reads a graph's remotes from a list of tables, or from the single table older files hold.
fn one_or_many<'de, D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<Vec<Remote>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(Remote),
        Many(Vec<Remote>),
    }
    Ok(match OneOrMany::deserialize(deserializer)? {
        OneOrMany::One(remote) => vec![remote],
        OneOrMany::Many(remotes) => remotes,
    })
}

/// Whether `database` is a `graph.db` alone in a folder of its own, holding nothing but its journal
/// files, `files` and backups, so the whole folder is the graph.
fn is_graph_folder(database: &Path) -> bool {
    if database.file_name().is_none_or(|file| file != DATABASE) {
        return false;
    }
    let Some(Ok(entries)) = database.parent().map(std::fs::read_dir) else { return false };
    entries.filter_map(std::result::Result::ok).all(|entry| {
        let file = entry.file_name().to_string_lossy().into_owned();
        matches!(
            file.as_str(),
            "graph.db" | "graph.db-wal" | "graph.db-shm" | "graph.db.lock" | "files" | "typst" | "graph.typst-state" | "backups"
        ) || is_backup_of(&file, "graph")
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
    if kastalia_typst::allowed(&format!("{cleaned}/lib.typ")) { cleaned.to_owned() } else { "graph".to_owned() }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_names_only_allocate_fresh_children() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("library");
        for name in ["..", "../escape", r"C:\outside", r"\\server\share", "/abs", "NUL"] {
            let mut registry = Registry::default();
            let local = registry.free_name(name);
            assert_eq!(Path::new(&local).components().count(), 1);
            assert!(kastalia_typst::allowed(&format!("{local}/lib.typ")));
            let location = root.join(format!("test-{}", local.len())).join(&local);
            std::fs::create_dir_all(&location).unwrap();
            assert!(registry.create_in(name, location.parent().unwrap()).is_err());
        }
    }
}
