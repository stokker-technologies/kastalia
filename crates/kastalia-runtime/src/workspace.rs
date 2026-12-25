/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// One open graph. Harmos publishes resolved edits and SQLite keeps their originals and winners.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

// Third Party Imports
use harmos_runtime::Response;
use harmos_runtime::state::{Reversals, Transaction};
use harmos_runtime::storage::StorageLayout;
use harmos_runtime::storage::tools::LayoutStatus;
use tokio::sync::watch;

// Local Imports
use crate::application::Runtime;
use crate::error::{Error, Result};
use crate::journal;
use kastalia_blobs::{BlobStore, Folder, Memory};
use kastalia_domain::markup::normalize;
use kastalia_domain::merge::{Field, Version};
use kastalia_domain::namespace;
use kastalia_domain::plugin;
use kastalia_domain::query;
use kastalia_domain::task::Day;
use kastalia_domain::website;
use kastalia_domain::{
    ArrangePages, AttachFile, CreatePage, DetachFile, Edit, File, FileId, Graph, Index, Kind, Metadata, NodeId, Op, PageParent, PageTitle,
    Query, RenamePage, SetProperty, Stamp, invert,
};
use kastalia_storage::query::{Results as QueryResults, Row as QueryRow};
use kastalia_storage::{Batch, Cause, Context, Envelope, Progress, Save, Store, Writer, store::now};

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

/// Undo plus redo steps per pool: one for the person and one shared by everyone else.
const HISTORY_LIMIT: usize = 1024;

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

    /// Losing, waiting or deferred operations.
    pub skipped: usize,

    /// This replica's own operations, now acknowledged.
    pub acknowledged: usize,

    /// Operations the log already held.
    pub duplicates: usize,
}

/// One personal compensation. The guard names the operation whose effect it can reverse.
#[derive(Clone, Default)]
struct Compensation {
    ops: Vec<Op>,
    guards: BTreeMap<Field, Version>,
    previous: BTreeMap<Field, Version>,
}

struct Step {
    policy: HistoryPolicy,
    principal: String,
    revision: u64,
    change: Compensation,
}

#[derive(Default)]
struct History {
    personal: Stacks,
    external: Stacks,
}

#[derive(Default)]
struct Stacks {
    undo: VecDeque<Step>,
    redo: VecDeque<Step>,
}

/// Where a query runs: the day it counts relative dates from, the time zone, and the page and block
/// it sits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueryScope {
    pub context: query::Context,
    /// The local offset from UTC, in seconds.
    pub offset: i32,
    pub page: Option<NodeId>,
    pub block: Option<NodeId>,
    /// The most rows to return when the query sets no lower limit.
    pub rows: usize,
}

/// Identifies one open workspace without keeping it alive.
pub struct WorkspaceSession {
    token: std::sync::Weak<()>,
    graph: NodeId,
}

impl WorkspaceSession {
    /// Reopening even the same database creates a different session.
    pub fn belongs_to(&self, workspace: &Workspace) -> bool {
        self.token.ptr_eq(&Arc::downgrade(&workspace.session)) && self.graph == workspace.store.graph_id()
    }
}

/// Stage blob writes on a worker for one open graph. No graph changes until commit.
pub struct FileBatch {
    session: WorkspaceSession,
    blobs: Arc<dyn BlobStore>,
    files: BTreeMap<NodeId, Vec<File>>,
}

impl FileBatch {
    pub fn belongs_to(&self, workspace: &Workspace) -> bool {
        self.session.belongs_to(workspace)
    }

    pub fn stage(&mut self, parent: NodeId, name: &str, bytes: &[u8]) -> Result<()> {
        let file = store_bytes(self.blobs.as_ref(), name, bytes)?;
        self.files.entry(parent).or_default().push(file);
        Ok(())
    }

    /// Discard files for parents that changed while the worker ran.
    pub fn retain(&mut self, mut keep: impl FnMut(NodeId) -> bool) {
        self.files.retain(|parent, _| keep(*parent));
    }

    /// Validate each insertion before combining independent parents into one undo step.
    pub fn commit(self, workspace: &mut Workspace) -> Result<()> {
        if !self.belongs_to(workspace) {
            return Err(Error::StaleSession);
        }
        if self.files.is_empty() {
            return Ok(());
        }
        let patch = workspace.read(|graph| -> Result<_> {
            let mut ops = Vec::new();
            for (parent, files) in self.files {
                let edit = Edit::from(kastalia_domain::file_block::insert(graph, parent, files)?);
                edit.check(graph)?;
                ops.extend(edit.ops());
            }
            Ok(kastalia_domain::Patch { ops })
        })?;
        workspace.apply(patch)
    }
}

/// Read-only access to the live settings registers without borrowing the workspace across an await.
pub struct PluginSettings {
    session: WorkspaceSession,
    state: harmos_runtime::state::ManagedState<crate::application::Kastalia>,
}

impl PluginSettings {
    /// Reopening even the same database creates a different session.
    pub fn belongs_to(&self, workspace: &Workspace) -> bool {
        self.session.belongs_to(workspace)
    }

    pub fn graph_id(&self) -> NodeId {
        self.session.graph
    }

    pub async fn values(&self, keys: &[plugin::SettingKey]) -> Result<Vec<Result<Option<String>, kastalia_domain::Error>>> {
        let snapshot = self
            .state
            .read(|graph| keys.iter().map(|key| key.read(graph, self.session.graph).map(|value| value.map(str::to_owned))).collect())
            .await
            .map_err(Error::history)?;
        Ok(snapshot.value)
    }
}

/// The thread that writes an open graph, and the signal it gives after each try.
struct Background {
    writer: Writer,
    tried: watch::Sender<()>,
}

/// Waits for the edits made so far to reach the disk, without holding the workspace.
pub struct Settling(Option<(Progress, watch::Receiver<()>)>);

pub struct Workspace {
    session: Arc<()>,
    executor: tokio::runtime::Runtime,
    runtime: Runtime,

    /// The principal's name, written as the change log's actor.
    actor: String,

    store: Store,
    blobs: Arc<dyn BlobStore>,
    index: Index,

    pub(crate) source_keys: HashSet<String>,
    pub(crate) project_backoff: Arc<std::sync::Mutex<crate::project::Backoff>>,
    revision: u64,
    /// The save a failed write left in memory.
    pending: Option<Save>,
    /// Writes saves off this thread; see [`Workspace::save_in_background`].
    background: Option<Background>,
    history: History,
    // Undo of a later change hands the field back to the previous edit for successive undo.
    restored: BTreeMap<Field, (Version, Version)>,
    conflicts: Vec<Field>,

    /// The database file, or `None` in memory.
    path: Option<PathBuf>,

    /// Held while the workspace is open, so one process at a time writes a graph; see [`Workspace::open`].
    _lock: Option<std::fs::File>,
}

/* === Enums === */

#[derive(Clone, Copy, PartialEq, Eq)]
enum HistoryPolicy {
    Record,
    Setting,
    Skip,
}

/* === Traits === */

/* === Implementations === */

impl History {
    fn stacks(&self, principal: &str) -> &Stacks {
        if principal == LOCAL { &self.personal } else { &self.external }
    }

    fn stacks_mut(&mut self, principal: &str) -> &mut Stacks {
        if principal == LOCAL { &mut self.personal } else { &mut self.external }
    }

    fn guards(&self, field: &Field) -> bool {
        [&self.personal, &self.external]
            .into_iter()
            .any(|stacks| stacks.undo.iter().chain(&stacks.redo).any(|step| step.change.guards.contains_key(field)))
    }
}

impl Settling {
    /// Returns once nothing is on its way to the disk, and whether everything arrived.
    pub async fn wait(self) -> bool {
        let Some((progress, mut tried)) = self.0 else { return true };
        while !progress.is_settled() {
            // The Writer Leaves Only After Its Last Save.
            if tried.changed().await.is_err() {
                break;
            }
        }
        progress.problem().is_none()
    }
}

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
        Self::open_inner(path.as_ref(), blobs, principal, None, None)
    }

    /// Match the registered accounts before namespace edits and blob collection.
    pub fn open_registered(path: &Path, links: &[(&str, &str)]) -> Result<Self> {
        Self::open_inner(path, Box::new(Folder::open(files_folder(path))?), LOCAL, Some(links), None)
    }

    /// Include personal bibliography keys in the one-time reference upgrade and
    /// in imports before the first project pass. Pass None for an unregistered graph.
    pub fn open_with_project(path: &Path, links: Option<&[(&str, &str)]>, user: &Path) -> Result<Self> {
        Self::open_inner(path, Box::new(Folder::open(files_folder(path))?), LOCAL, links, Some(user))
    }

    fn open_inner(
        path: &Path, blobs: Box<dyn BlobStore>, principal: &str, links: Option<&[(&str, &str)]>, user: Option<&Path>,
    ) -> Result<Self> {
        let lock = lock(path)?;
        let (mut store, index) = Store::open_indexed(path)?;
        if let Some(links) = links {
            store.reconcile_links(links)?;
        }
        let mut workspace = Self::with(store, index, blobs, principal)?;
        workspace.path = Some(path.to_owned());
        workspace._lock = Some(lock);
        // Pages From Before Page Names Take Their Own Names Here, Whoever Opens the Graph. A Graph
        // That Cannot Be Arranged Still Opens; Its Pages Keep Their Whole Titles as Names Until Then.
        let _ = workspace.arrange_namespaces();
        // Text From Before Kastalia's Markup Was Plain Typst Is Converted Once, Whoever Opens It. A
        // Graph That Cannot Be Converted Still Opens, and the Next Open Tries Again.
        let _ = workspace.upgrade_markup();
        let _ = workspace.upgrade_files();
        workspace.source_keys = workspace.opening_source_keys(path, user);
        let _ = workspace.upgrade_block_refs();
        Ok(workspace)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::open_in_memory_as(LOCAL)
    }

    /// An empty graph in memory, with edits attributed to `principal`.
    pub fn open_in_memory_as(principal: &str) -> Result<Self> {
        Self::with(Store::open_in_memory()?, Index::default(), Box::new(Memory::default()), principal)
    }

    fn with(mut store: Store, index: Index, blobs: Box<dyn BlobStore>, principal: &str) -> Result<Self> {
        // Harmos Holds the Only Copy of the Graph From Here On.
        let graph = store.take_graph();
        let executor = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("kastalia-harmos").enable_all().build()?;
        let runtime = executor.block_on(Runtime::start(graph, ())).map_err(Error::history)?;
        let actor = principal.to_owned();
        let mut workspace = Self {
            executor,
            runtime,
            actor,
            store,
            session: Arc::new(()),
            blobs: Arc::from(blobs),
            index,
            source_keys: HashSet::new(),
            project_backoff: Arc::default(),
            revision: 0,
            pending: None,
            background: None,
            history: History::default(),
            restored: BTreeMap::new(),
            conflicts: Vec::new(),
            path: None,
            _lock: None,
        };
        workspace.apply_remote(None, &[])?;
        Ok(workspace)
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
        self.apply_as(&self.actor.clone(), edit)
    }

    pub fn apply_as(&mut self, principal: &str, edit: impl Into<Edit>) -> Result<()> {
        self.retry()?;
        let edit = edit.into();
        let owner = NodeId::project(self.store.graph_id());
        self.read(|graph| {
            // A newly joined, empty workspace can adopt an id before the first pull.
            if graph.project != Some(owner) {
                return edit.check(&Graph { project: Some(owner), ..Graph::default() });
            }
            edit.check(graph)
        })?;
        let policy = match principal {
            SYNC | UPKEEP | crate::project::PRINCIPAL => HistoryPolicy::Skip,
            _ => HistoryPolicy::Record,
        };
        self.commit(principal, &snake(edit.name()), &edit.ops(), policy)
    }

    /// Only the host supplies the package and local device. A principal string alone never authorizes a reserved patch.
    pub fn set_own_properties(&mut self, scope: plugin::Scope<'_>, changes: &[plugin::Entry], expected_revision: u64) -> Result<u64> {
        self.retry()?;
        if expected_revision != self.revision {
            return Err(Error::StaleRevision);
        }
        let patch = self.read(|graph| scope.patch(graph, changes))?;
        self.commit(&scope.principal(), "set_own_properties", &patch.ops, HistoryPolicy::Skip)?;
        Ok(self.revision)
    }

    pub fn session(&self) -> WorkspaceSession {
        WorkspaceSession {
            token: Arc::downgrade(&self.session),
            graph: self.store.graph_id(),
        }
    }

    pub fn plugin_settings(&self) -> PluginSettings {
        PluginSettings {
            session: self.session(),
            state: self.runtime.state.state(),
        }
    }

    /// Only the desktop settings editor writes preferences. The guest has read access only.
    pub fn set_plugin_setting(&mut self, key: &plugin::SettingKey, value: Option<String>) -> Result<()> {
        self.retry()?;
        let patch = self.read(|graph| key.patch(graph, self.store.graph_id(), value))?;
        self.commit(LOCAL, "set_plugin_setting", &patch.ops, HistoryPolicy::Setting)
    }

    /// Makes the graph's pages public or private unless they say otherwise, as one undoable step.
    pub fn set_public_by_default(&mut self, public: bool) -> Result<()> {
        self.retry()?;
        let patch = self.read(|graph| website::set_public_by_default(graph, self.store.graph_id(), public))?;
        self.commit(LOCAL, "set_public_by_default", &patch.ops, HistoryPolicy::Setting)
    }

    fn commit(&mut self, principal: &str, name: &str, ops: &[Op], policy: HistoryPolicy) -> Result<()> {
        let inverse = self.local(principal, Cause::Edit, name, ops, &BTreeMap::new(), policy)?;
        if policy != HistoryPolicy::Skip {
            let history = self.history.stacks_mut(principal);
            let mut dropped = Vec::new();
            history.redo.retain(|step| {
                if step.principal != principal {
                    return true;
                }
                dropped.extend(step.change.guards.keys().cloned());
                false
            });
            history.undo.push_back(Step {
                policy,
                principal: principal.into(),
                revision: self.revision,
                change: inverse,
            });
            if history.undo.len() + history.redo.len() > HISTORY_LIMIT {
                let undo = &mut history.undo;
                let redo = &mut history.redo;
                let oldest = if redo.front().is_some_and(|r| r.revision < undo[0].revision) { redo } else { undo };
                dropped.extend(oldest.pop_front().unwrap().change.guards.into_keys());
            }
            self.forget_guards(dropped);
        }
        self.save()
    }

    // An ownership alias exists solely to allow successive reversals of a field.
    fn forget_guards(&mut self, fields: impl IntoIterator<Item = Field>) {
        for field in fields {
            if self.restored.contains_key(&field) && !self.history.guards(&field) {
                self.restored.remove(&field);
            }
        }
    }

    fn owner(&self, field: &Field) -> Option<Version> {
        let version = *self.store.merge().ledger().get(field)?;
        Some(match self.restored.get(field) {
            Some(&(current, prior)) if current == version => prior,
            _ => version,
        })
    }

    /// Only the reconciler enters this path. A caller-supplied principal cannot grant access.
    pub(crate) fn apply_project(&mut self, ops: &[Op]) -> Result<()> {
        self.retry()?;
        self.commit(crate::project::PRINCIPAL, "typst", ops, HistoryPolicy::Skip)?;
        // The Folder's Record of This Edit Is Written Next, So the Edit Must Be on Disk First.
        self.save_pending()
    }

    fn local(
        &mut self, principal: &str, cause: Cause, edit: &str, ops: &[Op], restore: &BTreeMap<Field, Version>, policy: HistoryPolicy,
    ) -> Result<Compensation> {
        if policy == HistoryPolicy::Setting && !self.store.can_edit_project()? {
            return Err(Error::ReadOnly);
        }
        let mut inverse = Compensation::default();
        if policy != HistoryPolicy::Skip {
            inverse.ops = self.read(|graph| invert(ops, graph));
            // The carrier may already hold another device's files by undo time.
            // Its birth belongs to the batch, but only the value belongs to personal history.
            if policy == HistoryPolicy::Setting {
                inverse.ops.retain(|op| matches!(op, Op::Value(_)));
                // A peer's value can arrive before its page and be absent from the projection.
                if matches!(ops.first(), Some(Op::Create(_)))
                    && let [Op::Value(write)] = inverse.ops.as_mut_slice()
                    && let Some(previous) = self.store.merge().value_candidate(write)
                {
                    write.value.clone_from(&previous.value);
                }
            }
            for op in ops {
                let field = Field::target(op);
                if let Some(owner) = self.owner(&field) {
                    inverse.previous.insert(field, owner);
                }
            }
        }
        let context = Context {
            actor: principal,
            cause,
            edit,
            ops,
            remote: None,
            whole: false,
        };
        let batch = self.store.prepare_local(context, now())?;
        let mut versions = BTreeMap::new();
        for (op, v) in ops.iter().zip(&batch.delta.accepted) {
            versions.insert(Field::target(op), *v);
        }
        // An undo can still own a register after its node has been hidden by a peer.
        // Publish the resolved slot in that case so the write reaches the tombstone too.
        // Same-page moves rely on the patch to update both parents, even when history is skipped.
        let direct = batch.direct_patch() && self.read(|graph| graph.project == Some(NodeId::project(self.store.graph_id())));
        let edit = direct.then(|| Edit::Patch(kastalia_domain::Patch { ops: ops.to_vec() }));
        self.publish(batch, edit)?;
        for (field, version) in versions {
            self.restored.remove(&field);
            if policy == HistoryPolicy::Skip || (policy == HistoryPolicy::Setting && !matches!(field, Field::Value(..))) {
                continue;
            }
            let target = restore.get(&field).copied().unwrap_or(version);
            if target != version {
                self.restored.insert(field.clone(), (version, target));
            }
            inverse.guards.insert(field, target);
        }
        Ok(inverse)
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
        self.reverse(principal, Cause::Undo)
    }

    pub fn redo_as(&mut self, principal: &str) -> Result<bool> {
        self.reverse(principal, Cause::Redo)
    }

    /// Fields skipped by the last undo or redo, available to the caller for conflict reporting.
    pub fn conflicts(&self) -> &[Field] {
        &self.conflicts
    }

    fn reverse(&mut self, principal: &str, cause: Cause) -> Result<bool> {
        self.retry()?;
        self.conflicts.clear();
        let undo = cause == Cause::Undo;
        let history = self.history.stacks(principal);
        let from = if undo { &history.undo } else { &history.redo };
        let Some(index) = from.iter().rposition(|s| s.principal == principal) else { return Ok(false) };
        let policy = from[index].policy;
        let mut change = from[index].change.clone();
        for (field, owner) in &change.guards {
            if self.owner(field) != Some(*owner) {
                self.conflicts.push(field.clone());
            }
        }
        change.ops.retain(|op| !self.conflicts.contains(&Field::target(op)));
        // Only inverses of the dedicated host path may touch the reserved preference register.
        if policy != HistoryPolicy::Setting {
            self.read(|graph| graph.check_user_ops(&change.ops))?;
        }
        let next =
            if change.ops.is_empty() { None } else { Some(self.local(principal, cause, "", &change.ops, &change.previous, policy)?) };
        let history = self.history.stacks_mut(principal);
        let (from, to) = if undo { (&mut history.undo, &mut history.redo) } else { (&mut history.redo, &mut history.undo) };
        let removed = from.remove(index).unwrap();
        if let Some(change) = next {
            to.push_back(Step {
                policy,
                principal: removed.principal,
                revision: self.revision,
                change,
            });
        }
        self.forget_guards(removed.change.guards.into_keys());
        self.save()?;
        Ok(true)
    }

    /// Deleted Items includes every hidden descendant, paired with its nearest deletion root.
    pub fn deleted_items(&self) -> BTreeMap<NodeId, NodeId> {
        self.read(|graph| {
            graph
                .tombstones
                .keys()
                .filter(|id| !graph.is_project(**id))
                .filter_map(|&id| self.store.merge().location(id).1.map(|root| (id, root)))
                .collect()
        })
    }

    /// A pull or a push, including duplicate receipts and any deferred operations now due.
    pub fn apply_remote(&mut self, link: Option<i64>, envelopes: &[Envelope]) -> Result<Applied> {
        self.apply_remote_at(link, envelopes, now())
    }

    pub fn apply_remote_at(&mut self, link: Option<i64>, envelopes: &[Envelope], wall_ms: i64) -> Result<Applied> {
        self.apply_remote_with_missing(link, envelopes, wall_ms, &BTreeSet::new())
    }

    /// Validate any unavailable blobs against the writes admitted at this wall time.
    pub fn apply_remote_with_missing(
        &mut self, link: Option<i64>, envelopes: &[Envelope], wall_ms: i64, missing: &BTreeSet<String>,
    ) -> Result<Applied> {
        self.save_pending()?;
        let batch = self.store.prepare_with_missing(link, envelopes, wall_ms, missing)?;
        let winners: std::collections::BTreeSet<_> = batch.delta.fields.values().flatten().collect();
        let applied = batch.delta.accepted.iter().filter(|v| winners.contains(v)).count();
        let result = Applied {
            applied,
            skipped: (batch.originals.len() + batch.deferred.len()).saturating_sub(applied),
            acknowledged: batch.acknowledged,
            duplicates: batch.duplicates,
        };
        if !envelopes.is_empty() || !batch.originals.is_empty() {
            self.publish(batch, None)?;
            self.save()?;
        }
        Ok(result)
    }

    fn publish(&mut self, batch: Batch, direct: Option<Edit>) -> Result<()> {
        if !batch.ids.is_empty() {
            let edit = direct.unwrap_or_else(|| {
                let mut publish = self.store.merge().publish(&batch.ids);
                publish.project = Some(NodeId::project(self.store.graph_id()));
                Edit::Publish(publish)
            });
            // Attribution lives in the originals. An unscoped commit keeps Harmos from
            // retaining a second, unbounded personal undo list for these resolved edits.
            if let Err(error) = self.runtime.state.blocking_commit_owned(Response::new(edit)) {
                self.save_pending()?;
                self.store.reload_merge()?;
                return Err(Error::history(error));
            }
            self.revision += 1;
        }
        let (index, store) = (&mut self.index, &self.store);
        let mut batch = Some(batch);
        let mut detach = |graph: &Graph| {
            let batch = batch.take().expect("the read runs once");
            index.update(graph, batch.ids.iter().copied());
            store.detach(graph, batch)
        };
        let save = self.runtime.state.state().blocking_read(&mut detach).map_err(Error::history)?.value;
        self.pending = Some(save);
        Ok(())
    }

    /// Records the sequence numbers the host gave this replica's pushed operations, as
    /// `(device, counter, seq)`. Unlike [`Workspace::apply_remote`] it leaves the cursor, because
    /// operations sequenced before them may not have been pulled yet.
    pub fn acknowledge(&mut self, link: i64, acks: &[(NodeId, i64, i64)]) -> Result<()> {
        self.save_pending()?;
        Ok(self.store.acknowledge(link, acks)?)
    }

    /// Makes this graph's own log the sequencer for its peers; see [`Store::start_hosting`].
    pub fn start_hosting(&mut self) -> Result<i64> {
        self.save_pending()?;
        Ok(self.store.start_hosting()?)
    }

    pub fn stop_hosting(&mut self) -> Result<()> {
        self.save_pending()?;
        Ok(self.store.stop_hosting()?)
    }

    /// The store, for sync state and the access list, which are not graph content. Every change to
    /// the graph goes through [`Workspace::apply`] or [`Workspace::apply_remote`].
    pub fn store_mut(&mut self) -> &mut Store {
        // A Failed Save Stays in Memory and Is Reported by Its Own Path.
        let _ = self.save_pending();
        &mut self.store
    }

    pub fn reversals(&self) -> Result<Reversals> {
        self.reversals_of(&self.actor)
    }

    pub fn reversals_of(&self, principal: &str) -> Result<Reversals> {
        let history = self.history.stacks(principal);
        Ok(Reversals {
            undoable: history.undo.iter().any(|step| step.principal == principal),
            redoable: history.redo.iter().any(|step| step.principal == principal),
        })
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
        let (existing, free) = self.read(|graph| {
            (
                graph.nodes.iter().find_map(|(&id, node)| (node.journal == Some(day)).then_some(id)).or_else(|| graph.find_page(&title)),
                graph.require_free(page).is_ok() && graph.require_free(block).is_ok(),
            )
        });
        if let Some(page) = existing {
            return Ok(page);
        }
        if !free {
            return self.ensure_page(principal, &title, Some(day));
        }
        self.apply_as(principal, CreatePage { page, title, journal: Some(day), block })?;
        Ok(page)
    }

    /// Writes edits on a thread of their own from now on, so an edit returns once it is in memory and
    /// never waits for the disk. Whoever needs them on disk waits with [`Workspace::settling`], off
    /// this thread, or with [`Workspace::save_pending`]. Reads of the database, such as queries, see
    /// an edit once it is written. A graph in memory stays as it is.
    pub fn save_in_background(&mut self) -> Result<()> {
        self.save_pending()?;
        let Some(path) = self.path.as_ref().filter(|_| self.background.is_none()) else { return Ok(()) };
        let (tried, _) = watch::channel(());
        let wake = tried.clone();
        let writer = Writer::start(path, move || {
            wake.send_replace(());
        })?;
        self.background = Some(Background { writer, tried });
        Ok(())
    }

    /// Wakes after each try to write an edit in the background; `None` when edits are written at once.
    pub fn saves(&self) -> Option<watch::Receiver<()>> {
        self.background.as_ref().map(|background| background.tried.subscribe())
    }

    /// Takes in what the background writes found, such as when each page last changed.
    pub fn collect_saved(&mut self) {
        let written = self.background.as_ref().map(|background| background.writer.take_written()).unwrap_or_default();
        for written in written {
            self.store.settle(written);
        }
    }

    /// Whether the last write went through. After a failed one (a full disk, a lost permission)
    /// edits stay in memory and this is `false` until [`Workspace::save_pending`], a later edit, or
    /// the background writer's own next try writes them.
    pub fn is_saved(&self) -> bool {
        self.pending.is_none() && self.save_problem().is_none()
    }

    /// Why the background writer's last try failed.
    pub fn save_problem(&self) -> Option<String> {
        self.background.as_ref()?.writer.progress().problem()
    }

    /// Whether no edit is on its way to the disk, so the database holds all it is going to.
    pub fn is_settled(&self) -> bool {
        self.background.as_ref().is_none_or(|background| background.writer.progress().is_settled())
    }

    /// Waits for the edits made so far to reach the disk, from another thread or task.
    pub fn settling(&self) -> Settling {
        Settling(self.background.as_ref().map(|background| (background.writer.progress().clone(), background.tried.subscribe())))
    }

    /// Blocks until every edit is in SQLite, trying a failed write again.
    pub fn save_pending(&mut self) -> Result<()> {
        if let Some(save) = &self.pending {
            self.store.write(save)?;
            self.pending = None;
        }
        if let Some(background) = &self.background {
            background.writer.wait()?;
        }
        self.collect_saved();
        Ok(())
    }

    /// Before an edit, writes what a failed write left. The background writer tries by itself.
    fn retry(&mut self) -> Result<()> {
        if self.background.is_some() { Ok(()) } else { self.save_pending() }
    }

    /// Writes the edit just published, or hands it to the background writer.
    fn save(&mut self) -> Result<()> {
        let Some(background) = &self.background else { return self.save_pending() };
        if let Some(save) = self.pending.take() {
            self.store.accept(&save);
            background.writer.push(save);
        }
        Ok(())
    }

    /// Stops the Harmos runtime after its pending work settles.
    ///
    /// Harmos keeps its cleanup after a failed stop, so a second stop resumes it. A graph closed
    /// right after it opens can finalize the storage worker before storage has closed ("storage
    /// cleanup is not ready"); the retry then completes the close.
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
        if self.read(|graph| graph.find_titled(&title)).is_some_and(|other| other != page) {
            return Err(Error::Refused(kastalia_domain::Error::TitleTaken(title)));
        }
        for above in namespace::ancestor_titles(&title) {
            if let Some(parent) = self.read(|graph| graph.find_titled(&above).filter(|above| graph.is_page_within(*above, page))) {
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

    /// Turns `block` into a page: the page its text names, created when no page has the title (with
    /// the pages above a namespaced title), takes the block's children, and the block becomes a link
    /// to it. Returns the page. Creating pages above a new namespaced title is its own undo step.
    pub fn block_to_page(&mut self, block: NodeId) -> Result<NodeId> {
        let principal = self.actor.clone();
        let title = self
            .read(|graph| kastalia_domain::restructure::title_of(graph, block))
            .ok_or(Error::Refused(kastalia_domain::Error::EmptyTitle))?;
        let mut target = self.read(|graph| graph.find_page(&title));
        if target.is_none() && namespace::parts(&title).is_some() {
            target = Some(self.ensure_path(&principal, &title)?);
        }
        let (page, empty) = (self.allocate(), self.allocate());
        let (patch, page) = self.read(|graph| kastalia_domain::restructure::block_to_page(graph, block, &title, target, page, empty))?;
        self.apply_as(&principal, patch)?;
        Ok(page)
    }

    /// Merges page `from` into page `into`: its blocks move to the end of `into`, its title becomes an
    /// alias of `into` so links to it still arrive, and `from` is deleted, all as one undoable step.
    pub fn merge_pages(&mut self, from: NodeId, into: NodeId) -> Result<()> {
        let patch = self.read(|graph| kastalia_domain::restructure::merge_pages(graph, from, into))?;
        self.apply(patch)
    }

    /// Gives every page still named by a whole namespaced title, as graphs from before page names
    /// and imports have them, its own name and files it under the pages its title names, creating
    /// the ones missing: a page named `Projects/Acme` becomes `Acme` under `Projects`. A page filed
    /// under a parent whose title its own does not start with moves along with that parent. Two
    /// pages that would end up with one title keep apart with a number, as `Acme (2)`. Returns how
    /// many pages it changed, as one edit of the [`UPKEEP`] principal, so no undo takes it back; a
    /// replica of a shared graph changes nothing, as its server does it for everyone.
    pub fn arrange_namespaces(&mut self) -> Result<usize> {
        if self.store.has_links()? {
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

    /// Converts a graph written before Kastalia's markup was plain Typst, once: tags such as
    /// `#[[Big Plan]]` become `#tag("Big Plan")` and template placeholders such as `<% today %>`
    /// become `#today` (see [`kastalia_domain::markup::from_legacy`]). A backup of the graph's file
    /// is taken first, and the change is one edit of the [`UPKEEP`] principal, so no undo takes it
    /// back. Returns how many blocks changed.
    pub fn upgrade_markup(&mut self) -> Result<usize> {
        if !self.store.legacy_markup()? {
            return Ok(0);
        }
        let mut changed = 0;
        if let Some(edit) = self.read(kastalia_domain::tag::to_typst) {
            if let Some(path) = &self.path {
                kastalia_storage::backup::take(path, &kastalia_storage::backup::folder_for(path))?;
            }
            changed = edit.blocks.len();
            self.apply_as(UPKEEP, edit)?;
        }
        self.store.mark_markup_current()?;
        Ok(changed)
    }

    /// Converts a graph whose files are blocks of their own or rows beside a block's text, as
    /// Kastalia kept them before files were inline, once: each is written in its block's text (see
    /// [`kastalia_domain::file_block`]). The bytes stay where they are. A backup of the graph's file
    /// is taken first, and the change is one edit of the [`UPKEEP`] principal, so no undo takes it
    /// back. Returns whether anything changed.
    pub fn upgrade_files(&mut self) -> Result<bool> {
        if !self.store.legacy_files()? {
            return Ok(false);
        }
        let edit = self.read(kastalia_domain::file_block::inline_all);
        let changed = edit.is_some();
        if let Some(edit) = edit {
            if let Some(path) = &self.path {
                kastalia_storage::backup::take(path, &kastalia_storage::backup::folder_for(path))?;
            }
            self.apply_as(UPKEEP, edit)?;
        }
        self.store.mark_files_current()?;
        Ok(changed)
    }

    /// Writes the files `block` still holds beside its text into it, before the text is edited: rows
    /// the graph service attached, or a file block another device wrote before it was updated. It is
    /// an edit of the [`UPKEEP`] principal, so an undo goes straight to what the person did.
    pub fn inline_files(&mut self, block: NodeId) -> Result<()> {
        let ops = self.read(|graph| graph.node(block).and_then(|node| kastalia_domain::file_block::inline(block, node)));
        match ops {
            Some(ops) => self.apply_as(UPKEEP, kastalia_domain::Patch { ops }),
            None => Ok(()),
        }
    }

    /// Converts a graph whose blocks reference each other by id, `((id))`, as Kastalia wrote them
    /// before block labels, once: each referenced block gets a label and references become
    /// `@label` and `#embed(<label>)` (see [`kastalia_domain::label::to_labels`]). A backup of the
    /// graph's file is taken first, and the change is one edit of the [`UPKEEP`] principal, so no
    /// undo takes it back. Returns how many nodes changed.
    pub fn upgrade_block_refs(&mut self) -> Result<usize> {
        if !self.store.legacy_block_refs()? {
            return Ok(0);
        }
        let mut changed = 0;
        let edit = {
            let index = &self.index;
            self.read(|graph| kastalia_domain::label::to_labels(graph, index, true, |name| self.source_keys.contains(name)))
        };
        if let Some(edit) = edit {
            if let Some(path) = &self.path {
                kastalia_storage::backup::take(path, &kastalia_storage::backup::folder_for(path))?;
            }
            changed = edit.labels.len() + edit.blocks.len();
            self.apply_as(UPKEEP, edit)?;
        }
        self.store.mark_block_refs_current()?;
        Ok(changed)
    }

    /// Converts blocks that reference others by id, as an import writes them, to reference them by
    /// label, as one undoable edit; see [`Workspace::upgrade_block_refs`].
    pub fn label_references(&mut self) -> Result<usize> {
        let edit = {
            let index = &self.index;
            self.read(|graph| kastalia_domain::label::to_labels(graph, index, false, |name| self.source_keys.contains(name)))
        };
        let Some(edit) = edit else { return Ok(0) };
        let changed = edit.labels.len() + edit.blocks.len();
        self.apply(edit)?;
        Ok(changed)
    }

    /// Gives `block` a label when it has none, made from its words, and returns its label: what a
    /// reference to it writes. The label is its own undoable edit.
    pub fn ensure_label(&mut self, block: NodeId) -> Result<String> {
        let found = {
            let index = &self.index;
            self.read(|graph| kastalia_domain::label::ensure(graph, index, block, |name| self.source_keys.contains(name)))
        };
        let Some((name, edit)) = found else { return Err(Error::Refused(kastalia_domain::Error::NotABlock(block))) };
        if let Some(edit) = edit {
            self.apply(edit)?;
        }
        Ok(name)
    }

    /// Renames `block`'s label to `name`, rewriting every reference to it, as one undoable edit.
    pub fn rename_label(&mut self, block: NodeId, name: &str) -> Result<()> {
        if self.source_keys.contains(name.trim()) {
            return Err(Error::Refused(kastalia_domain::Error::InvalidLabel(name.to_owned())));
        }
        let edit = {
            let index = &self.index;
            self.read(|graph| kastalia_domain::label::rename(graph, index, block, name))
        };
        match edit {
            Some(edit) => self.apply(edit).map(|_| ()),
            None => Err(Error::Refused(kastalia_domain::Error::InvalidLabel(name.to_owned()))),
        }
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
            let page = match self.read(|graph| graph.find_titled(&path)) {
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
                    let (page, block) = if self.read(|graph| graph.tombstone(page).is_some() || graph.tombstone(block).is_some()) {
                        (self.allocate(), self.allocate())
                    } else {
                        (page, block)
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

    /// Attaches `bytes` to `node` as a file named `name`: the bytes go to the blob store first, then
    /// the file row is committed as one edit, so an undo detaches it and a redo finds the blob again.
    pub fn attach(&mut self, node: NodeId, name: &str, bytes: &[u8]) -> Result<FileId> {
        self.attach_as(&self.actor.clone(), node, name, bytes)
    }

    /// Attaches `bytes` to `node` like [`Workspace::attach`], on behalf of `principal`.
    pub fn attach_as(&mut self, principal: &str, node: NodeId, name: &str, bytes: &[u8]) -> Result<FileId> {
        let file = store_bytes(self.blobs.as_ref(), name, bytes)?;
        self.attach_stored_as(principal, node, file)
    }

    fn attach_stored_as(&mut self, principal: &str, node: NodeId, file: File) -> Result<FileId> {
        let id = file.id;
        self.apply_as(principal, AttachFile { node, file })?;
        Ok(id)
    }

    /// Adds `bytes` to `node` as a file named `name`, on behalf of `principal`, as one edit: at the end
    /// of a block's text, or as a row of a page or a block whose text takes no files. Returns the id
    /// [`kastalia_domain::file_block::files`] lists it under.
    pub fn add_file_as(&mut self, principal: &str, node: NodeId, name: &str, bytes: &[u8]) -> Result<FileId> {
        let file = store_bytes(self.blobs.as_ref(), name, bytes)?;
        self.add_stored_as(principal, node, file)
    }

    /// Like [`Workspace::add_file_as`], for a file whose bytes are in the store already.
    pub fn add_stored_as(&mut self, principal: &str, node: NodeId, file: File) -> Result<FileId> {
        use kastalia_domain::file_block;

        let writable = self.read(|graph| !graph.is_project(node) && graph.node(node).is_some_and(|node| node.kind == Kind::Block));
        if !writable {
            return self.attach_stored_as(principal, node, file);
        }
        self.inline_files(node)?;
        let hash = file.hash.clone();
        let written = self.read(|graph| graph.node(node).and_then(|node| file_block::append(&node.content, vec![file.clone()])));
        let Some(content) = written else {
            return self.attach_stored_as(principal, node, file);
        };
        self.apply_as(principal, kastalia_domain::EditBlock { block: node, content })?;
        let written = self.read(|graph| graph.node(node).and_then(|node| file_block::find(node, &hash)));
        Ok(written.map(|held| held.file.id).unwrap_or_default())
    }

    /// Attaches the file at `path` to `node`, under its file name.
    pub fn attach_path(&mut self, node: NodeId, path: impl AsRef<Path>) -> Result<FileId> {
        let file = store_path(self.blobs.as_ref(), path.as_ref())?;
        self.attach_stored_as(&self.actor.clone(), node, file)
    }

    /// Adds a file block for each file, given as its name and bytes, under `parent`, after its
    /// children, as one undoable edit; returns the new blocks in order. See
    /// [`kastalia_domain::file_block`].
    pub fn add_files(&mut self, parent: NodeId, files: &[(String, Vec<u8>)]) -> Result<Vec<NodeId>> {
        let rows = self.store_files(files)?;
        self.add_stored(parent, rows)
    }

    /// Like [`Workspace::add_files`], for files whose bytes are in the store already, such as ones a
    /// worker put there with [`store_path`].
    pub fn add_stored(&mut self, parent: NodeId, rows: Vec<File>) -> Result<Vec<NodeId>> {
        let edit = self.read(|graph| kastalia_domain::file_block::insert(graph, parent, rows))?;
        let blocks = edit.blocks.iter().map(|new| new.block).collect();
        self.apply(edit)?;
        Ok(blocks)
    }

    /// Puts `files` in `block`, as one undoable edit: into its text at byte `at`, or at its end, and
    /// returns the byte after them. A block whose text takes no files, such as code, gets a file
    /// block for each beside it instead (see [`kastalia_domain::file_block::place`]), which is `None`.
    pub fn place_files(&mut self, block: NodeId, at: Option<usize>, files: &[(String, Vec<u8>)]) -> Result<Option<usize>> {
        let files = self.store_files(files)?;
        self.place_stored(block, at, files)
    }

    /// Like [`Workspace::place_files`], for files whose bytes are in the store already, such as ones a
    /// worker put there with [`store_path_unconfirmed`].
    pub fn place_stored(&mut self, block: NodeId, at: Option<usize>, files: Vec<File>) -> Result<Option<usize>> {
        use kastalia_domain::file_block;

        self.inline_files(block)?;
        let written = self.read(|graph| {
            let node = graph.node(block).filter(|node| node.kind == Kind::Block)?;
            at.and_then(|at| file_block::insert_at(&node.content, at, files.clone()))
                .or_else(|| file_block::append(&node.content, files.clone()).map(|text| (text.clone(), text.len())))
        });
        match written {
            Some((content, end)) => {
                self.apply(kastalia_domain::EditBlock { block, content })?;
                Ok(Some(end))
            }
            None => {
                let edit = self.read(|graph| file_block::place(graph, block, files))?;
                self.apply(edit)?;
                Ok(None)
            }
        }
    }

    pub fn file_batch(&self) -> FileBatch {
        FileBatch {
            session: self.session(),
            blobs: self.blob_store(),
            files: BTreeMap::new(),
        }
    }

    /// Puts the bytes of `files` in the blob store and returns their rows, named as given.
    fn store_files(&self, files: &[(String, Vec<u8>)]) -> Result<Vec<File>> {
        files.iter().map(|(name, bytes)| store_bytes(self.blobs.as_ref(), name, bytes)).collect()
    }

    /// Adds a file block for each file at `paths` under `parent`, under its file name, like
    /// [`Workspace::add_files`].
    pub fn add_file_paths(&mut self, parent: NodeId, paths: &[impl AsRef<Path>]) -> Result<Vec<NodeId>> {
        let rows = paths.iter().map(|path| store_path(self.blobs.as_ref(), path.as_ref())).collect::<Result<_>>()?;
        self.add_stored(parent, rows)
    }

    /// Detaches the file from `node`. The blob stays, so an undo brings the file back.
    pub fn detach(&mut self, node: NodeId, file: FileId) -> Result<()> {
        self.apply(DetachFile { node, file })
    }

    /// Moves blobs absent from live and hidden nodes, deferred writes and any required relay history to
    /// the store's trash, and returns how many went. Blobs named again are brought back from the trash,
    /// and blobs that have waited there for [`BLOB_TRASH_KEPT`] are deleted for good. Only names this
    /// build can read count, so the trash is what keeps a newer build's files safe from an older one.
    /// Call it only when no undo history could bring a detached file back, such as on opening.
    pub fn collect_blobs(&self) -> Result<usize> {
        let mut referenced: std::collections::HashSet<String> = self.read(|graph| {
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
        // Include bytes in the trash of an earlier version before purging it.
        referenced.extend(self.store.retained_blobs()?);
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

    /// Deletes for good the bytes of the files no live page uses ([`kastalia_domain::file_block::unused`]),
    /// emptying the blob trash with them, and returns how many files went. Undoing the delete of a block
    /// that held one brings the block back with a missing file.
    pub fn purge_unused(&self) -> Result<usize> {
        let unused = self.read(kastalia_domain::file_block::unused);
        for entry in &unused {
            self.blobs.remove(&entry.file.hash)?;
        }
        self.blobs.purge(std::time::Duration::ZERO)?;
        Ok(unused.len())
    }

    /// Writes the file into `folder`; see [`export_file`].
    pub fn export(&self, file: &File, folder: &Path) -> Result<PathBuf> {
        export_file(self.blobs.as_ref(), file, folder)
    }

    /// A copy of the file for the system's default app; see [`open_copy`].
    pub fn open_copy(&self, file: &File) -> Result<PathBuf> {
        open_copy(self.blobs.as_ref(), file)
    }

    /// Reads an attachment through the configured blob store without creating a temporary copy.
    pub fn file_bytes(&self, file: &File) -> Result<Vec<u8>> {
        Ok(self.blobs.get(&file.hash)?)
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
        self.read(|graph| {
            graph.node(id).filter(|_| !graph.is_project(id)).map(|node| self.index().metadata(graph, id, node, self.store.stamp(id)))
        })
    }

    /// The live nodes `query` selects, in its order.
    pub fn query(&self, query: &Query) -> Vec<NodeId> {
        self.read(|graph| self.index.query(graph, query, |id| self.store.stamp(id)))
    }

    /// Runs a statement of the query language over the stored graph, as of the last saved edit.
    ///
    /// `[[page]]` matches the page by its title or an alias, and links to any of its names. Results
    /// a query does not sort come grouped by page in outline order, as the pages show them.
    pub fn run_query(&self, statement: &query::Statement, scope: QueryScope) -> Result<QueryResults> {
        self.read(|graph| run_query(&self.store, graph, statement, scope))
    }

    /// Every property key a live node has, for checking and completing queries.
    pub fn property_keys(&self) -> Result<Vec<String>> {
        Ok(self.store.property_keys()?)
    }
}

impl QueryScope {
    /// A query run now, here: today in the local time zone, on no page.
    pub fn now() -> Self {
        let offset = kastalia_storage::query::local_offset();
        let local = time::OffsetDateTime::now_utc().to_offset(time::UtcOffset::from_whole_seconds(offset).unwrap_or(time::UtcOffset::UTC));
        let today = Day {
            year: local.year(),
            month: u32::from(u8::from(local.month())),
            day: u32::from(local.day()),
        };
        Self {
            context: query::Context::new(today),
            offset,
            page: None,
            block: None,
            rows: kastalia_storage::query::MAX_ROWS,
        }
    }
}

/* === Public Functions === */

/// Runs a statement of the query language over `store`, with `graph` naming pages: `[[page]]`
/// matches the page by its title or an alias, and links to any of its names. Results a query does
/// not sort come grouped by page in outline order, as the pages show them.
pub fn run_query(store: &Store, graph: &Graph, statement: &query::Statement, scope: QueryScope) -> Result<QueryResults> {
    let resolve = |title: &str| {
        let page = graph.find_page(title)?;
        let node = graph.node(page)?;
        let mut names = vec![normalize(&graph.page_title(page)), normalize(title)];
        names.extend(kastalia_domain::alias::aliases(node).iter().map(|alias| normalize(alias)));
        names.sort();
        names.dedup();
        Some((page, names))
    };
    let scope = kastalia_storage::query::Scope {
        context: scope.context,
        offset: scope.offset,
        page: scope.page,
        block: scope.block,
        resolve: Some(&resolve),
        rows: scope.rows,
    };
    let mut results = store.query(statement, &scope)?;
    if statement.sort.is_empty() {
        outline_order(graph, &mut results.rows, statement.group.is_some());
    }
    Ok(results)
}

/// Puts rows that share a page in the order the page shows them, keeping the pages, and any groups,
/// in the order they came.
fn outline_order(graph: &Graph, rows: &mut [QueryRow], grouped: bool) {
    let position = |id: NodeId| {
        let mut path = Vec::new();
        let mut at = id;
        while let Some(node) = graph.node(at) {
            let Some(parent) = node.parent else { break };
            let siblings = graph.node(parent).map(|parent| parent.children.as_slice()).unwrap_or_default();
            path.push(siblings.iter().position(|sibling| *sibling == at).unwrap_or(usize::MAX));
            at = parent;
        }
        path.reverse();
        path
    };
    let mut start = 0;
    while start < rows.len() {
        let same = |row: &QueryRow| row.page == rows[start].page && (!grouped || row.group == rows[start].group);
        let end = start + rows[start..].iter().take_while(|row| same(row)).count();
        rows[start..end].sort_by_cached_key(|row| position(row.id));
        start = end;
    }
}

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
    kastalia_domain::mime(name)
}

/// Puts `bytes` in `blobs` and returns their row, named `name`.
pub fn store_bytes(blobs: &dyn BlobStore, name: &str, bytes: &[u8]) -> Result<File> {
    Ok(File {
        id: FileId::generate(),
        hash: blobs.put(bytes)?,
        name: name.to_owned(),
        mime: mime(name).to_owned(),
        size: bytes.len() as u64,
    })
}

/// Copies the file at `path` into `blobs` and returns its row, under its file name, once the disk holds it.
pub fn store_path(blobs: &dyn BlobStore, path: &Path) -> Result<File> {
    let file = store_path_unconfirmed(blobs, path, |_| true)?;
    blobs.confirm(&file.hash)?;
    Ok(file)
}

/// Like [`store_path`], without waiting for the disk to confirm the bytes: the caller does with
/// [`BlobStore::confirm`], after it shows the file. Copying a large file still takes a while, so it runs
/// off the UI thread, and never holds the whole file in memory. `progress` hears how many bytes were read
/// so far; the copy stops when it returns false.
pub fn store_path_unconfirmed(blobs: &dyn BlobStore, path: &Path, mut progress: impl FnMut(u64) -> bool) -> Result<File> {
    struct Watched<'a> {
        file: std::fs::File,
        read: u64,
        progress: &'a mut dyn FnMut(u64) -> bool,
    }
    impl std::io::Read for Watched<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let read = self.file.read(buffer)?;
            self.read += read as u64;
            match (self.progress)(self.read) {
                true => Ok(read),
                false => Err(std::io::Error::other("stopped")),
            }
        }
    }
    let name = path.file_name().map_or_else(|| "file".to_owned(), |name| name.to_string_lossy().into_owned());
    let mut watched = Watched {
        file: std::fs::File::open(path).map_err(kastalia_blobs::Error::from)?,
        read: 0,
        progress: &mut progress,
    };
    let (hash, size) = blobs.put_unconfirmed(&mut watched)?;
    Ok(File {
        id: FileId::generate(),
        hash,
        mime: mime(&name).to_owned(),
        name,
        size,
    })
}

/// Writes the file's bytes into `folder` under its own name, never over an existing file: a taken
/// name gets ` (1)`, ` (2)` and so on before its extension. Returns the path written.
pub fn export_file(blobs: &dyn BlobStore, file: &File, folder: &Path) -> Result<PathBuf> {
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
                if let Err(error) = blobs.copy_to(&file.hash, &mut target) {
                    // Half a File Under the Right Name Would Pass for the File.
                    drop(target);
                    std::fs::remove_file(&candidate).ok();
                    return Err(error.into());
                }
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
pub fn open_copy(blobs: &dyn BlobStore, file: &File) -> Result<PathBuf> {
    kastalia_blobs::check(&file.hash)?;
    let folder = std::env::temp_dir().join("kastalia-open").join(&file.hash);
    let path = folder.join(safe_name(&file.name));
    if std::fs::metadata(&path).is_ok_and(|meta| meta.len() == file.size) {
        return Ok(path);
    }
    std::fs::create_dir_all(&folder).map_err(kastalia_blobs::Error::from)?;
    // Written Aside and Moved In Whole, So Opening It Twice Never Shows Half a File.
    let mut copy = tempfile::NamedTempFile::new_in(&folder).map_err(kastalia_blobs::Error::from)?;
    blobs.copy_to(&file.hash, &mut copy)?;
    copy.persist(&path).map_err(|error| kastalia_blobs::Error::from(error.error))?;
    Ok(path)
}

/* === Private Functions === */

/// The edit [`Workspace::arrange_namespaces`] commits: each page's intended title is its whole name
/// when that name is a namespaced title, or else its parent's intended title and its name; every
/// page then takes the last part as its name and goes under the page the rest names.
fn plan_names(graph: &Graph, graph_id: NodeId) -> ArrangePages {
    let mut arrange = ArrangePages::default();
    let pages: Vec<NodeId> = graph
        .nodes
        .iter()
        .filter(|(id, node)| !graph.is_project(**id) && node.kind == Kind::Page && node.journal.is_none())
        .map(|(id, _)| *id)
        .collect();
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
    fn history_bounds_both_stacks_across_principals() {
        let mut workspace = Workspace::open_in_memory().unwrap();
        let page = workspace.page("Bounded").unwrap();
        let block = workspace.read(|g| g.nodes[&page].children[0]);
        let edit = |i: usize| kastalia_domain::EditBlock { block, content: i.to_string() };
        workspace.apply_as("first", edit(0)).unwrap();
        workspace.undo_as("first").unwrap();
        for i in 1..=HISTORY_LIMIT {
            workspace.apply(edit(i)).unwrap();
        }
        assert_eq!(workspace.history.personal.undo.len(), HISTORY_LIMIT);
        assert!(workspace.reversals_of("first").unwrap().redoable);
        assert!(workspace.history.personal.redo.is_empty());
        for _ in 0..HISTORY_LIMIT {
            assert!(workspace.undo().unwrap());
        }
        assert!(!workspace.undo().unwrap());
        assert_eq!(workspace.history.personal.redo.len(), HISTORY_LIMIT);
        assert_eq!(workspace.read(|g| g.nodes[&block].content.clone()), "");
        assert!(workspace.redo().unwrap());
        workspace.apply(edit(42)).unwrap();
        assert!(!workspace.redo().unwrap());
        assert!(workspace.restored.is_empty());
    }

    #[test]
    fn history_protects_guards() {
        let mut workspace = Workspace::open_in_memory().unwrap();
        let page = workspace.page("Personal").unwrap();
        let block = workspace.read(|g| g.nodes[&page].children[0]);
        let edit = |text: &str| kastalia_domain::EditBlock { block, content: text.into() };
        workspace.apply(edit("mine")).unwrap();
        workspace.apply_as("agent:a", edit("theirs")).unwrap();
        assert!(workspace.undo_as("agent:a").unwrap());
        // Evict the agent's redo. The personal undo still needs the restored owner.
        for i in 0..HISTORY_LIMIT {
            let actor = if i % 2 == 0 { "agent:b" } else { "agent:c" };
            workspace.apply_as(actor, kastalia_domain::SetCollapsed { block, collapsed: i % 2 == 0 }).unwrap();
        }
        assert_eq!(workspace.history.external.undo.len(), HISTORY_LIMIT);
        assert!(!workspace.redo_as("agent:a").unwrap());
        assert!(workspace.undo().unwrap());
        assert!(workspace.conflicts().is_empty());
        assert_eq!(workspace.read(|g| g.nodes[&block].content.clone()), "");
        workspace.apply_as("agent:c", edit("new")).unwrap();
        assert!(workspace.redo().unwrap());
        assert_eq!(workspace.conflicts().len(), 1);
        assert_eq!(workspace.read(|g| g.nodes[&block].content.clone()), "new");
        assert!(workspace.restored.is_empty());
    }

    #[test]
    fn bookkeeping_skips_history() {
        let mut workspace = Workspace::open_in_memory().unwrap();
        let page = workspace.page("Notes").unwrap();
        let block = workspace.read(|g| g.nodes[&page].children[0]);
        workspace.apply(kastalia_domain::EditBlock { block, content: "mine".into() }).unwrap();
        let device = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let scope = plugin::Scope::new("org.notes", device).unwrap();
        let actor = scope.principal();
        workspace.apply_as(&actor, kastalia_domain::SetCollapsed { block, collapsed: true }).unwrap();
        workspace.undo_as(&actor).unwrap();
        let revision = workspace.revision();
        for i in 0..10_000 {
            let entry = plugin::Entry {
                block,
                device: device.into(),
                card: "id".into(),
                value: Some(i.to_string()),
            };
            workspace.set_own_properties(scope, &[entry], workspace.revision()).unwrap();
        }
        assert_eq!(workspace.revision(), revision + 10_000);
        assert_eq!(workspace.read(|g| scope.read(g, &[block])).unwrap()[0].value.as_deref(), Some("9999"));
        assert!(!workspace.undo_as(&actor).unwrap());
        assert!(workspace.redo_as(&actor).unwrap());
        assert!(workspace.undo().unwrap());
        assert_eq!(workspace.read(|g| g.nodes[&block].content.clone()), "");
        assert!(workspace.undo().unwrap());
        assert!(workspace.redo().unwrap());
        assert_eq!(workspace.read(|g| scope.read(g, &[block])).unwrap()[0].value.as_deref(), Some("9999"));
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
