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
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

// Third Party Imports
use harmos_runtime::Response;
use harmos_runtime::state::{Focus, Link, Position, PrincipalId, Reversals, Transaction};
use harmos_runtime::storage::StorageLayout;
use harmos_runtime::storage::tools::LayoutStatus;

// Local Imports
use crate::application::{Runtime, StateManager};
use crate::error::{Error, Result};
use crate::journal;
use kastalia_blobs::{BlobStore, Folder, Memory};
use kastalia_domain::markup::normalize;
use kastalia_domain::namespace;
use kastalia_domain::{
    ArrangePages, AttachFile, CreatePage, DetachFile, Edit, File, FileId, Graph, Index, Kind, Metadata, NodeId, Op, PageParent, PageTitle,
    Patch, Query, Rebase, RenamePage, SetProperty, Settled, Slot, Stamp,
};
use kastalia_storage::{Cause, Context, Envelope, Store, decode_op};

/* === Constants === */

/// The principal every edit of the desktop user is attributed to; undo and redo act on its history.
pub const LOCAL: &str = "local";

/// The principal operations from other replicas are committed as, so they never enter anyone's undo.
pub const SYNC: &str = "sync";

/// The principal the graph's own upkeep is committed as, such as giving pages from before page
/// names their own names, so no one's undo takes it back.
pub const UPKEEP: &str = "upkeep";

/// How many times closing asks Harmos to stop before reporting its error.
const STOP_ATTEMPTS: usize = 3;

/// How long a blob no graph row names waits in the blob store's trash before it is deleted for good.
pub const BLOB_TRASH_KEPT: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 60 * 60);

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// What applying a batch of remote operations did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    /// Operations applied to the graph.
    pub applied: usize,

    /// New operations logged without being applied, because a pending local write to the same
    /// field wins or this build does not know them.
    pub skipped: usize,

    /// This replica's own operations, now acknowledged.
    pub acknowledged: usize,

    /// Operations the log already held.
    pub duplicates: usize,
}

/// One followed transaction on its way to SQLite.
#[derive(Clone, Debug)]
struct Logged {
    cause: Cause,

    /// The edit's snake-case name, or empty for an undo or redo.
    edit: String,

    /// The operations to log; none for a remote batch, which is logged with its own ids.
    ops: Vec<Op>,

    /// The principal that made it.
    actor: String,

    /// The nodes whose rows it changed.
    touched: Vec<NodeId>,

    /// Whether its operations leave out which rows changed, as for a rebase.
    whole: bool,
}

/// One field an operation writes, for matching remote writes against pending local ones.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Field {
    Exists(NodeId),
    Place(NodeId),
    Text(NodeId),
    Title(NodeId),
    Fold(NodeId),
    Value(NodeId, String),
    File(NodeId, FileId),
}

pub struct Workspace {
    executor: tokio::runtime::Runtime,
    runtime: Runtime,
    editor: StateManager,
    principal: PrincipalId,

    /// The principal's name, written as the change log's actor.
    actor: String,

    store: Store,
    blobs: Arc<dyn BlobStore>,
    index: Index,

    /// The last Harmos entry applied to the served graph and SQLite. Commits, undos and redos are
    /// followed through the history's feed of applied transactions, so the workspace keeps no undo
    /// stack of its own.
    seen: Position,
    revision: u64,

    /// The transactions of a write to SQLite that failed. The next write writes their nodes too and
    /// logs their operations first, so neither the rows nor the change log lose anything.
    pending: Vec<Logged>,

    /// The envelopes of the remote operations being committed, logged in place of local ids.
    remote: Option<Vec<Envelope>>,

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
        Self::open_with_as(path, Box::new(Folder::open(files_folder(path))?), principal)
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
        // Pages From Before Page Names Take Their Own Names Here, Whoever Opens the Graph. A Graph
        // That Cannot Be Arranged Still Opens; Its Pages Keep Their Whole Titles as Names Until Then.
        let _ = workspace.arrange_namespaces();
        Ok(workspace)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::open_in_memory_as(LOCAL)
    }

    /// An empty graph in memory, with edits attributed to `principal`.
    pub fn open_in_memory_as(principal: &str) -> Result<Self> {
        Self::with(Store::open_in_memory()?, Box::new(Memory::default()), principal)
    }

    fn with(mut store: Store, blobs: Box<dyn BlobStore>, principal: &str) -> Result<Self> {
        // Harmos Holds the Only Copy of the Graph From Here On.
        let graph = store.take_graph();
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
            blobs: Arc::from(blobs),
            index,
            seen,
            revision: 0,
            pending: Vec::new(),
            remote: None,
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
            // Harmos Has Stopped; SQLite Holds the Graph as Last Stored.
            Err(_) => once(&self.store.read_graph().unwrap_or_default()).expect("a failed read never ran"),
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

    /// Applies operations from other replicas, as one transaction of the [`SYNC`] principal, so they
    /// never enter a person's undo. On a replica they are the next page of the sequenced log, in
    /// order and without gaps, and the cursor moves to the last; on a host they are a peer's push,
    /// which the host sequences. Each is logged once, with its own id, clock and sequence number:
    /// this replica's own operations coming back are only acknowledged, and ones the log already
    /// holds are skipped.
    ///
    /// On a replica, a remote write to a field that a pending local operation also writes is
    /// logged but not applied, because the local one is sequenced later and wins on every replica.
    /// A remote move that would put a node under itself because of a pending local move takes that
    /// local move back first, as every other replica will skip it. A host has nothing pending.
    pub fn apply_remote(&mut self, envelopes: &[Envelope]) -> Result<Applied> {
        let device = self.store.device_id();
        let mut outcome = Applied::default();
        let mut acks = Vec::new();
        let mut fresh = Vec::new();
        for envelope in envelopes {
            // This Replica's Own Operations Come Back Sequenced, Including Ones Made Under an Earlier
            // Device Id of This File, Which Wait Unsent.
            if envelope.device == device || self.store.is_unsent(envelope.device, envelope.counter)? {
                acks.extend(envelope.server_seq.map(|seq| (envelope.device, envelope.counter, seq)));
            } else if self.store.contains(envelope.device, envelope.counter)? {
                outcome.duplicates += 1;
            } else {
                fresh.push(envelope.clone());
            }
        }
        outcome.acknowledged = acks.len();
        // Acknowledgements Come First, So This Batch's Own Operations No Longer Count as Pending.
        if !acks.is_empty() {
            self.store.acknowledge(&acks)?;
        }
        // The Cursor Moves Only Once the Batch Is Stored: a Failed Write Pulls the Same Batch Again.
        let cursor = envelopes.iter().filter_map(|envelope| envelope.server_seq).max().filter(|_| !self.store.is_hosting());
        let outcome = match fresh.is_empty() {
            true => outcome,
            false => self.apply_fresh(fresh, cursor.unwrap_or(0), outcome)?,
        };
        if let Some(cursor) = cursor
            && self.store.cursor()? < cursor
        {
            self.store.advance(cursor)?;
        }
        Ok(outcome)
    }

    /// Applies and logs the operations of a remote batch that the log does not hold yet. `cursor` is
    /// where the batch takes a replica's cursor once it is stored.
    fn apply_fresh(&mut self, fresh: Vec<Envelope>, cursor: i64, mut outcome: Applied) -> Result<Applied> {
        let device = self.store.device_id();
        let pending: Vec<(Option<i64>, Op)> = match self.store.is_hosting() {
            true => Vec::new(),
            false => {
                let first = fresh.iter().filter_map(|envelope| envelope.server_seq).min().unwrap_or(i64::MAX);
                self.store
                    .pending_after(self.store.cursor()?.max(cursor).min(first - 1))?
                    .into_iter()
                    .filter(|envelope| envelope.server_seq.is_none() || envelope.device == device)
                    .filter_map(|envelope| decode_op(&envelope.op).map(|op| (envelope.server_seq, op)))
                    .collect()
            }
        };
        let decoded: Vec<Option<Op>> = fresh.iter().map(|envelope| decode_op(&envelope.op)).collect();
        let moves = |op: &Op| matches!(op, Op::Place(_) | Op::Delete(_) | Op::Undelete(_));
        let local_moves = pending.iter().any(|(_, op)| moves(op));
        let local_creates = pending.iter().any(|(_, op)| matches!(op, Op::Create(_)));
        let remote_moves = decoded.iter().flatten().any(moves);
        // Pending Moves, or Pending Creates Beside Remote Moves, Do Not Commute: Replay the Log in Order.
        if local_moves || (local_creates && remote_moves) {
            return self.rebase(fresh, outcome);
        }
        // Otherwise Every Pending Operation Writes One Field, So It Only Has to Win Its Field.
        let mut ops: Vec<Op> = Vec::new();
        for (envelope, op) in fresh.iter().zip(decoded) {
            let Some(op) = op else {
                outcome.skipped += 1;
                continue;
            };
            let loses = |(seq, _): &&(Option<i64>, Op)| seq.is_none_or(|seq| envelope.server_seq.is_none_or(|remote| seq > remote));
            if let Some(written) = field(&op)
                && pending.iter().filter(loses).any(|(_, local)| field(local).as_ref() == Some(&written))
            {
                outcome.skipped += 1;
                continue;
            }
            ops.push(op);
        }
        outcome.applied = ops.len();
        if ops.is_empty() {
            self.store.record(&fresh)?;
            return Ok(outcome);
        }
        self.remote = Some(fresh);
        let editor = self.runtime.state.as_principal(PrincipalId::new(SYNC));
        let committed = editor.blocking_commit_owned(Response::new(Edit::Patch(Patch { ops }))).map_err(Error::history);
        let followed = committed.and_then(|_| self.follow());
        self.remote = None;
        followed?;
        Ok(outcome)
    }

    /// Rebuilds the graph by replaying the whole log with `fresh` in its sequence place and the
    /// pending local operations last, and commits the difference as one [`Rebase`].
    fn rebase(&mut self, fresh: Vec<Envelope>, mut outcome: Applied) -> Result<Applied> {
        let mut log = self.store.replay_order()?;
        log.extend(fresh.iter().cloned());
        log.sort_by_key(|envelope| (envelope.server_seq.is_none(), envelope.server_seq.unwrap_or(0)));
        let mut replayed = Graph::default();
        for op in log.iter().filter_map(|envelope| decode_op(&envelope.op)) {
            op.apply(&mut replayed);
        }
        let nodes = self.read(|graph| {
            let slot = |graph: &Graph, id: NodeId| match (graph.node(id), graph.tombstone(id)) {
                (Some(node), _) => Slot::Live(node.clone()),
                (None, Some(node)) => Slot::Deleted(node.clone()),
                (None, None) => Slot::Absent,
            };
            let ids: std::collections::BTreeSet<NodeId> =
                [graph, &replayed].iter().flat_map(|graph| graph.nodes.keys().chain(graph.tombstones.keys())).copied().collect();
            ids.into_iter()
                .filter_map(|id| {
                    let wanted = slot(&replayed, id);
                    (slot(graph, id) != wanted).then_some(Settled { id, slot: wanted })
                })
                .collect::<Vec<_>>()
        });
        outcome.applied = fresh.len();
        if nodes.is_empty() {
            self.store.record(&fresh)?;
            return Ok(outcome);
        }
        self.remote = Some(fresh);
        let editor = self.runtime.state.as_principal(PrincipalId::new(SYNC));
        let committed = editor.blocking_commit_owned(Response::new(Edit::Rebase(Rebase { nodes }))).map_err(Error::history);
        let followed = committed.and_then(|_| self.follow());
        self.remote = None;
        followed?;
        Ok(outcome)
    }

    /// Records the sequence numbers the host gave this replica's pushed operations, as
    /// `(device, counter, seq)`. Unlike [`Workspace::apply_remote`] it leaves the cursor, because
    /// operations sequenced before them may not have been pulled yet.
    pub fn acknowledge(&mut self, acks: &[(NodeId, i64, i64)]) -> Result<()> {
        Ok(self.store.acknowledge(acks)?)
    }

    /// Makes this graph's own log the sequencer for its peers; see [`Store::start_hosting`].
    pub fn start_hosting(&mut self) -> Result<i64> {
        Ok(self.store.start_hosting()?)
    }

    pub fn stop_hosting(&mut self) -> Result<()> {
        Ok(self.store.stop_hosting()?)
    }

    /// The store, for sync state and the access list, which are not graph content. Every change to
    /// the graph goes through [`Workspace::apply`] or [`Workspace::apply_remote`].
    pub fn store_mut(&mut self) -> &mut Store {
        &mut self.store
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
    ///
    /// Harmos keeps its cleanup after a failed stop, so a second stop resumes it. A graph closed
    /// right after it opens can finalize the storage worker before storage has closed ("storage
    /// cleanup is not ready"); the retry then completes the close.
    /// Whether every edit shown is in SQLite. After a failed write (a full disk, a lost permission)
    /// edits stay in memory and this is `false` until [`Workspace::save_pending`] or a later edit
    /// writes them.
    pub fn is_saved(&self) -> bool {
        self.pending.is_empty()
    }

    /// Writes the edits a failed write left in memory, without waiting for another edit.
    pub fn save_pending(&mut self) -> Result<()> {
        self.follow()
    }

    pub fn close(self) -> Result<()> {
        let mut result = self.executor.block_on(self.runtime.stop());
        for _ in 1..STOP_ATTEMPTS {
            if result.is_ok() {
                break;
            }
            result = self.executor.block_on(self.runtime.stop());
        }
        result.map_err(Error::history)?;
        Ok(())
    }

    /// Renames `page` to `title`, rewriting every reference to it or to the pages under it, and
    /// files it under the page the rest of its title names, creating the pages missing above it
    /// first: `Areas/Notes` names the page `Notes` and moves it, and the pages under it, beneath
    /// `Areas`. A title without a separator takes the page to the top level. Returns the rename.
    pub fn rename_page(&mut self, page: NodeId, title: &str) -> Result<RenamePage> {
        self.rename_page_as(&self.actor.clone(), page, title)
    }

    /// [`Workspace::rename_page`] on behalf of `principal`.
    pub fn rename_page_as(&mut self, principal: &str, page: NodeId, title: &str) -> Result<RenamePage> {
        let mut rename = self.read(|graph| kastalia_domain::rename::rename(graph, page, title))?;
        let title = namespace::canonical(title);
        // Checked Before Pages Are Created Above It, So a Refused Rename Leaves Nothing Behind.
        if self.read(|graph| graph.find_page(&title)).is_some_and(|other| other != page) {
            return Err(Error::Refused(kastalia_domain::Error::TitleTaken(title)));
        }
        for above in namespace::ancestor_titles(&title) {
            if let Some(parent) = self.read(|graph| graph.find_page(&above).filter(|above| graph.is_page_within(*above, page))) {
                return Err(Error::Refused(kastalia_domain::Error::PageCycle { page, parent }));
            }
        }
        let parent = match namespace::parent_title(&title) {
            None => None,
            Some(above) => Some(self.ensure_path(principal, &above)?),
        };
        if parent != self.read(|graph| graph.page_parent(page)) {
            rename.values.push(SetProperty {
                node: page,
                key: namespace::PARENT.to_owned(),
                value: parent.map(namespace::parent_property),
            });
        }
        self.apply_as(principal, rename.clone())?;
        Ok(rename)
    }

    /// Gives every page still named by a whole namespaced title, as graphs from before page names
    /// and imports have them, its own name and files it under the pages its title names, creating
    /// the ones missing: a page named `Projects/Acme` becomes `Acme` under `Projects`. A page filed
    /// under a parent whose title its own does not start with moves along with that parent. Two
    /// pages that would end up with one title keep apart with a number, as `Acme (2)`. Returns how
    /// many pages it changed, as one edit of the [`UPKEEP`] principal, so no undo takes it back; a
    /// replica of a shared graph changes nothing, as its server does it for everyone.
    pub fn arrange_namespaces(&mut self) -> Result<usize> {
        // A Replica Leaves This to the Server, Whose Graph It Mirrors (Its Address Is `remote_server`).
        if self.store.sync_value("remote_server")?.is_some() {
            return Ok(0);
        }
        let graph_id = self.store.graph_id();
        let plan = self.read(|graph| plan_names(graph, graph_id));
        let changed = plan.titles.len().max(plan.parents.len());
        if !plan.create.is_empty() || !plan.titles.is_empty() || !plan.parents.is_empty() {
            self.apply_as(UPKEEP, plan)?;
        }
        Ok(changed)
    }

    /// The page titled `title`, created with the pages missing above it when there is none: each
    /// missing page takes its part of the title as its name and goes under the one before it. Pages
    /// created above another get ids derived from the graph and their title, so two devices that
    /// make the same path create the same pages.
    fn ensure_path(&mut self, principal: &str, title: &str) -> Result<NodeId> {
        if let Some(page) = self.read(|graph| graph.find_page(title)) {
            return Ok(page);
        }
        let parts: Vec<String> = match namespace::parts(title) {
            Some(parts) => parts.into_iter().map(str::to_owned).collect(),
            None => vec![title.trim().to_owned()],
        };
        let graph_id = self.store.graph_id();
        let mut arrange = ArrangePages::default();
        let mut parent: Option<NodeId> = None;
        let mut last = None;
        for count in 1..=parts.len() {
            let path = parts[..count].join(&namespace::SEPARATOR.to_string());
            let page = match self.read(|graph| graph.find_page(&path)) {
                Some(page) if self.read(|graph| graph.node(page).is_some_and(|node| node.journal.is_some())) && count < parts.len() => {
                    return Err(Error::Refused(kastalia_domain::Error::NotNamespaced(page)));
                }
                Some(page) => page,
                None => {
                    let (page, block) = match count == parts.len() {
                        true => (self.allocate(), self.allocate()),
                        false => {
                            let key = normalize(&path);
                            (
                                NodeId::derive(graph_id, &format!("namespace/{key}")),
                                NodeId::derive(graph_id, &format!("namespace/{key}/block")),
                            )
                        }
                    };
                    arrange.create.push(CreatePage {
                        page,
                        title: parts[count - 1].clone(),
                        journal: None,
                        block,
                    });
                    if parent.is_some() {
                        arrange.parents.push(PageParent { page, parent });
                    }
                    page
                }
            };
            parent = Some(page);
            last = Some(page);
        }
        match (arrange.create.len(), arrange.parents.is_empty()) {
            (0, _) => {}
            // A Page With Nothing Above It Is an Ordinary New Page.
            (1, true) => self.apply_as(principal, arrange.create.remove(0))?,
            _ => self.apply_as(principal, arrange)?,
        }
        last.ok_or(Error::Refused(kastalia_domain::Error::EmptyTitle))
    }

    fn ensure_page(&mut self, principal: &str, title: &str, journal: Option<u32>) -> Result<NodeId> {
        if let Some(page) = self.read(|graph| graph.find_page(title)) {
            return Ok(page);
        }
        if journal.is_none() {
            if title.trim().is_empty() {
                return Err(Error::Refused(kastalia_domain::Error::EmptyTitle));
            }
            return self.ensure_path(principal, title);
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
    /// edit itself for a commit or redo, and the patch Harmos made for an undo. Each names the nodes
    /// it changed in the graph it left, so only their rows are written.
    fn follow(&mut self) -> Result<()> {
        let entries = self.runtime.state.blocking_query::<Edit>(self.seen).collect::<Result<Vec<_>, _>>().map_err(Error::history)?;
        // With Nothing New, Writes a Failed Write Left Behind Are Retried on Their Own.
        if entries.is_empty() && self.pending.is_empty() {
            return Ok(());
        }
        if let Some(last) = entries.last() {
            self.seen = last.position;
            self.revision += 1;
        }
        let mut logged = std::mem::take(&mut self.pending);
        let (index, store, remote) = (&mut self.index, &mut self.store, self.remote.as_deref());
        let written = self
            .runtime
            .state
            .state()
            .blocking_read(|graph| {
                logged.extend(entries.iter().map(|entry| {
                    let (cause, edit) = match entry.metadata.link {
                        Some(Link::UndoOf(_)) => (Cause::Undo, String::new()),
                        Some(Link::RedoOf(_)) => (Cause::Redo, String::new()),
                        None => (Cause::Edit, snake(entry.value.name())),
                    };
                    let actor =
                        entry.metadata.principal.as_ref().map_or_else(|| self.actor.clone(), |principal| principal.as_str().to_owned());
                    let whole = matches!(entry.value, Edit::Rebase(_));
                    Logged {
                        cause,
                        edit,
                        ops: entry.value.ops(),
                        actor,
                        touched: entry.value.touched(graph),
                        whole,
                    }
                }));
                let touched: std::collections::BTreeSet<NodeId> = logged.iter().flat_map(|logged| logged.touched.iter().copied()).collect();
                index.update(graph, touched.iter().copied());
                let whole = logged.iter().any(|logged| logged.whole);
                // A Remote Batch Alone Is Logged With Its Own Ids; Beside Earlier Transactions It Is Logged After Them.
                let (local, remote) = match (remote, logged.len()) {
                    (Some(remote), 1) => (&logged[..], Some(remote)),
                    (Some(_), _) => (&logged[..logged.len() - 1], None),
                    (None, _) => (&logged[..], None),
                };
                let ops: Vec<Op> = local.iter().flat_map(|logged| logged.ops.iter().cloned()).collect();
                let last = local.last().expect("a followed write logs at least one transaction");
                store.sync_nodes(
                    graph,
                    touched,
                    Context {
                        actor: &last.actor,
                        cause: last.cause,
                        edit: &last.edit,
                        ops: &ops,
                        remote,
                        whole,
                    },
                )
            })
            .map_err(Error::history)?
            .value;
        if let Err(error) = written {
            // A Remote Batch Is Never Logged as This Device's Own: It Keeps Only Its Nodes, and the
            // Unmoved Cursor Brings It Back to Be Logged With Its Own Ids.
            if self.remote.is_some()
                && let Some(last) = logged.last_mut()
            {
                last.ops.clear();
            }
            self.pending = logged;
            return Err(error.into());
        }
        if logged.len() > 1
            && let Some(remote) = &self.remote
        {
            self.store.record(remote)?;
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

    /// Adds a file block for each file, given as its name and bytes, under `parent`, after its
    /// children, as one undoable edit; returns the new blocks in order. See
    /// [`kastalia_domain::file_block`].
    pub fn add_files(&mut self, parent: NodeId, files: &[(String, Vec<u8>)]) -> Result<Vec<NodeId>> {
        let mut rows = Vec::with_capacity(files.len());
        for (name, bytes) in files {
            rows.push(File {
                id: FileId::generate(),
                hash: self.blobs.put(bytes)?,
                name: name.clone(),
                mime: mime(name).to_owned(),
                size: bytes.len() as u64,
            });
        }
        let edit = self.read(|graph| kastalia_domain::file_block::insert(graph, parent, rows))?;
        let blocks = edit.blocks.iter().map(|new| new.block).collect();
        self.apply(edit)?;
        Ok(blocks)
    }

    /// Adds a file block for each file at `paths` under `parent`, under its file name, like
    /// [`Workspace::add_files`].
    pub fn add_file_paths(&mut self, parent: NodeId, paths: &[impl AsRef<Path>]) -> Result<Vec<NodeId>> {
        let mut files = Vec::with_capacity(paths.len());
        for path in paths {
            let path = path.as_ref();
            let bytes = std::fs::read(path).map_err(kastalia_blobs::Error::from)?;
            let name = path.file_name().map_or_else(|| "file".to_owned(), |name| name.to_string_lossy().into_owned());
            files.push((name, bytes));
        }
        self.add_files(parent, &files)
    }

    /// Detaches the file from `node`. The blob stays, so an undo brings the file back.
    pub fn detach(&mut self, node: NodeId, file: FileId) -> Result<()> {
        self.apply(DetachFile { node, file })
    }

    /// Moves the blobs no file or `blob:` reference in block text names, live or on a deleted node, to
    /// the store's trash, and returns how many went. Blobs named again are brought back from the trash,
    /// and blobs that have waited there for [`BLOB_TRASH_KEPT`] are deleted for good. Only names this
    /// build can read count, so the trash is what keeps a newer build's files safe from an older one.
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
        let held: std::collections::HashSet<String> = self.blobs.list()?.into_iter().collect();
        // A Blob Moved to the Trash That Something Names Again, Such as an Older Build's Graph, Comes Back.
        for hash in referenced.difference(&held) {
            if kastalia_blobs::check(hash).is_ok() {
                self.blobs.restore(hash)?;
            }
        }
        let mut removed = 0;
        for hash in held.difference(&referenced) {
            self.blobs.remove(hash)?;
            removed += 1;
        }
        self.blobs.purge(BLOB_TRASH_KEPT)?;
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

    /// The attached files' store, shared, for reading them off the thread that holds the workspace.
    pub fn blob_store(&self) -> Arc<dyn BlobStore> {
        Arc::clone(&self.blobs)
    }

    /// The Harmos layout of each storage root behind this graph, the database and then its files:
    /// the format and version, whether opening upgraded it, and its fingerprint. Displaying an entry
    /// gives one line for a status command or an About box.
    pub fn storage_status(&self) -> Result<Vec<LayoutStatus>> {
        let graph = self.store.layout()?;
        let files = self.executor.block_on(self.blobs.layout_fingerprint()).map_err(|error| Error::Layout(error.to_string()))?;
        Ok(vec![
            LayoutStatus {
                format: graph.format(),
                outcome: graph.outcome().clone(),
                fingerprint: graph.fingerprint(),
            },
            LayoutStatus {
                format: self.blobs.format(),
                outcome: self.blobs.open_outcome(),
                fingerprint: files,
            },
        ])
    }

    /// The store, for reads such as the change log.
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// When `id` was created and last changed; a page counts its blocks' changes.
    pub fn stamp(&self, id: NodeId) -> Stamp {
        self.store.stamp(id)
    }

    /// The metadata of the live node `id`: identity, label, description, tags, attributes and times.
    pub fn metadata(&self, id: NodeId) -> Option<Metadata> {
        self.read(|graph| graph.node(id).map(|node| self.index().metadata(graph, id, node, self.store.stamp(id))))
    }

    /// The live nodes `query` selects, in its order.
    pub fn query(&self, query: &Query) -> Vec<NodeId> {
        self.read(|graph| self.index.query(graph, query, |id| self.store.stamp(id)))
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
        "flac" => "audio/flac",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/opus",
        "m4a" => "audio/mp4",
        "aac" | "adts" => "audio/aac",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "mkv" => "video/matroska",
        "ogv" => "video/ogg",
        "avi" => "video/x-msvideo",
        "mpeg" | "mpg" => "video/mpeg",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

/* === Private Functions === */

/// The edit [`Workspace::arrange_namespaces`] commits: each page's intended title is its whole name
/// when that name is a namespaced title, or else its parent's intended title and its name; every
/// page then takes the last part as its name and goes under the page the rest names.
fn plan_names(graph: &Graph, graph_id: NodeId) -> ArrangePages {
    let mut arrange = ArrangePages::default();
    let pages: Vec<NodeId> =
        graph.nodes.iter().filter(|(_, node)| node.kind == Kind::Page && node.journal.is_none()).map(|(id, _)| *id).collect();
    if !pages.iter().any(|page| graph.node(*page).is_some_and(|node| namespace::parts(&node.name).is_some())) {
        return arrange;
    }
    let mut intended: HashMap<NodeId, String> = HashMap::new();
    for page in &pages {
        intended_title(graph, *page, &mut intended, &mut HashSet::new());
    }
    // Shallow Titles First, So a Page's Parent Is Placed Before It.
    let mut order: Vec<(usize, String, NodeId)> = pages
        .iter()
        .map(|page| {
            let title = intended[page].clone();
            (namespace::parts(&title).map_or(1, |parts| parts.len()), normalize(&title), *page)
        })
        .collect();
    order.sort();
    // Every Title After the Edit, Journals Included, So No Two Pages End Up With One.
    let mut placed: HashMap<String, NodeId> = graph
        .nodes
        .iter()
        .filter(|(_, node)| node.kind == Kind::Page && node.journal.is_some())
        .map(|(id, node)| (normalize(&node.name), *id))
        .collect();
    let separator = namespace::SEPARATOR.to_string();
    for (_, _, page) in order {
        let title = intended[&page].clone();
        let parts: Vec<String> =
            namespace::parts(&title).map_or_else(|| vec![title.trim().to_owned()], |parts| parts.into_iter().map(str::to_owned).collect());
        let mut parent: Option<NodeId> = None;
        for count in 1..parts.len() {
            let path = parts[..count].join(&separator);
            let key = normalize(&path);
            let above = match placed.get(&key) {
                Some(above) => *above,
                None => {
                    let above = NodeId::derive(graph_id, &format!("namespace/{key}"));
                    let block = NodeId::derive(graph_id, &format!("namespace/{key}/block"));
                    arrange.create.push(CreatePage {
                        page: above,
                        title: parts[count - 1].clone(),
                        journal: None,
                        block,
                    });
                    if parent.is_some() {
                        arrange.parents.push(PageParent { page: above, parent });
                    }
                    placed.insert(key, above);
                    above
                }
            };
            parent = Some(above);
        }
        let own = parts.last().cloned().unwrap_or_default();
        let prefix = parts[..parts.len() - 1].join(&separator);
        let mut name = own.clone();
        let mut copy = 1;
        loop {
            let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}{separator}{name}") };
            match placed.get(&normalize(&path)) {
                Some(other) if *other != page => {
                    copy += 1;
                    name = format!("{own} ({copy})");
                }
                _ => {
                    placed.insert(normalize(&path), page);
                    break;
                }
            }
        }
        if graph.node(page).is_some_and(|node| node.name != name) {
            arrange.titles.push(PageTitle { page, title: name });
        }
        if graph.page_parent(page) != parent {
            arrange.parents.push(PageParent { page, parent });
        }
    }
    arrange
}

/// The title `page` is meant to have; see [`plan_names`]. A cycle of parent links counts as none.
fn intended_title(graph: &Graph, page: NodeId, memo: &mut HashMap<NodeId, String>, visiting: &mut HashSet<NodeId>) -> String {
    if let Some(title) = memo.get(&page) {
        return title.clone();
    }
    let Some(node) = graph.node(page) else { return String::new() };
    visiting.insert(page);
    let parent = graph.page_parent(page).filter(|parent| !visiting.contains(parent));
    let above = parent
        .map(|parent| (intended_title(graph, parent, memo, visiting), graph.node(parent).map(|node| namespace::canonical(&node.name))));
    let name = namespace::canonical(&node.name);
    let starts = |prefix: &str| normalize(&name).starts_with(&format!("{}{}", normalize(prefix), namespace::SEPARATOR));
    let title = match above {
        // A Page From Before Page Names Holds Its Whole Title Already.
        Some((intended, old)) if namespace::parts(&name).is_some() && (starts(&intended) || old.as_deref().is_some_and(starts)) => {
            match old.as_deref().filter(|old| starts(old)) {
                Some(old) => format!("{intended}{}", &name[old.len()..]),
                None => name,
            }
        }
        Some((intended, _)) => format!("{intended}{}{name}", namespace::SEPARATOR),
        None => name,
    };
    visiting.remove(&page);
    memo.insert(page, title.clone());
    title
}

/// The field an operation writes; a create writes none, as ids never collide.
fn field(op: &Op) -> Option<Field> {
    Some(match op {
        Op::Create(_) => return None,
        Op::Delete(op) => Field::Exists(op.node),
        Op::Undelete(op) => Field::Exists(op.node),
        Op::Place(op) => Field::Place(op.node),
        Op::Text(op) => Field::Text(op.node),
        Op::Title(op) => Field::Title(op.node),
        Op::Fold(op) => Field::Fold(op.node),
        Op::Value(op) => Field::Value(op.node, op.key.clone()),
        Op::File(op) => Field::File(op.node, op.file),
    })
}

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
    fn recording_types_follow_the_extension() {
        for (extensions, expected) in [
            ("mp3", "audio/mpeg"),
            ("wav", "audio/wav"),
            ("flac", "audio/flac"),
            ("ogg oga", "audio/ogg"),
            ("opus", "audio/opus"),
            ("m4a", "audio/mp4"),
            ("aac adts", "audio/aac"),
            ("mp4 m4v", "video/mp4"),
            ("mov", "video/quicktime"),
            ("mkv", "video/matroska"),
            ("ogv", "video/ogg"),
            ("avi", "video/x-msvideo"),
            ("mpeg mpg", "video/mpeg"),
            ("webm", "video/webm"),
            ("unknown", "application/octet-stream"),
        ] {
            for extension in extensions.split_whitespace() {
                assert_eq!(mime(&format!("take.1.{}", extension.to_uppercase())), expected, "{extension}");
            }
        }
    }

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
