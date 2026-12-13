/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// One open graph. Harmos owns the edit history and undo; SQLite receives each accepted change and
// its field-level operations. The workspace blocks on its own Tokio executor so a synchronous UI
// thread can drive it directly.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};

// Third Party Imports
use harmos_runtime::Response;
use harmos_runtime::state::{Focus, Link, Position, PrincipalId, Reversals, Transaction};

// Local Imports
use crate::application::{Runtime, StateManager};
use crate::error::{Error, Result};
use crate::journal;
use kastalia_blobs::{BlobStore, Folder, Memory};
use kastalia_domain::{AttachFile, CreatePage, DetachFile, Edit, File, FileId, Graph, Index, NodeId, Op};
use kastalia_storage::{Cause, Context, Store};

/* === Constants === */

/// The principal every edit of the desktop user is attributed to; undo and redo act on its history.
pub const LOCAL: &str = "local";

/* === Macros === */

/* === Type Aliases === */

/// One followed transaction for the change log: its cause, its edit name, its operations and the
/// principal that made it.
type Logged = (Cause, String, Vec<Op>, String);

/* === Structs === */

pub struct Workspace {
    executor: tokio::runtime::Runtime,
    runtime: Runtime,
    editor: StateManager,
    principal: PrincipalId,

    /// The principal's name, written as the change log's actor.
    actor: String,

    store: Store,
    blobs: Box<dyn BlobStore>,
    index: Index,

    /// The last Harmos entry applied to the served graph and SQLite. Commits, undos and redos are
    /// followed through the history's feed of applied transactions, so the workspace keeps no undo
    /// stack of its own.
    seen: Position,
    revision: u64,

    /// The logged transactions of a write to SQLite that failed. The next write compares the whole
    /// graph and logs these first, so the change log loses nothing.
    pending: Vec<Logged>,

    /// The database file, or `None` in memory.
    path: Option<PathBuf>,

    /// Held while the workspace is open, so one process at a time writes a graph; see [`Workspace::open`].
    _lock: Option<std::fs::File>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Workspace {
    /// Opens the graph database at `path`, creating it when missing. Attached files are kept in the
    /// folder beside it named after it, such as `graph.files` for `graph.db`.
    ///
    /// The workspace is the graph's only writer while it is open: it holds an exclusive lock on
    /// `<database>.lock` beside the database, and a second workspace on the same graph, in this or
    /// another process, gets [`Error::Locked`]. Readers that open the database read-only are not
    /// affected.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_as(path, LOCAL)
    }

    /// Opens the graph like [`Workspace::open`], with edits attributed to `principal`, such as
    /// `agent:indexer`: the change log records it as the actor, and undo and redo act only on its
    /// edits.
    pub fn open_as(path: impl AsRef<Path>, principal: &str) -> Result<Self> {
        let path = path.as_ref();
        Self::open_with_as(path, Box::new(Folder::new(files_folder(path))), principal)
    }

    /// Opens the graph database at `path` with attached files kept in `blobs`, such as a bucket.
    pub fn open_with(path: impl AsRef<Path>, blobs: Box<dyn BlobStore>) -> Result<Self> {
        Self::open_with_as(path, blobs, LOCAL)
    }

    /// Opens the graph database at `path` with attached files in `blobs` and edits attributed to
    /// `principal`.
    pub fn open_with_as(path: impl AsRef<Path>, blobs: Box<dyn BlobStore>, principal: &str) -> Result<Self> {
        let path = path.as_ref();
        let lock = lock(path)?;
        let mut workspace = Self::with(Store::open(path)?, blobs, principal)?;
        workspace.path = Some(path.to_owned());
        workspace._lock = Some(lock);
        Ok(workspace)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::open_in_memory_as(LOCAL)
    }

    /// An empty graph in memory, with edits attributed to `principal`.
    pub fn open_in_memory_as(principal: &str) -> Result<Self> {
        Self::with(Store::open_in_memory()?, Box::new(Memory::default()), principal)
    }

    fn with(store: Store, blobs: Box<dyn BlobStore>, principal: &str) -> Result<Self> {
        let graph = store.graph().clone();
        let index = Index::build(&graph);
        let executor = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("kastalia-harmos").enable_all().build()?;
        let runtime = executor.block_on(Runtime::start(graph, ())).map_err(Error::history)?;
        let actor = principal.to_owned();
        let principal = PrincipalId::new(principal);
        let editor = runtime.state.as_principal(principal.clone());
        let seen = runtime.state.applied();
        Ok(Self {
            executor,
            runtime,
            editor,
            principal,
            actor,
            store,
            blobs,
            index,
            seen,
            revision: 0,
            pending: Vec::new(),
            path: None,
            _lock: None,
        })
    }

    /// The database file, or `None` for a graph in memory.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The principal edits are attributed to, such as `local`.
    pub fn principal(&self) -> &str {
        &self.actor
    }

    /// Counts accepted changes, so views can cache what they derive from the graph.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether the graph Harmos holds equals the one SQLite last stored; a diagnostic for tests, since
    /// it compares the whole graph.
    pub fn is_consistent(&self) -> Result<bool> {
        let same = self.runtime.state.state().blocking_read(|graph| graph == self.store.graph()).map_err(Error::history)?;
        Ok(same.value)
    }

    /// The references and page titles of the graph, for backlinks, tags and lookups.
    pub fn index(&self) -> &Index {
        &self.index
    }

    /// Reads the graph as of the last accepted edit, in place in the Harmos state: nothing is copied.
    /// The read holds the state while `read` runs, so keep it short; an edit cannot be made from
    /// inside it, since edits take the workspace mutably.
    pub fn read<R>(&self, read: impl FnOnce(&Graph) -> R) -> R {
        let mut read = Some(read);
        let mut once = |graph: &Graph| read.take().map(|read| read(graph));
        match self.runtime.state.state().blocking_read(&mut once) {
            Ok(at) => at.value.expect("the read runs once"),
            // Harmos Has Stopped; SQLite's Mirror Holds the Graph as Last Stored.
            Err(_) => once(self.store.graph()).expect("a failed read never ran"),
        }
    }

    /// A fresh, stable node identifier. Edits carry it, so undo and redo keep a node's identity.
    pub fn allocate(&mut self) -> NodeId {
        NodeId::generate()
    }

    /// Applies an edit through the Harmos history and stores the result.
    pub fn apply(&mut self, edit: impl Into<Edit>) -> Result<()> {
        let edit = edit.into();
        // Check Here Too, So a Refusal Reaches the Caller as a Typed Graph Error.
        self.read(|graph| edit.check(graph))?;
        self.editor.blocking_commit_owned(Response::new(edit)).map_err(Error::history)?;
        self.follow()
    }

    /// Applies an edit on behalf of `principal`, such as an agent connected to the app: the change
    /// log records it as the actor, and only that principal's undo takes it back.
    pub fn apply_as(&mut self, principal: &str, edit: impl Into<Edit>) -> Result<()> {
        if principal == self.actor {
            return self.apply(edit);
        }
        let edit = edit.into();
        self.read(|graph| edit.check(graph))?;
        let editor = self.runtime.state.as_principal(PrincipalId::new(principal));
        editor.blocking_commit_owned(Response::new(edit)).map_err(Error::history)?;
        self.follow()
    }

    /// Undoes the latest edit of the workspace's principal; returns whether there was one.
    pub fn undo(&mut self) -> Result<bool> {
        self.undo_as(&self.actor.clone())
    }

    /// Redoes the latest undone edit of the workspace's principal; returns whether there was one.
    pub fn redo(&mut self) -> Result<bool> {
        self.redo_as(&self.actor.clone())
    }

    /// Undoes the latest edit of `principal`, leaving every other principal's edits in place.
    pub fn undo_as(&mut self, principal: &str) -> Result<bool> {
        if !self.reversals_of(principal)?.undoable {
            return Ok(false);
        }
        self.runtime.state.blocking_undo(PrincipalId::new(principal), Focus::all()).map_err(Error::history)?;
        self.follow()?;
        Ok(true)
    }

    /// Redoes the latest undone edit of `principal`.
    pub fn redo_as(&mut self, principal: &str) -> Result<bool> {
        if !self.reversals_of(principal)?.redoable {
            return Ok(false);
        }
        self.runtime.state.blocking_redo(PrincipalId::new(principal), Focus::all()).map_err(Error::history)?;
        self.follow()?;
        Ok(true)
    }

    pub fn reversals(&self) -> Result<Reversals> {
        let at = self.runtime.state.blocking_reversals(self.principal.clone(), Focus::all()).map_err(Error::history)?;
        Ok(at.value)
    }

    /// What `principal` can undo and redo.
    pub fn reversals_of(&self, principal: &str) -> Result<Reversals> {
        let at = self.runtime.state.blocking_reversals(PrincipalId::new(principal), Focus::all()).map_err(Error::history)?;
        Ok(at.value)
    }

    /// The page titled `title`, created with one empty block when missing.
    pub fn page(&mut self, title: &str) -> Result<NodeId> {
        self.page_as(&self.actor.clone(), title)
    }

    /// The page titled `title`, created on behalf of `principal` when missing.
    pub fn page_as(&mut self, principal: &str, title: &str) -> Result<NodeId> {
        self.ensure_page(principal, title, None)
    }

    /// Today's journal page, created when missing. Its ids derive from the graph and the day, so two
    /// devices that each open the day offline create the same page.
    pub fn today(&mut self) -> Result<NodeId> {
        self.journal(journal::today())
    }

    /// The journal page of `date`, created when missing, with ids derived as for [`Workspace::today`].
    pub fn journal(&mut self, date: time::Date) -> Result<NodeId> {
        self.journal_as(&self.actor.clone(), date)
    }

    /// The journal page of `date`, created on behalf of `principal` when missing.
    pub fn journal_as(&mut self, principal: &str, date: time::Date) -> Result<NodeId> {
        let (title, day) = (journal::title(date), journal::key(date));
        let id = self.store.graph_id();
        let (page, block) = (NodeId::derive(id, &format!("journal/{day}")), NodeId::derive(id, &format!("journal/{day}/block")));
        let (existing, free) =
            self.read(|graph| (graph.find_page(&title), graph.require_free(page).is_ok() && graph.require_free(block).is_ok()));
        if let Some(page) = existing {
            return Ok(page);
        }
        if !free {
            return self.ensure_page(principal, &title, Some(day));
        }
        self.apply_as(principal, CreatePage { page, title, journal: Some(day), block })?;
        Ok(page)
    }

    /// Stops the Harmos runtime after its pending work settles.
    pub fn close(self) -> Result<()> {
        self.executor.block_on(self.runtime.stop()).map_err(Error::history)?;
        Ok(())
    }

    fn ensure_page(&mut self, principal: &str, title: &str, journal: Option<u32>) -> Result<NodeId> {
        if let Some(page) = self.read(|graph| graph.find_page(title)) {
            return Ok(page);
        }
        let page = self.allocate();
        let block = self.allocate();
        self.apply_as(
            principal,
            CreatePage {
                page,
                title: title.trim().to_owned(),
                journal,
                block,
            },
        )?;
        Ok(page)
    }

    /// Brings the index and SQLite up to the transactions Harmos applied since the last one seen: the
    /// edit itself for a commit or redo, and the patch Harmos made for an undo. The nodes a transaction
    /// touched are found in SQLite's mirror, which still holds the graph from before it.
    fn follow(&mut self) -> Result<()> {
        let entries = self.runtime.state.blocking_query::<Edit>(self.seen).collect::<Result<Vec<_>, _>>().map_err(Error::history)?;
        let Some(last) = entries.last() else { return Ok(()) };
        self.seen = last.position;
        self.revision += 1;
        let mut logged = std::mem::take(&mut self.pending);
        logged.extend(entries.iter().map(|entry| {
            let (cause, name) = match entry.metadata.link {
                Some(Link::UndoOf(_)) => (Cause::Undo, String::new()),
                Some(Link::RedoOf(_)) => (Cause::Redo, String::new()),
                None => (Cause::Edit, snake(entry.value.name())),
            };
            let actor = entry.metadata.principal.as_ref().map_or_else(|| self.actor.clone(), |principal| principal.as_str().to_owned());
            (cause, name, entry.value.ops(), actor)
        }));
        let touched = (logged.len() == 1).then(|| entries[0].value.touched(self.store.graph()));
        let (index, store) = (&mut self.index, &mut self.store);
        let written = self
            .runtime
            .state
            .state()
            .blocking_read(|graph| match touched {
                Some(touched) => {
                    index.update(graph, touched.iter().copied());
                    let (cause, name, ops, actor) = &logged[0];
                    store.sync_nodes(graph, touched, Context { actor, cause: *cause, edit: name, ops })
                }
                // Several Transactions at Once, or a Store Behind After a Failed Write: Compare Everything.
                None => {
                    *index = Index::build(graph);
                    let ops: Vec<Op> = logged.iter().flat_map(|(_, _, ops, _)| ops.iter().cloned()).collect();
                    let (cause, name, _, actor) = &logged[logged.len() - 1];
                    store.sync(
                        graph,
                        Context {
                            actor,
                            cause: *cause,
                            edit: name,
                            ops: &ops,
                        },
                    )
                }
            })
            .map_err(Error::history)?
            .value;
        // A Failed Write Leaves SQLite Behind; the Next One Catches Up in Full, So Nothing Is Replayed.
        if let Err(error) = written {
            self.pending = logged;
            return Err(error.into());
        }
        Ok(())
    }

    /// Attaches `bytes` to `node` as a file named `name`: the bytes go to the blob store first, then
    /// the file row is committed as one edit, so an undo detaches it and a redo finds the blob again.
    pub fn attach(&mut self, node: NodeId, name: &str, bytes: &[u8]) -> Result<FileId> {
        self.attach_as(&self.actor.clone(), node, name, bytes)
    }

    /// Attaches `bytes` to `node` like [`Workspace::attach`], on behalf of `principal`.
    pub fn attach_as(&mut self, principal: &str, node: NodeId, name: &str, bytes: &[u8]) -> Result<FileId> {
        let hash = self.blobs.put(bytes)?;
        let file = File {
            id: FileId::generate(),
            hash,
            name: name.to_owned(),
            mime: mime(name).to_owned(),
            size: bytes.len() as u64,
        };
        let id = file.id;
        self.apply_as(principal, AttachFile { node, file })?;
        Ok(id)
    }

    /// Attaches the file at `path` to `node`, under its file name.
    pub fn attach_path(&mut self, node: NodeId, path: impl AsRef<Path>) -> Result<FileId> {
        let path = path.as_ref();
        let bytes = std::fs::read(path).map_err(kastalia_blobs::Error::from)?;
        let name = path.file_name().map_or_else(|| "file".to_owned(), |name| name.to_string_lossy().into_owned());
        self.attach(node, &name, &bytes)
    }

    /// Detaches the file from `node`. The blob stays, so an undo brings the file back.
    pub fn detach(&mut self, node: NodeId, file: FileId) -> Result<()> {
        self.apply(DetachFile { node, file })
    }

    /// Deletes the blobs no file or `blob:` reference in block text names, live or on a deleted node,
    /// and returns how many went.
    /// Call it only when no undo history could bring a detached file back, such as on opening.
    pub fn collect_blobs(&self) -> Result<usize> {
        let referenced: std::collections::HashSet<String> = self.read(|graph| {
            graph
                .nodes
                .values()
                .chain(graph.tombstones.values())
                .flat_map(|node| {
                    let files = node.files.iter().map(|file| file.hash.clone());
                    files.chain(kastalia_domain::markup::blob_refs(&node.content).map(str::to_owned))
                })
                .collect()
        });
        let mut removed = 0;
        for hash in self.blobs.list()? {
            if !referenced.contains(&hash) {
                self.blobs.remove(&hash)?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Writes the file's bytes into `folder` under its own name, never over an existing file: a taken
    /// name gets ` (1)`, ` (2)` and so on before its extension. Returns the path written.
    pub fn export(&self, file: &File, folder: &Path) -> Result<PathBuf> {
        let bytes = self.blobs.get(&file.hash)?;
        std::fs::create_dir_all(folder).map_err(kastalia_blobs::Error::from)?;
        let name = safe_name(&file.name);
        let (stem, extension) = match name.rsplit_once('.') {
            Some((stem, extension)) if !stem.is_empty() => (stem.to_owned(), format!(".{extension}")),
            _ => (name.clone(), String::new()),
        };
        for copy in 0_u32.. {
            let candidate = match copy {
                0 => folder.join(&name),
                copy => folder.join(format!("{stem} ({copy}){extension}")),
            };
            // Creating Only a New File Means a Name Taken Meanwhile Is Never Overwritten.
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&candidate) {
                Ok(mut target) => {
                    std::io::Write::write_all(&mut target, &bytes).map_err(kastalia_blobs::Error::from)?;
                    return Ok(candidate);
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(kastalia_blobs::Error::from(error).into()),
            }
        }
        unreachable!("some numbered name is free")
    }

    /// A copy of the file under its own name and extension, for the system's default app: blobs are
    /// named by hash, which no app opens. Copies live in the temporary folder, one folder per blob,
    /// and are reused while they keep the file's size. The copy is not the blob, so an app that
    /// changes it leaves the graph's bytes alone.
    pub fn open_copy(&self, file: &File) -> Result<PathBuf> {
        kastalia_blobs::check(&file.hash)?;
        let folder = std::env::temp_dir().join("kastalia-open").join(&file.hash);
        let path = folder.join(safe_name(&file.name));
        if std::fs::metadata(&path).is_ok_and(|meta| meta.len() == file.size) {
            return Ok(path);
        }
        let bytes = self.blobs.get(&file.hash)?;
        std::fs::create_dir_all(&folder).map_err(kastalia_blobs::Error::from)?;
        std::fs::write(&path, bytes).map_err(kastalia_blobs::Error::from)?;
        Ok(path)
    }

    /// The store that holds attached files' bytes, for viewers that need them or a local file.
    pub fn blobs(&self) -> &dyn BlobStore {
        self.blobs.as_ref()
    }

    /// The store, for reads such as the change log.
    pub fn store(&self) -> &Store {
        &self.store
    }
}

/* === Public Functions === */

/// The folder that holds a graph database's attached files: `files` in a graph folder, or `<name>.files`
/// beside an older or loose database.
pub fn files_folder(database: &Path) -> std::path::PathBuf {
    let stem = database.file_stem().map_or_else(|| "graph".into(), |stem| stem.to_string_lossy());
    let beside = database.with_file_name(format!("{stem}.files"));
    // A `graph.db` Is a Graph Folder's Database, With Its Files in `files`; Older Graphs Keep Theirs Beside It.
    if database.file_name().is_some_and(|name| name == "graph.db") && !beside.exists() {
        return database.with_file_name("files");
    }
    beside
}

/// The media type of a file named `name`, from its extension; unknown kinds are plain bytes.
pub fn mime(name: &str) -> &'static str {
    let extension = name.rsplit_once('.').map(|(_, extension)| extension.to_ascii_lowercase()).unwrap_or_default();
    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "csv" => "text/csv",
        "json" => "application/json",
        "html" | "htm" => "text/html",
        "zip" => "application/zip",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

/* === Private Functions === */

/// Takes the exclusive writer lock beside the database at `path`. The lock is advisory and ends
/// with the process, so a crash never leaves a graph locked.
fn lock(path: &Path) -> Result<std::fs::File> {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".lock");
    let lock_path = path.with_file_name(name);
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&lock_path).map_err(Error::Lock)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(Error::Locked { path: path.to_owned() }),
        Err(std::fs::TryLockError::Error(error)) => Err(Error::Lock(error)),
    }
}

/// A file name safe to create on every platform: no folders, no characters Windows refuses.
fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().trim_end_matches('.').trim();
    match cleaned {
        "" | "." | ".." => "file".to_owned(),
        cleaned => cleaned.to_owned(),
    }
}

/// `InsertBlock` as `insert_block`, the change log's edit name.
fn snake(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (index, c) in name.char_indices() {
        if c.is_uppercase() && index > 0 {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn today_is_created_once() {
        let mut workspace = Workspace::open_in_memory().unwrap();
        let today = workspace.today().unwrap();
        assert_eq!(workspace.today().unwrap(), today);
        let journal = workspace.read(|graph| graph.node(today).unwrap().journal);
        assert_eq!(journal, Some(journal::key(journal::today())));
        workspace.close().unwrap();
    }
}
