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
pub mod policy;
pub mod secrets;

/* === Re-Exports === */

pub use error::{Error, Result};
pub use secrets::{Keychain, Saved, Secrets, Session, identity_key};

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
    /// Only folders allocated here may be removed when initialization fails.
    #[serde(skip)]
    created: std::collections::BTreeSet<PathBuf>,

    /// The databases the file listed when this program last read or wrote it, which tells a graph
    /// another program added from one removed here.
    #[serde(skip)]
    listed: Listed,

    /// The graph a command uses when none is named, and the app opens when the last one is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,

    #[serde(default, rename = "graph")]
    pub graphs: Vec<Graph>,

    /// The servers this device is signed in to. Each one's graphs sync here automatically, except
    /// those stopped on this device.
    #[serde(default, rename = "server", skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<Server>,
}

/// Bookkeeping, so two lists with the same graphs are equal whenever they were read.
#[derive(Clone, Debug, Default)]
struct Listed(std::collections::BTreeSet<PathBuf>);

/// A server account this device is signed in to. Its token lives in the keychain, never here.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Server {
    pub url: String,
    pub account: String,

    /// The account's display name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,

    /// The name in Settings when this device last gave the account its name, `None` for the default. A
    /// different one there still has to be sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub named: Option<String>,

    /// The server's own name, as it introduces itself.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,

    /// Whether every graph of the account is copied to this device as it appears. Off by default:
    /// graphs come here one at a time, from Add Graph.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sync_all: bool,

    /// Whether someone logged out here and kept the graphs: nothing syncs until they log in again,
    /// which needs no code.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub logged_out: bool,

    /// Ids of the account's devices this one knows of, so it can say when one was added.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub devices: Vec<String>,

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

impl PartialEq for Listed {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Listed {}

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
        match toml::from_str::<Self>(&text) {
            Ok(mut registry) => {
                registry.listed = Listed(registry.graphs.iter().map(|graph| graph.path.clone()).collect());
                Ok(Loaded { registry, set_aside: None })
            }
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

    /// Takes in the graphs another program added to the list at `path` since this one read it, such
    /// as `kastalia export` while the app runs, so saving keeps them. Returns whether there were any.
    pub fn adopt(&mut self, path: &Path) -> Result<bool> {
        let file = match std::fs::read_to_string(path) {
            // An Unreadable List Is Replaced by the Save That Follows, as Before.
            Ok(text) => toml::from_str::<Self>(&text).unwrap_or_default(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(error.into()),
        };
        let mut adopted = false;
        for mut graph in file.graphs {
            if !self.listed.0.contains(&graph.path) && self.find_path(&graph.path).is_none() {
                graph.name = self.free_name(&graph.name);
                self.graphs.push(graph);
                adopted = true;
            }
        }
        self.listed = Listed(self.graphs.iter().map(|graph| graph.path.clone()).collect());
        Ok(adopted)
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
        let database = folder.join(DATABASE);
        self.add(name, &database).inspect_err(|_| {
            let _ = std::fs::remove_dir(&folder);
        })?;
        self.created.insert(absolute(&database));
        Ok(self.graphs.last().expect("just added"))
    }

    /// Roll back a successful create_in whose initialization or restore failed.
    /// A concurrent write makes remove_dir fail safely. Never recurse into the folder.
    pub fn cancel_create(&mut self, name: &str) -> Result<()> {
        let created = self.get(name).is_some_and(|graph| self.created.contains(&graph.path));
        let graph = self.remove(name)?;
        if created
            && graph.path.file_name().is_some_and(|file| file == DATABASE)
            && let Some(folder) = graph.path.parent()
            && folder.file_name().is_some_and(|leaf| leaf == folder_name(&graph.name).as_str())
            && let Err(error) = std::fs::remove_dir(folder)
            && !matches!(error.kind(), std::io::ErrorKind::DirectoryNotEmpty | std::io::ErrorKind::NotFound)
        {
            return Err(error.into());
        }
        Ok(())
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
        let graph = self.graphs.remove(index);
        self.created.remove(&graph.path);
        Ok(graph)
    }

    /// Makes `name` the default graph.
    pub fn set_default(&mut self, name: &str) -> Result<()> {
        let graph = self.get(name).ok_or_else(|| Error::UnknownGraph(name.to_owned()))?;
        self.default = Some(graph.name.clone());
        Ok(())
    }

    pub fn is_default(&self, name: &str) -> bool {
        self.default.as_deref().is_some_and(|default| default.eq_ignore_ascii_case(name))
    }

    /// Graph data on disk, before checking for shared attachments and backups.
    pub fn data_of(graph: &Graph, user: &Path) -> Result<Vec<PathBuf>> {
        Self::deletion_paths(graph, user).map(|(data, _)| data)
    }

    /// Separate graph data from generic folders whose ownership is uncertain.
    fn deletion_paths(graph: &Graph, user: &Path) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
        let database = &graph.path;
        let folder = database.parent().ok_or_else(|| Error::Trash(database.display().to_string()))?;
        if !database.is_file() {
            return Err(Error::Trash(format!("database missing or inaccessible: {}", database.display())));
        }
        let stem = database.file_stem().and_then(|stem| stem.to_str()).unwrap_or("graph");
        let mut paths = vec![
            database.clone(),
            suffixed(database, "-wal"),
            suffixed(database, "-shm"),
            suffixed(database, "-journal"),
            suffixed(database, ".lock"),
            suffixed(database, ".endpoint"),
            kastalia_runtime::files_folder(database),
            kastalia_runtime::backup::folder_for(database),
        ];
        let mut kept = Vec::new();
        if database.file_name().is_some_and(|name| name == DATABASE) && !is_graph_folder(database) {
            for name in ["files", "backups"] {
                let path = folder.join(name);
                paths.retain(|candidate| candidate != &path);
                if path.try_exists()? {
                    kept.push(path);
                }
            }
        }
        paths.extend(kastalia_runtime::project::synced_files(database, user).map_err(|e| Error::Trash(e.to_string()))?);
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            if is_backup_of(&entry.file_name().to_string_lossy(), stem) {
                paths.push(entry.path());
            }
        }
        let mut data = Vec::new();
        for path in paths {
            if std::fs::symlink_metadata(&path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) && path != *database {
                continue;
            }
            kastalia_typst::check_roots(user, &path).map_err(|e| Error::Trash(format!("{} stays in place ({e})", path.display())))?;
            data.push(path);
        }
        Ok((data, kept))
    }

    /// Moves all of a graph's data to the system's trash, from where it can still be restored. The
    /// graph must not be open, and stays listed until [`Registry::remove`]. This blocks, and on
    /// Windows dispatches window messages meanwhile, so a window calls it only off the main thread.
    /// Returns paths left in place because another registered graph shares them or because
    /// `files/` and `backups/` beside a loose `graph.db` may belong to the user.
    pub fn trash(&self, graph: &Graph, user: &Path) -> Result<Vec<PathBuf>> {
        let (mut paths, mut kept) =
            Self::deletion_paths(graph, user).map_err(|e| Error::Trash(format!("{} was not moved ({e})", graph.path.display())))?;
        for folder in [kastalia_runtime::files_folder(&graph.path), kastalia_runtime::backup::folder_for(&graph.path)] {
            if paths.contains(&folder)
                && self.graphs.iter().any(|other| {
                    !same_path(&graph.path, &other.path)
                        && [kastalia_runtime::files_folder(&other.path), kastalia_runtime::backup::folder_for(&other.path)]
                            .iter()
                            .any(|path| kastalia_typst::check_roots(path, &folder).is_err())
                })
            {
                paths.retain(|path| path != &folder);
                kept.push(folder);
            }
        }
        // Migration backups also use just the stem, regardless of database extension.
        let stem = graph.path.file_stem().and_then(|s| s.to_str()).unwrap_or("graph");
        let parent = graph.path.parent().expect("validated database path");
        paths.retain(|path| {
            if path.parent() == Some(parent)
                && path.file_name().is_some_and(|file| is_backup_of(&file.to_string_lossy(), stem))
                && self.graphs.iter().any(|other| {
                    !same_path(&graph.path, &other.path)
                        && kastalia_typst::check_roots(&other.path.with_extension("db"), &graph.path.with_extension("db")).is_err()
                })
            {
                kept.push(path.clone());
                return false;
            }
            true
        });
        // Never hand a project directory to recursive trash. Prune only ancestors of
        // removed files, deepest first, with an atomic empty-directory check.
        let project = kastalia_typst::folder_for(&graph.path);
        let mut prune = std::collections::BTreeSet::new();
        for path in &paths {
            prune.extend(path.ancestors().skip(1).take_while(|dir| dir.starts_with(&project)));
        }
        if is_graph_folder(&graph.path)
            && let Some(parent) = graph.path.parent()
            && kastalia_typst::check_roots(user, parent).is_ok()
        {
            prune.insert(parent);
        }
        let result = trash::delete_all(&paths);
        let remaining: Vec<_> = paths
            .iter()
            .filter(|path| !std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound))
            .map(|path| path.display().to_string())
            .collect();
        if !remaining.is_empty() {
            let reason = result.err().map(|e| format!(" ({e})")).unwrap_or_default();
            return Err(Error::Trash(format!("still on disk: {}{reason}", remaining.join(", "))));
        }
        result.map_err(|error| Error::Trash(error.to_string()))?;
        for directory in prune.into_iter().rev() {
            if let Err(error) = std::fs::remove_dir(directory)
                && !matches!(error.kind(), std::io::ErrorKind::DirectoryNotEmpty | std::io::ErrorKind::NotFound)
            {
                return Err(Error::Trash(format!("{} stays in place ({error})", directory.display())));
            }
        }
        Ok(kept)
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

    /// The server accounts this device syncs with: the ones it is signed in to and not logged out of.
    pub fn signed_in(&self) -> impl Iterator<Item = &Server> {
        self.servers.iter().filter(|server| !server.logged_out)
    }

    /// The server account `url` and `account` name, to change what is known of it.
    pub fn server_mut(&mut self, url: &str, account: &str) -> Option<&mut Server> {
        self.servers.iter_mut().find(|server| server.url == url && server.account == account)
    }

    /// Records a sign-in to a server account, keeping the graphs already stopped on this device.
    pub fn sign_in(&mut self, server: Server) {
        match self.servers.iter_mut().find(|known| known.url == server.url && known.account == server.account) {
            Some(known) => {
                known.name = server.name;
                known.title = server.title;
                known.logged_out = false;
            }
            None => self.servers.push(server),
        }
    }

    /// Keeps what the person of a server account is called, here and with each graph that syncs with it.
    /// Whether anything changed.
    pub fn name_account(&mut self, url: &str, account: &str, name: &str) -> bool {
        let server = self.servers.iter_mut().filter(|server| server.url == url && server.account == account).map(|server| &mut server.name);
        let remotes = self.graphs.iter_mut().flat_map(|graph| graph.remotes.iter_mut());
        let remotes = remotes.filter(|remote| remote.is_server() && remote.url == url && remote.account == account);
        let mut changed = false;
        for kept in server.chain(remotes.map(|remote| &mut remote.name)).filter(|kept| *kept != name) {
            name.clone_into(kept);
            changed = true;
        }
        changed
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

    /// A fresh folder and registration for a join, restore or new local graph.
    pub fn free_name_in(&self, name: &str, library: &Path) -> Result<String> {
        let base = folder_name(name.trim());
        for n in 1.. {
            let suffix = if n == 1 { String::new() } else { format!(" {n}") };
            let mut stem = base.clone();
            while stem.len() + suffix.len() > 255 {
                stem.pop();
            }
            let candidate = format!("{stem}{suffix}");
            let folder = library.join(&candidate);
            if self.get(&candidate).is_some() || self.find_path(&folder.join(DATABASE)).is_some() {
                continue;
            }
            match std::fs::symlink_metadata(folder) {
                Ok(_) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(candidate),
                Err(error) => return Err(error.into()),
            }
        }
        unreachable!()
    }

    /// Registration only, for opening an existing graph. Use free_name_in for a fresh destination.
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

/// Where the graph list, settings and themes live: `KASTALIA_CONFIG`, `%APPDATA%\Kastalia`, or `$XDG_CONFIG_HOME/kastalia`.
pub fn config_dir() -> PathBuf {
    if let Some(base) = std::env::var_os("KASTALIA_CONFIG") {
        return PathBuf::from(base);
    }
    if let Some(base) = std::env::var_os("APPDATA") {
        return PathBuf::from(base).join("Kastalia");
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("kastalia")
}

/// Where new graphs and the log go: `KASTALIA_DATA`, the `KASTALIA_CONFIG` folder when only that is
/// set, so a moved config never touches the real data, or `%APPDATA%\Kastalia`, or
/// `$XDG_DATA_HOME/kastalia`.
pub fn data_dir() -> PathBuf {
    if let Some(base) = std::env::var_os("KASTALIA_DATA").or_else(|| std::env::var_os("KASTALIA_CONFIG")) {
        return PathBuf::from(base);
    }
    if let Some(base) = std::env::var_os("APPDATA") {
        return PathBuf::from(base).join("Kastalia");
    }
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("kastalia")
}

/// The Graph Library, where new graphs go: the folder the organization or the person chose, or
/// `graphs` in the data folder.
pub fn library_dir() -> PathBuf {
    #[derive(Default, Deserialize)]
    struct Settings {
        library: Option<PathBuf>,
    }
    let chosen = policy::library().or_else(|| {
        let text = std::fs::read_to_string(config_dir().join("settings.toml")).ok()?;
        toml::from_str::<Settings>(&text).ok()?.library
    });
    chosen.unwrap_or_else(|| data_dir().join("graphs"))
}

/// Resolve a Windows shell folder independently of the caller's environment.
#[cfg(windows)]
pub fn known_folder(folder: &windows_sys::core::GUID) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;
    let mut raw: *mut u16 = std::ptr::null_mut();
    // SAFETY: The Folder Id Is a Static GUID and `raw` Receives a Shell-Allocated, NUL-Terminated
    // String, Read Up to Its NUL and Then Freed With CoTaskMemFree, as the Function Documents.
    #[allow(unsafe_code)]
    unsafe {
        let result = SHGetKnownFolderPath(folder, 0, std::ptr::null_mut(), &mut raw);
        let path = (result >= 0 && !raw.is_null()).then(|| {
            let length = (0..).take_while(|index| *raw.add(*index) != 0).count();
            PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(raw, length)))
        });
        CoTaskMemFree(raw.cast());
        path
    }
}

/// Where drawn diagrams and other rebuildable files go: `KASTALIA_CACHE`, a `cache` folder in the
/// data folder when `KASTALIA_DATA` or `KASTALIA_CONFIG` moved it, `%LOCALAPPDATA%\Kastalia\Cache`,
/// or `$XDG_CACHE_HOME/kastalia`. Deleting it loses nothing.
pub fn cache_dir() -> PathBuf {
    if let Some(base) = std::env::var_os("KASTALIA_CACHE") {
        return PathBuf::from(base);
    }
    if std::env::var_os("KASTALIA_DATA").is_some() || std::env::var_os("KASTALIA_CONFIG").is_some() {
        return data_dir().join("cache");
    }
    if let Some(base) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(base).join("Kastalia").join("Cache");
    }
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("kastalia")
}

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
    let Some(Ok(mut entries)) = database.parent().map(std::fs::read_dir) else { return false };
    entries.all(|entry| {
        let Ok(entry) = entry else { return false };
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
    fn saving_keeps_graphs_another_program_added() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(FILE);
        let mut app = Registry::default();
        app.create_in("Notes", tmp.path()).unwrap();
        app.create_in("Old", tmp.path()).unwrap();
        assert!(!app.adopt(&path).unwrap(), "no list yet");
        app.save(&path).unwrap();

        // A Command Adds One While the App Has Its Own List in Memory.
        let mut command = Registry::load(&path).unwrap().registry;
        command.create_in("Team", tmp.path()).unwrap();
        command.save(&path).unwrap();
        app.remove("Old").unwrap();
        assert!(app.adopt(&path).unwrap());
        app.save(&path).unwrap();
        let names = |registry: &Registry| registry.graphs.iter().map(|graph| graph.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&Registry::load(&path).unwrap().registry), ["Notes", "Team"], "the removed graph stays removed");
        app.remove("Team").unwrap();
        assert!(!app.adopt(&path).unwrap(), "a graph adopted once can be removed");
        assert_eq!(names(&app), ["Notes"]);
    }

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

    #[test]
    fn fresh_names_and_failed_creations_respect_existing_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let library = tmp.path();
        let mut registry = Registry::default();
        std::fs::create_dir(library.join("Notes")).unwrap();
        std::fs::write(library.join("Notes/.DS_Store"), "keep").unwrap();
        registry.add("Notes 2", &library.join("external.db")).unwrap();
        assert_eq!(registry.free_name_in("Notes", library).unwrap(), "Notes 3");
        registry.create_in("Restored", library).unwrap();
        registry.cancel_create("Restored").unwrap();
        assert!(!library.join("Restored").exists());
        registry.create_in("Restored", library).unwrap();
        std::fs::write(library.join("Restored/keep"), "keep").unwrap();
        registry.cancel_create("Restored").unwrap();
        assert!(library.join("Restored/keep").exists());
        registry.add("Registered", &library.join("Other/graph.db")).unwrap();
        assert!(registry.create_in("Other", library).is_err());
        assert!(!library.join("Other").exists());
        std::fs::create_dir(library.join("Existing")).unwrap();
        registry.add("Existing", &library.join("Existing/graph.db")).unwrap();
        registry.cancel_create("Existing").unwrap();
        assert!(library.join("Existing").exists());
    }

    #[test]
    fn whole_folder_shortcut_never_includes_a_personal_or_unowned_project() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("notes");
        std::fs::create_dir(&root).unwrap();
        let mut registry = Registry::default();
        let graph = registry.add("Notes", &root.join(DATABASE)).unwrap();
        let project = root.join("typst");
        let user = tmp.path().join("user");
        kastalia_typst::scaffold(&project).unwrap();
        let mut ws = kastalia_runtime::Workspace::open(&graph.path).unwrap();
        assert!(!Registry::data_of(graph, &user).unwrap().iter().any(|path| project.starts_with(path)));
        ws.sync_project(&user, false).unwrap();
        ws.close().unwrap();
        let paths = Registry::data_of(graph, &user).unwrap();
        assert!(paths.contains(&project.join("lib.typ")));
        assert!(!paths.contains(&project));
        assert!(!Registry::data_of(graph, &project).unwrap().iter().any(|path| project.starts_with(path)));
        std::fs::rename(&project, tmp.path().join("moved")).unwrap();
        std::fs::create_dir(&project).unwrap();
        assert!(!Registry::data_of(graph, &user).unwrap().iter().any(|path| project.starts_with(path)));
    }

    #[test]
    fn unowned_project_does_not_strand_other_graph_data() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut registry = Registry::default();
        let graph = registry.add("Notes", &root.join(DATABASE)).unwrap();
        let mut ws = kastalia_runtime::Workspace::open(&graph.path).unwrap();
        kastalia_typst::scaffold(&root.join("typst")).unwrap();
        ws.sync_project(&root.join("user"), false).unwrap();
        ws.close().unwrap();
        std::fs::remove_file(root.join("typst").join(kastalia_typst::OWNER)).unwrap();
        for folder in ["files", "backups"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        for file in ["graph.db.lock", "graph.v1-backup.db.bak"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        assert!(is_graph_folder(&graph.path));
        let paths = Registry::data_of(graph, &root.join("user")).unwrap();
        for entry in std::fs::read_dir(root).unwrap() {
            let entry = entry.unwrap();
            assert_eq!(paths.contains(&entry.path()), entry.file_name() != "typst", "{entry:?}");
        }
    }

    #[test]
    fn trash_refuses_protected_graph_data_before_moving_anything() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut registry = Registry::default();
        let graph = registry.add("Notes", &root.join(DATABASE)).unwrap().clone();
        std::fs::write(&graph.path, "").unwrap();
        let error = registry.trash(&graph, root).unwrap_err();
        assert!(error.to_string().contains(DATABASE));
        let files = root.join("files");
        std::fs::create_dir(&files).unwrap();
        let error = registry.trash(&graph, &files.join("personal")).unwrap_err();
        assert!(error.to_string().contains("files"));
        assert!(graph.path.is_file());
        std::fs::remove_file(&graph.path).unwrap();
        let error = registry.trash(&graph, &root.join("user")).unwrap_err();
        assert!(error.to_string().contains(DATABASE));
        assert!(files.is_dir());
    }

    #[test]
    fn deletion_preserves_unsynced_project_contents() {
        use std::fs;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let user = root.join("user");
        let mut registry = Registry::default();
        let graph = registry.add("Notes", &root.join("notes.db")).unwrap().clone();
        let project = root.join("notes.typst");
        fs::create_dir(&project).unwrap();
        fs::write(project.join("personal.pdf"), "private").unwrap();
        let mut ws = kastalia_runtime::Workspace::open(&graph.path).unwrap();
        ws.sync_project(&user, false).unwrap();
        assert!(!project.join(kastalia_typst::OWNER).exists());
        assert!(!kastalia_typst::state_for(&graph.path).exists());
        fs::create_dir(project.join("modules")).unwrap();
        fs::write(project.join("modules/synced.typ"), "synced").unwrap();
        fs::write(project.join("draft.typ"), "synced").unwrap();
        ws.sync_project(&user, false).unwrap();
        ws.close().unwrap();
        fs::write(project.join("draft.typ"), "edited").unwrap();
        fs::write(project.join("new.typ"), "local").unwrap();
        for folder in ["notes.files", "notes.backups"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        registry.trash(&graph, &user).unwrap();
        assert!(!graph.path.exists());
        assert!(!root.join("notes.files").exists());
        assert!(!root.join("notes.backups").exists());
        assert!(!project.join("modules").exists());
        assert!(!project.join(kastalia_typst::OWNER).exists());
        assert!(!kastalia_typst::state_for(&graph.path).exists());
        for name in ["personal.pdf", "new.typ", "draft.typ"] {
            assert!(project.join(name).is_file(), "{name}");
        }
    }

    #[test]
    fn trash_leaves_generic_folders_beside_a_loose_graph_db() {
        use std::fs;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let user = root.join("user");
        let mut registry = Registry::default();
        let graph = registry.add("Notes", &root.join(DATABASE)).unwrap().clone();
        fs::write(&graph.path, "").unwrap();
        fs::write(root.join("personal.txt"), "personal").unwrap();
        let folders = [root.join("files"), root.join("backups")];
        for folder in &folders {
            fs::create_dir(folder).unwrap();
            fs::write(folder.join("keep"), "personal").unwrap();
        }
        let paths = Registry::data_of(&graph, &user).unwrap();
        assert!(folders.iter().all(|folder| !paths.contains(folder)));
        fs::write(root.join("graph.db.endpoint"), "").unwrap();
        assert_eq!(registry.trash(&graph, &user).unwrap(), folders);
        assert!(!graph.path.exists());
        assert!(!root.join("graph.db.endpoint").exists());
        assert!(root.join("personal.txt").is_file());
        for folder in folders {
            assert!(folder.join("keep").is_file());
        }
    }

    #[test]
    fn trash_leaves_shared_attachments_and_backups() {
        use std::fs;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut registry = Registry::default();
        let graph = registry.add("Notes", &root.join("notes.db")).unwrap().clone();
        let other = registry.add("Other", &root.join("notes.sqlite")).unwrap().clone();
        fs::write(&graph.path, "").unwrap();
        fs::write(&other.path, "").unwrap();
        let folders = [root.join("notes.files"), root.join("notes.backups")];
        for folder in &folders {
            fs::create_dir(folder).unwrap();
            fs::write(folder.join("keep"), "other graph").unwrap();
        }
        let migration = root.join("notes.v1-backup.db.bak");
        fs::write(&migration, "shared").unwrap();
        let shared = registry.trash(&graph, &root.join("user")).unwrap();
        assert_eq!(&shared[..2], &folders);
        assert!(shared.contains(&migration));
        assert!(migration.is_file());
        assert!(!graph.path.exists());
        assert!(other.path.is_file());
        for folder in folders {
            assert!(folder.join("keep").is_file());
        }
    }
}
