/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Access to one graph, the engine's single implementation of every read and edit the graph service
// offers. A writable graph is a runtime `Workspace`, owned or borrowed from the app, and every change
// is an `Edit` committed through it on behalf of the current principal, so it enters the
// change log. Plugin bookkeeping skips undo history. A read-only graph reads SQLite through WAL beside a
// writer, and catches up on `refresh`.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};
use std::sync::Arc;

// Third Party Imports

// Local Imports
use crate::error::{Error, Result};
use crate::model::{
    self, Backlinks, BlockInfo, Cause, Change, Date, File, FileId, Hit, NodeId, NodeKind, OpKind, Page, PageInfo, Position, Status, Tag,
    Value, View,
};
use crate::plugin as pb;
use kastalia_blobs::{BlobStore, Folder};
use kastalia_domain::graph::FAVORITE;
use kastalia_domain::markup::BlockType;
use kastalia_domain::query::Statement;
use kastalia_domain::reading::Answer;
use kastalia_domain::{
    DeleteBlock, DeletePage, EditBlock, Entry, Graph as Model, ImportPage, ImportedBlock, Index, InsertBlock, Kind, MoveBlock, NewPage,
    Patch, Query, SetCollapsed, SetProperty,
};
use kastalia_domain::{metadata, namespace, plugin, task};
use kastalia_runtime::{QueryResults, QueryScope, Settling, Workspace, files_folder, journal};
use kastalia_storage::{ChangeRecord, Store};

/* === Constants === */

/// The principal edits are attributed to unless the options or the caller name another.
pub const DEFAULT_PRINCIPAL: &str = "agent:sdk";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// How to open a graph; see [`Graph::open`] for the defaults.
#[derive(Clone, Debug)]
pub struct OpenOptions {
    read_only: bool,
    create: bool,
    principal: String,
}

/// One block of an outline to create: its text, properties and children.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outline {
    pub content: String,
    pub collapsed: bool,
    pub properties: Vec<(String, Value)>,
    pub children: Vec<Outline>,
}

/// An open graph: a folder with `graph.db` and `files`, or a database file. `Graph<'static>` owns its
/// workspace; [`Graph::borrowed`] works on a workspace someone else owns, such as the app's.
pub struct Graph<'w> {
    inner: Inner<'w>,

    /// Who the next edits are made for; see [`Graph::set_principal`].
    principal: String,
}

/// What turning a task marker into a status needs to know.
struct Moment {
    workflow: task::Workflow,
    now: i64,
    today: String,
    principal: String,
}

struct Reader {
    store: Store,
    index: Index,
    blobs: Arc<dyn BlobStore>,
    version: i64,
    path: PathBuf,
}

/* === Enums === */

#[expect(clippy::large_enum_variant, reason = "one graph lives per host for its whole run, so it is never moved in a hot path")]
enum Inner<'w> {
    Owned(Workspace),
    Borrowed(&'w mut Workspace),
    Reader(Reader),
}

/* === Traits === */

/* === Implementations === */

impl Moment {
    fn set_state(
        &self, graph: &Model, block: NodeId, state: Option<&str>,
    ) -> Result<kastalia_domain::SetProperties, kastalia_domain::Error> {
        task::set_state(graph, block, state, self.now, &self.principal, NodeId::generate(), &self.today)
    }
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenOptions {
    /// Writable, attributed to [`DEFAULT_PRINCIPAL`], and only an existing graph.
    pub fn new() -> Self {
        Self {
            read_only: false,
            create: false,
            principal: DEFAULT_PRINCIPAL.to_owned(),
        }
    }

    /// Read without taking the writer lock, so the graph can stay open in the app.
    pub fn read_only(&mut self, read_only: bool) -> &mut Self {
        self.read_only = read_only;
        self
    }

    /// Create the graph when nothing is at the path: a path ending in `.db` becomes the database,
    /// any other path a graph folder with `graph.db` inside.
    pub fn create(&mut self, create: bool) -> &mut Self {
        self.create = create;
        self
    }

    /// Attribute edits to `principal`, such as `agent:summarizer`. The change log records it, and
    /// undo and redo act only on its edits.
    pub fn principal(&mut self, principal: &str) -> &mut Self {
        principal.trim().clone_into(&mut self.principal);
        self
    }

    pub fn open(&self, path: impl AsRef<Path>) -> Result<Graph<'static>> {
        if self.principal.is_empty() {
            return Err(Error::Invalid("the principal must not be empty".into()));
        }
        let database = database(path.as_ref(), self.create && !self.read_only)?;
        let inner = match self.read_only {
            true => {
                let store = Store::open_read_only(&database)?;
                let index = Index::build(store.graph());
                let version = store.data_version()?;
                let blobs: Arc<dyn BlobStore> = Arc::new(Folder::open_read_only(files_folder(&database))?);
                Inner::Reader(Reader {
                    store,
                    index,
                    blobs,
                    version,
                    path: database,
                })
            }
            false => Inner::Owned(Workspace::open_as(&database, &self.principal)?),
        };
        Ok(Graph { inner, principal: self.principal.clone() })
    }
}

impl Outline {
    /// A block with `content` and nothing else.
    pub fn new(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            ..Self::default()
        }
    }

    pub fn child(mut self, child: Outline) -> Self {
        self.children.push(child);
        self
    }

    pub fn property(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        self.properties.push((key.into(), value.into()));
        self
    }
}

impl From<&str> for Outline {
    fn from(content: &str) -> Self {
        Self::new(content)
    }
}

impl From<String> for Outline {
    fn from(content: String) -> Self {
        Self::new(content)
    }
}

impl Graph<'static> {
    /// Opens the graph at `path` for writing, as [`DEFAULT_PRINCIPAL`]. `path` is a graph folder
    /// holding `graph.db`, or a database file. Fails with [`Error::Locked`] while another process,
    /// such as the desktop app, has the graph open for writing; [`Graph::open_read_only`] reads
    /// beside it.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        OpenOptions::new().open(path)
    }

    /// Opens the graph at `path` for reading only, which works while the app has it open.
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self> {
        OpenOptions::new().read_only(true).open(path)
    }

    /// Opens the graph at `path` for writing, creating it when missing.
    pub fn create(path: impl AsRef<Path>) -> Result<Self> {
        OpenOptions::new().create(true).open(path)
    }

    /// A new empty graph in memory, for tests and scratch work.
    pub fn in_memory() -> Result<Self> {
        Ok(Self {
            inner: Inner::Owned(Workspace::open_in_memory_as(DEFAULT_PRINCIPAL)?),
            principal: DEFAULT_PRINCIPAL.to_owned(),
        })
    }

    pub fn options() -> OpenOptions {
        OpenOptions::new()
    }

    /// Stops the graph's edit history after its pending work settles and releases the writer lock.
    /// Dropping the graph also releases the lock.
    pub fn close(self) -> Result<()> {
        match self.inner {
            Inner::Owned(workspace) => Ok(workspace.close()?),
            Inner::Borrowed(_) | Inner::Reader(_) => Ok(()),
        }
    }
}

impl<'w> Graph<'w> {
    /// Works on a workspace someone else owns, such as the open graph of the app, with edits made
    /// for `principal`.
    pub fn borrowed(workspace: &'w mut Workspace, principal: &str) -> Self {
        Self {
            inner: Inner::Borrowed(workspace),
            principal: principal.to_owned(),
        }
    }

    /// Makes the next edits, undos and redos for `principal`, such as each caller of the graph
    /// service in turn.
    pub fn set_principal(&mut self, principal: &str) {
        principal.clone_into(&mut self.principal);
    }

    // --- About the Graph ---

    /// The graph's id, the same on every device that holds it.
    pub fn id(&self) -> NodeId {
        self.store().graph_id()
    }

    /// The database file, or `None` in memory.
    pub fn path(&self) -> Option<&Path> {
        match &self.inner {
            Inner::Owned(workspace) => workspace.path(),
            Inner::Borrowed(workspace) => workspace.path(),
            Inner::Reader(reader) => Some(&reader.path),
        }
    }

    /// The principal edits are attributed to, or `None` for a read-only graph.
    pub fn principal(&self) -> Option<&str> {
        match &self.inner {
            Inner::Reader(_) => None,
            _ => Some(&self.principal),
        }
    }

    pub fn is_read_only(&self) -> bool {
        matches!(self.inner, Inner::Reader(_))
    }

    /// Catches a read-only graph up with what other processes wrote since it was opened or last
    /// refreshed; returns whether anything changed. A writable graph is the only writer, so it is
    /// always current and this returns `false`.
    pub fn refresh(&mut self) -> Result<bool> {
        let Inner::Reader(reader) = &mut self.inner else { return Ok(false) };
        let version = reader.store.data_version()?;
        if version == reader.version {
            return Ok(false);
        }
        reader.version = version;
        let graph = reader.store.reload()?;
        reader.index = Index::build(graph);
        Ok(true)
    }

    // --- Pages ---

    /// Every page: journals newest first, then named pages by title.
    pub fn pages(&self) -> Vec<PageInfo> {
        self.view(|graph| graph.pages().into_iter().filter_map(|id| page_info(graph, id)).collect())
    }

    /// The page titled `title`, ignoring case and surrounding space.
    pub fn page(&self, title: &str) -> Option<PageInfo> {
        self.view(|graph| graph.index.find_page(title).and_then(|id| page_info(graph, id)))
    }

    /// The page whose readable identifier is `identifier`, such as `projects/kastalia`.
    pub fn page_by_identifier(&self, identifier: &str) -> Option<PageInfo> {
        self.view(|graph| graph.find_identifier(identifier).and_then(|id| page_info(graph, id)))
    }

    /// Pages that meet `query`'s tag, attribute and time conditions, in its order.
    pub fn query_pages(&self, query: &Query) -> Vec<PageInfo> {
        let query = Query { kind: Some(Kind::Page), ..query.clone() };
        self.view(|graph| {
            graph.index.query(graph, &query, |id| graph.stamp(id)).into_iter().filter_map(|id| page_info(graph, id)).collect()
        })
    }

    /// Blocks that meet `query`'s tag, attribute and time conditions, in its order.
    pub fn query_blocks(&self, query: &Query) -> Vec<BlockInfo> {
        let query = Query { kind: Some(Kind::Block), ..query.clone() };
        self.view(|graph| {
            graph.index.query(graph, &query, |id| graph.stamp(id)).into_iter().filter_map(|id| model::block_info(graph, id)).collect()
        })
    }

    /// Runs a query in Kastalia's query language, as a query block holds it, over the saved graph.
    /// `today` anchors relative dates such as `today+7d`, the local day when left out; `rows` caps a
    /// query that sets no lower limit. A query that does not read fails with each problem, its line
    /// and column, and how to fix it.
    pub fn run_query(&self, text: &str, today: Option<Date>, rows: usize) -> Result<QueryResults> {
        let statement = statement(text)?;
        let mut scope = QueryScope { rows: rows.max(1), ..QueryScope::now() };
        if let Some(today) = today {
            let day = kastalia_domain::task::Day {
                year: today.year(),
                month: u32::from(u8::from(today.month())),
                day: u32::from(today.day()),
            };
            scope.context = kastalia_domain::query::Context { today: day, ..scope.context };
        }
        self.view(|graph| Ok(kastalia_runtime::run_query(graph.store, graph.graph, &statement, scope)?))
    }

    /// What the query block `block` finds, as the app shows it there. Fails when it does not read.
    pub(crate) fn answer(&self, block: NodeId) -> Result<Answer> {
        self.view(|graph| {
            let kind = graph.node(block).map(|node| BlockType::of(&node.content));
            let Some(BlockType::Query(text)) = kind else { return Err(Error::Missing { kind: "query", id: block }) };
            let statement = statement(text)?;
            let scope = QueryScope {
                page: graph.page_of(block),
                block: Some(block),
                ..QueryScope::now()
            };
            let results = kastalia_runtime::run_query(graph.store, graph.graph, &statement, scope)?;
            Ok(Answer { statement, results })
        })
    }

    /// The page with id `id`.
    pub fn page_by_id(&self, id: NodeId) -> Option<PageInfo> {
        self.view(|graph| page_info(graph, id))
    }

    /// A page with its whole outline.
    pub fn tree(&self, page: NodeId) -> Result<Page> {
        self.view(|graph| {
            let info = page_info(graph, page).ok_or(Error::Missing { kind: "page", id: page })?;
            let children = graph.node(page).map(|node| node.children.clone()).unwrap_or_default();
            let blocks = children.into_iter().filter_map(|child| model::block_tree(graph, child)).collect();
            Ok(Page { info, blocks })
        })
    }

    /// Journal pages, newest first.
    pub fn journals(&self) -> Vec<PageInfo> {
        self.view(|graph| graph.journals().into_iter().filter_map(|id| page_info(graph, id)).collect())
    }

    /// The journal page of `date`, when it exists.
    pub fn journal_page(&self, date: Date) -> Option<PageInfo> {
        self.page(&journal::title(date))
    }

    /// Pages pinned to the sidebar's Favorites.
    pub fn favorites(&self) -> Vec<PageInfo> {
        self.view(|graph| graph.favorites().into_iter().filter_map(|id| page_info(graph, id)).collect())
    }

    // --- Blocks ---

    /// The block with id `id`, without its children.
    pub fn block(&self, id: NodeId) -> Option<BlockInfo> {
        self.view(|graph| model::block_info(graph, id))
    }

    /// A page's or block's direct children.
    pub fn children(&self, parent: NodeId) -> Result<Vec<BlockInfo>> {
        self.view(|graph| {
            let node = graph.node(parent).filter(|_| !graph.is_project(parent)).ok_or(Error::Missing { kind: "node", id: parent })?;
            Ok(node.children.iter().filter_map(|child| model::block_info(graph, *child)).collect())
        })
    }

    // --- Search, Tags and References ---

    /// Pages whose titles and blocks whose visible text hold every word of `query`, ignoring case:
    /// pages first, best title match first, then blocks. Returns at most `limit` hits.
    pub fn search(&self, query: &str, limit: usize) -> Vec<Hit> {
        self.view(|view| {
            view.index
                .search(view.graph, query, limit)
                .into_iter()
                .filter_map(|hit| {
                    let node = view.graph.node(hit.node)?;
                    let (kind, text) = match hit.kind {
                        Kind::Page => (NodeKind::Page, view.graph.page_title(hit.node)),
                        Kind::Block => (NodeKind::Block, node.content.clone()),
                    };
                    Some(Hit { id: hit.node, page: hit.page, kind, text })
                })
                .collect()
        })
    }

    /// Every tag, from block text and `tags` properties, by name, with how many nodes carry it.
    pub fn tags(&self) -> Vec<Tag> {
        self.view(|graph| graph.index.tags().into_iter().map(|(name, count)| Tag { name, count }).collect())
    }

    /// Blocks tagged `tag`, written with or without its `#`, in their text or their `tags` property.
    pub fn tagged(&self, tag: &str) -> Vec<BlockInfo> {
        self.view(|graph| graph.index.tagged(tag).into_iter().filter_map(|id| model::block_info(graph, id)).collect())
    }

    /// Pages whose `tags` property holds `tag`, in page order.
    pub fn tagged_pages(&self, tag: &str) -> Vec<PageInfo> {
        self.query_pages(&Query {
            tags: vec![tag.to_owned()],
            ..Query::default()
        })
    }

    /// Every task, in page and outline order, optionally only those with one of `statuses`. A task's
    /// status, priority, dates and time log are its `status`, `priority`, `scheduled`, `deadline` and
    /// `logbook/<entry>` properties.
    pub fn tasks(&self, statuses: &[Status]) -> Vec<BlockInfo> {
        self.tasks_in(statuses, &[])
    }

    /// Every task that counts as one of `statuses` or is in one of the graph's own `states`, named as
    /// `waiting`; every task when both are empty.
    pub fn tasks_in(&self, statuses: &[Status], states: &[String]) -> Vec<BlockInfo> {
        let states: Vec<String> = states.iter().map(|state| task::key_of(state)).collect();
        self.view(|graph| {
            graph
                .tasks()
                .into_iter()
                .filter(|(_, task)| {
                    (statuses.is_empty() && states.is_empty()) || statuses.contains(&task.status) || states.contains(&task.state)
                })
                .filter_map(|(id, _)| model::block_info(graph, id))
                .collect()
        })
    }

    /// Blocks on other pages that reference `page` by `[[link]]` or `#tag`, grouped by page.
    pub fn backlinks(&self, page: NodeId) -> Vec<Backlinks> {
        self.view(|graph| group(graph, graph.index.backlinks(graph, page)))
    }

    /// Blocks on other pages that mention `page`'s title as plain words, grouped by page.
    pub fn unlinked_references(&self, page: NodeId) -> Vec<Backlinks> {
        self.view(|graph| group(graph, graph.index.unlinked(graph, page)))
    }

    /// Blocks that reference or embed `block` by its id, grouped by page, its own page included.
    pub fn block_references(&self, block: NodeId) -> Vec<Backlinks> {
        self.view(|graph| group(graph, graph.index.block_referrers(graph, block)))
    }

    /// The page titles a block's text references, as written.
    pub fn references(&self, block: NodeId) -> Vec<String> {
        self.view(|graph| graph.outgoing(block))
    }

    // --- Files ---

    /// Resolve the owner and attachment together. Never accept a content hash from a guest.
    pub fn attachment(&self, request: &pb::ReadAttachmentRequest) -> Result<File> {
        let block = crate::convert::id(&request.block)?;
        self.require_block(block)?;
        self.file(block, FileId(crate::convert::id(&request.file_id)?.0))
    }

    /// Capture a bounded read for execution on a blocking worker.
    pub fn attachment_reader(&self, file: &File) -> Result<impl FnOnce() -> Result<Vec<u8>> + Send + 'static + use<>> {
        const LIMIT: u64 = 8 * 1024 * 1024;
        if file.size > LIMIT {
            return Err(Error::Invalid("attachment exceeds 8 MiB".into()));
        }
        let blobs = self.workspace().ok_or(Error::ReadOnly)?.blob_store();
        let (hash, size) = (file.hash.clone(), file.size);
        Ok(move || {
            let data = blobs.get_limited(&hash, LIMIT)?;
            if data.len() as u64 != size || kastalia_blobs::hash(&data) != hash {
                return Err(Error::Invalid("attachment contents changed".into()));
            }
            Ok(data)
        })
    }

    /// The bytes of an attached file.
    pub fn read_file(&self, file: &File) -> Result<Vec<u8>> {
        Ok(self.blobs().get(&file.hash)?)
    }

    /// A local path holding the file's bytes, named by hash. Read it, never write to it.
    pub fn file_path(&self, file: &File) -> Result<PathBuf> {
        Ok(self.blobs().local_path(&file.hash)?)
    }

    // --- Changes ---

    /// The sequence number of the newest change, or 0 for an empty log.
    pub fn last_change(&self) -> Result<i64> {
        Ok(self.store().last_change()?)
    }

    /// Changes logged after sequence number `after`, oldest first. Pass 0 for the whole log.
    pub fn changes_since(&self, after: i64) -> Result<Vec<Change>> {
        self.changes_page(after, usize::MAX).map(|(changes, _)| changes)
    }

    /// The changes among the next `limit` rows of the log after `after`, and the sequence number the
    /// next page starts after, which stays `after` at the end of the log.
    pub fn changes_page(&self, after: i64, limit: usize) -> Result<(Vec<Change>, i64)> {
        let rows = self.store().changes_after(after, limit)?;
        let last = rows.last().map_or(after, |row| row.seq);
        let changes =
            self.view(|graph| rows.into_iter().map(change).filter(|change| !change.node.is_some_and(|id| graph.is_project(id))).collect());
        Ok((changes, last))
    }

    // --- Editing ---

    /// Creates a page titled `title` with `blocks` as its outline, in one edit; a page with no
    /// blocks gets one empty block, as in the app. A namespaced title such as `Projects/Acme` files
    /// the page under `Projects`, which is created first when missing. Fails when a page has the
    /// title already.
    pub fn create_page(&mut self, title: &str, blocks: &[Outline]) -> Result<NodeId> {
        let title = namespace::canonical(title);
        if title.is_empty() {
            return Err(Error::Invalid("a page needs a title".into()));
        }
        if self.view(|graph| graph.index.find_page(&title)).is_some() {
            return Err(Error::Refused(kastalia_domain::Error::TitleTaken(title)));
        }
        let page = NodeId::generate();
        let empty = [Outline::default()];
        let blocks = if blocks.is_empty() { &empty[..] } else { blocks };
        let mut imported = Vec::new();
        flatten(page, blocks, (None, None), &self.moment(), &mut imported)?;
        let mut properties = Vec::new();
        let name = namespace::parts(&title).and_then(|parts| parts.last().map(|last| (*last).to_owned())).unwrap_or_else(|| title.clone());
        if let Some(above) = namespace::parent_title(&title) {
            let (workspace, principal) = self.writer()?;
            let parent = workspace.page_as(principal, &above)?;
            if self.view(|graph| graph.node(parent).is_some_and(|node| node.journal.is_none())) {
                properties.push(Entry {
                    key: namespace::PARENT.to_owned(),
                    value: namespace::parent_property(parent),
                });
            }
        }
        self.commit(ImportPage {
            page,
            create: Some(NewPage { title: name, journal: None }),
            properties,
            blocks: imported,
        })?;
        Ok(page)
    }

    /// The page titled `title`, created with one empty block when missing.
    pub fn ensure_page(&mut self, title: &str) -> Result<NodeId> {
        if title.trim().is_empty() {
            return Err(Error::Invalid("a page needs a title".into()));
        }
        let (workspace, principal) = self.writer()?;
        Ok(workspace.page_as(principal, title)?)
    }

    /// Renames `page` to `title` and rewrites every reference to it and to the pages under it, in one
    /// edit. Fails when another page has the title, and for a journal page.
    pub fn rename_page(&mut self, page: NodeId, title: &str) -> Result<()> {
        self.require_page(page)?;
        let (workspace, principal) = self.writer()?;
        workspace.rename_page_as(principal, page, title)?;
        Ok(())
    }

    /// Deletes a page with its outline. References to it on other pages stay as text; undo brings the
    /// page back.
    pub fn delete_page(&mut self, page: NodeId) -> Result<()> {
        self.require_page(page)?;
        self.commit(DeletePage { page })
    }

    /// The journal page of `date`, created when missing. Its id is derived from the graph and the
    /// day, as the app derives it, so both create the same page.
    pub fn journal(&mut self, date: Date) -> Result<NodeId> {
        let (workspace, principal) = self.writer()?;
        Ok(workspace.journal_as(principal, date)?)
    }

    /// Today's journal page in the local time zone, created when missing.
    pub fn today(&mut self) -> Result<NodeId> {
        self.journal(journal::today())
    }

    /// Appends `blocks` with their children to the end of `page`, in one edit. Returns the ids of
    /// the top-level blocks.
    pub fn append_outline(&mut self, page: NodeId, blocks: &[Outline]) -> Result<Vec<NodeId>> {
        self.require_page(page)?;
        self.insert_outline(page, Position::Last, blocks)
    }

    /// Inserts `blocks` with their children under the page or block `parent`, at `position`, in one
    /// edit. Returns the ids of the top-level blocks. As when typed in the app, a leading task marker
    /// such as `TODO ` becomes the block's status, unless its properties give one.
    pub fn insert_outline(&mut self, parent: NodeId, position: Position, blocks: &[Outline]) -> Result<Vec<NodeId>> {
        let (between, on_page) = self.view(|graph| {
            let between = neighbours(graph, parent, position, None)?;
            Ok::<_, Error>((between, graph.node(parent).is_some_and(|node| node.kind == Kind::Page)))
        })?;
        let mut imported = Vec::new();
        let top = flatten(parent, blocks, between, &self.moment(), &mut imported)?;
        if imported.is_empty() {
            return Ok(top);
        }
        let import = ImportPage {
            page: parent,
            create: None,
            properties: Vec::new(),
            blocks: imported,
        };
        match on_page {
            true => self.commit(import)?,
            // An Import Only Targets a Page; Under a Block, Its Operations Are the Same.
            false => self.commit(Patch {
                ops: kastalia_domain::Edit::from(import).ops(),
            })?,
        }
        Ok(top)
    }

    /// Inserts a block with `content` under the page or block `parent`, at `position`. A leading task
    /// marker becomes the block's status; see [`Graph::insert_outline`].
    pub fn insert_block(&mut self, parent: NodeId, position: Position, content: &str) -> Result<NodeId> {
        if self.view(|graph| graph.workflow().strip_marker(content).is_some()) {
            let outline = Outline {
                content: content.to_owned(),
                ..Outline::default()
            };
            let top = self.insert_outline(parent, position, &[outline])?;
            return Ok(top[0]);
        }
        let order = self.view(|graph| order_for(graph, parent, position, None))?;
        let block = NodeId::generate();
        self.commit(InsertBlock {
            block,
            parent,
            order,
            content: content.to_owned(),
        })?;
        Ok(block)
    }

    /// Replaces a block's text. A leading task marker such as `DONE ` moves the block to that status
    /// instead of staying in the text, in the same edit.
    pub fn set_content(&mut self, block: NodeId, content: &str) -> Result<()> {
        self.replace_content(block, content, None)
    }

    /// Replaces a block's text and folds or unfolds it in one edit, so one undo reverts both.
    pub fn set_content_and_collapsed(&mut self, block: NodeId, content: &str, collapsed: bool) -> Result<()> {
        self.replace_content(block, content, Some(collapsed))
    }

    fn replace_content(&mut self, block: NodeId, content: &str, collapsed: Option<bool>) -> Result<()> {
        self.require_block(block)?;
        let moment = self.moment();
        let marked = moment.workflow.strip_marker(content);
        let edit = EditBlock {
            block,
            content: marked.map_or(content, |(_, rest)| rest).to_owned(),
        };
        if marked.is_none() && collapsed.is_none() {
            return self.commit(edit);
        }
        let mut ops = kastalia_domain::Edit::from(edit).ops();
        if let Some((state, _)) = marked {
            let status = self.view(|graph| moment.set_state(graph, block, Some(&state.key)))?;
            ops.extend(kastalia_domain::Edit::from(status).ops());
        }
        if let Some(collapsed) = collapsed {
            ops.extend(kastalia_domain::Edit::from(SetCollapsed { block, collapsed }).ops());
        }
        self.commit(Patch { ops })
    }

    /// Moves a block with its children under the page or block `parent`, at `position`.
    pub fn move_block(&mut self, block: NodeId, parent: NodeId, position: Position) -> Result<()> {
        self.require_block(block)?;
        let order = self.view(|graph| order_for(graph, parent, position, Some(block)))?;
        self.commit(MoveBlock { block, parent, order })
    }

    /// Deletes a block and everything beneath it. Undo brings them back.
    pub fn delete_block(&mut self, block: NodeId) -> Result<()> {
        self.require_block(block)?;
        self.commit(DeleteBlock { block })
    }

    /// Folds or unfolds a block's children.
    pub fn set_collapsed(&mut self, block: NodeId, collapsed: bool) -> Result<()> {
        self.require_block(block)?;
        self.commit(SetCollapsed { block, collapsed })
    }

    /// The host binds the graph principal, package and local device to the authenticated activation.
    /// Guest messages supply only blocks and members.
    pub fn get_own_properties(
        &self, package: &str, device: &str, request: &pb::GetOwnPropertiesRequest,
    ) -> Result<pb::GetOwnPropertiesResponse> {
        let scope = self.plugin_scope(package, device)?;
        let workspace = self.workspace().ok_or(Error::ReadOnly)?;
        let blocks = request.blocks.iter().map(|id| crate::convert::id(id)).collect::<Result<Vec<_>>>()?;
        let entries = workspace
            .read(|graph| scope.read(graph, &blocks))?
            .into_iter()
            .map(|entry| pb::Property {
                block: entry.block.to_string(),
                device_key: entry.device,
                card_key: entry.card,
                value: entry.value,
            })
            .collect();
        Ok(pb::GetOwnPropertiesResponse {
            device_key: device.into(),
            entries,
            revision: workspace.revision(),
        })
    }

    /// Commit the whole request under the calling plugin's identity at the captured revision.
    pub fn set_own_properties(
        &mut self, package: &str, device: &str, request: pb::SetOwnPropertiesRequest,
    ) -> Result<pb::SetOwnPropertiesResponse> {
        let scope = self.plugin_scope(package, device)?;
        let changes = request
            .changes
            .into_iter()
            .map(|entry| {
                Ok(plugin::Entry {
                    block: crate::convert::id(&entry.block)?,
                    device: entry.device_key,
                    card: entry.card_key,
                    value: entry.value,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let revision = self.workspace_mut()?.set_own_properties(scope, &changes, request.expected_revision)?;
        Ok(pb::SetOwnPropertiesResponse { revision })
    }

    fn plugin_scope<'a>(&self, package: &'a str, device: &'a str) -> Result<plugin::Scope<'a>> {
        let scope = plugin::Scope::new(package, device)?;
        if self.principal != scope.principal() {
            return Err(Error::Denied("plugin package does not match the caller".into()));
        }
        Ok(scope)
    }

    /// Sets a typed property on a page or block.
    pub fn set_property(&mut self, node: NodeId, key: &str, value: impl Into<Value>) -> Result<()> {
        let key = property_key(key)?;
        let value = Some(value.into().to_property());
        self.commit(SetProperty { node, key, value })
    }

    /// Removes a property from a page or block; removing a missing one does nothing.
    pub fn remove_property(&mut self, node: NodeId, key: &str) -> Result<()> {
        let key = property_key(key)?;
        self.commit(SetProperty { node, key, value: None })
    }

    /// Moves a block to a task status, or with `None` makes it a plain block again, as one undoable
    /// step. Entering Doing starts a time log entry for this graph's principal; leaving it stops the
    /// running entry.
    pub fn set_task_status(&mut self, block: NodeId, status: Option<Status>) -> Result<()> {
        self.require_block(block)?;
        let moment = self.moment();
        let edit =
            self.view(|graph| task::set_status(graph, block, status, moment.now, &moment.principal, NodeId::generate(), &moment.today))?;
        self.commit(edit)
    }

    /// Moves a block to one of the graph's own statuses, named by key or label such as `waiting`, as
    /// [`Graph::set_task_status`] describes. Fails when the graph has no such status.
    pub fn set_task_state(&mut self, block: NodeId, state: &str) -> Result<()> {
        self.require_block(block)?;
        let moment = self.moment();
        let Some(found) = moment.workflow.find(state) else {
            let known: Vec<&str> = moment.workflow.states.iter().map(|state| state.key.as_str()).collect();
            return Err(Error::Invalid(format!("{state:?} is not a status of this graph; use {}", known.join(", "))));
        };
        let edit = self.view(|graph| moment.set_state(graph, block, Some(&found.key)))?;
        self.commit(edit)
    }

    /// Sets a page's description, or removes it when `description` is blank.
    pub fn set_description(&mut self, page: NodeId, description: &str) -> Result<()> {
        self.require_page(page)?;
        self.commit(metadata::set_description(page, description))
    }

    /// Makes `tags` the `tags` property of a page or block, as one undoable step. A block's inline
    /// `#tags` are part of its text and stay.
    pub fn set_tags(&mut self, node: NodeId, tags: &[String]) -> Result<()> {
        let edit = self.view(|graph| graph.node(node).is_some().then(|| metadata::set_tags(graph, node, tags)));
        match edit {
            None => Err(Error::Missing { kind: "node", id: node }),
            Some(None) => Ok(()),
            Some(Some(edit)) => self.commit(edit),
        }
    }

    /// Pins a page to the sidebar's Favorites, or unpins it.
    pub fn set_favorite(&mut self, page: NodeId, favorite: bool) -> Result<()> {
        self.require_page(page)?;
        match favorite {
            true => self.set_property(page, FAVORITE, true),
            false => self.remove_property(page, FAVORITE),
        }
    }

    /// Adds `bytes` to a page or block as a file named `name`: at the end of a block's text when it takes
    /// files.
    pub fn attach(&mut self, node: NodeId, name: &str, bytes: &[u8]) -> Result<File> {
        let file = kastalia_runtime::store_bytes(self.writer()?.0.blobs(), name, bytes)?;
        self.attach_stored(node, file)
    }

    /// Like [`Graph::attach`], for a file whose bytes are in the store already.
    pub(crate) fn attach_stored(&mut self, node: NodeId, file: kastalia_domain::File) -> Result<File> {
        let (workspace, principal) = self.writer()?;
        let id = workspace.add_stored_as(principal, node, file)?;
        self.file(node, id)
    }

    /// Detaches a file from its page or block, taking it out of the text it is written in. Undo
    /// brings it back.
    pub fn detach(&mut self, node: NodeId, file: FileId) -> Result<()> {
        let held = self.view(|graph| graph.node(node).is_some_and(|node| node.file(file).is_some()));
        if !held && let Ok(written) = self.file(node, file) {
            // A Row an Older Version Left Beside the Text Would Show Again Once Its Call Is Gone.
            self.writer()?.0.inline_files(node)?;
            let content = self.view(|graph| graph.node(node).and_then(|node| kastalia_domain::file_block::without(node, &written.hash)));
            if let Some(content) = content {
                return self.commit(kastalia_domain::EditBlock { block: node, content });
            }
        }
        self.commit(kastalia_domain::DetachFile { node, file })
    }

    /// Undoes this graph's latest edit, never another principal's; returns whether there was one.
    pub fn undo(&mut self) -> Result<bool> {
        let (workspace, principal) = self.writer()?;
        Ok(workspace.undo_as(principal)?)
    }

    /// Redoes this graph's latest undone edit; returns whether there was one.
    pub fn redo(&mut self) -> Result<bool> {
        let (workspace, principal) = self.writer()?;
        Ok(workspace.redo_as(principal)?)
    }

    /// The writable workspace, for the sync host and replica, which apply remote operations and
    /// keep sync state through it. Fails for a read-only graph.
    pub fn workspace_mut(&mut self) -> Result<&mut Workspace> {
        Ok(self.writer()?.0)
    }

    /// Waits for the edits made so far to reach the disk; `None` for a graph that only reads.
    pub(crate) fn settling(&self) -> Option<Settling> {
        self.workspace().map(Workspace::settling)
    }

    // --- Internals ---

    fn workspace(&self) -> Option<&Workspace> {
        match &self.inner {
            Inner::Owned(workspace) => Some(workspace),
            Inner::Borrowed(workspace) => Some(workspace),
            Inner::Reader(_) => None,
        }
    }

    fn view<R>(&self, read: impl FnOnce(&View<'_>) -> R) -> R {
        match (&self.inner, self.workspace()) {
            (Inner::Reader(reader), _) => read(&View {
                graph: reader.store.graph(),
                store: &reader.store,
                index: &reader.index,
            }),
            (_, Some(workspace)) => {
                let (index, store) = (workspace.index(), workspace.store());
                workspace.read(|graph| read(&View { graph, store, index }))
            }
            (_, None) => unreachable!("only a reader has no workspace"),
        }
    }

    /// Reads the whole graph, for an export.
    #[cfg(feature = "export")]
    pub(crate) fn model<R>(&self, read: impl FnOnce(&Model) -> R) -> R {
        self.view(|view| read(view.graph))
    }

    /// The attached files' store, to read from off the graph's thread.
    pub(crate) fn blob_store(&self) -> Arc<dyn BlobStore> {
        match (&self.inner, self.workspace()) {
            (Inner::Reader(reader), _) => Arc::clone(&reader.blobs),
            (_, Some(workspace)) => workspace.blob_store(),
            (_, None) => unreachable!("only a reader has no workspace"),
        }
    }

    fn store(&self) -> &Store {
        match (&self.inner, self.workspace()) {
            (Inner::Reader(reader), _) => &reader.store,
            (_, Some(workspace)) => workspace.store(),
            (_, None) => unreachable!("only a reader has no workspace"),
        }
    }

    fn blobs(&self) -> &dyn BlobStore {
        match (&self.inner, self.workspace()) {
            (Inner::Reader(reader), _) => reader.blobs.as_ref(),
            (_, Some(workspace)) => workspace.blobs(),
            (_, None) => unreachable!("only a reader has no workspace"),
        }
    }

    /// The workspace to edit and the principal to edit for.
    fn writer(&mut self) -> Result<(&mut Workspace, &str)> {
        match &mut self.inner {
            Inner::Owned(workspace) => Ok((workspace, &self.principal)),
            Inner::Borrowed(workspace) => Ok((workspace, &self.principal)),
            Inner::Reader(_) => Err(Error::ReadOnly),
        }
    }

    /// When and for whom an edit made now sets task statuses, and the statuses the graph has.
    fn moment(&self) -> Moment {
        let now = time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
        let today = journal::today();
        Moment {
            workflow: self.view(|graph| graph.workflow()),
            now: i64::try_from(now).unwrap_or(i64::MAX),
            today: format!("{:04}-{:02}-{:02}", today.year(), u8::from(today.month()), today.day()),
            principal: self.principal.clone(),
        }
    }

    fn commit(&mut self, edit: impl Into<kastalia_domain::Edit>) -> Result<()> {
        let (workspace, principal) = self.writer()?;
        Ok(workspace.apply_as(principal, edit)?)
    }

    fn require_page(&self, page: NodeId) -> Result<()> {
        let found = self.view(|graph| graph.node(page).is_some_and(|node| node.kind == Kind::Page && !graph.is_project(page)));
        match found {
            true => Ok(()),
            false => Err(Error::Missing { kind: "page", id: page }),
        }
    }

    fn require_block(&self, block: NodeId) -> Result<()> {
        let found = self.view(|graph| graph.node(block).is_some_and(|node| node.kind == Kind::Block));
        match found {
            true => Ok(()),
            false => Err(Error::Missing { kind: "block", id: block }),
        }
    }

    fn file(&self, node: NodeId, id: FileId) -> Result<File> {
        self.view(|graph| {
            graph.node(node).filter(|_| !graph.is_project(node)).and_then(|node| model::files(node).into_iter().find(|file| file.id == id))
        })
        .ok_or(Error::Missing { kind: "node", id: node })
    }
}

impl std::fmt::Debug for Graph<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Graph")
            .field("id", &self.id())
            .field("path", &self.path())
            .field("read_only", &self.is_read_only())
            .finish()
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// The query `text` as it reads, or each of its problems with its line, its column and how to fix it.
fn statement(text: &str) -> Result<Statement> {
    let parsed = kastalia_domain::query::parse(text);
    let errors: Vec<String> = parsed
        .problems
        .iter()
        .filter(|problem| !problem.warning)
        .map(|problem| {
            let before = &text[..problem.span.start.min(text.len())];
            let line = before.matches('\n').count() + 1;
            let column = before.len() - before.rfind('\n').map_or(0, |at| at + 1) + 1;
            match &problem.hint {
                Some(hint) => format!("{line}:{column}: {} {hint}", problem.message),
                None => format!("{line}:{column}: {}", problem.message),
            }
        })
        .collect();
    match errors.is_empty() {
        true => Ok(parsed.statement),
        false => Err(Error::Invalid(format!("the query does not read: {}", errors.join("; ")))),
    }
}

/// The database file for `path`: `graph.db` in a graph folder, or the file itself.
fn database(path: &Path, create: bool) -> Result<PathBuf> {
    if path.is_dir() {
        let database = path.join("graph.db");
        if database.is_file() || create {
            return Ok(database);
        }
        return Err(Error::NotFound { path: path.to_owned() });
    }
    if path.is_file() {
        return Ok(path.to_owned());
    }
    if !create {
        return Err(Error::NotFound { path: path.to_owned() });
    }
    let database = match path.extension().is_some_and(|extension| extension == "db") {
        true => path.to_owned(),
        false => path.join("graph.db"),
    };
    if let Some(folder) = database.parent().filter(|folder| !folder.as_os_str().is_empty()) {
        std::fs::create_dir_all(folder)?;
    }
    Ok(database)
}

fn page_info(graph: &View<'_>, id: NodeId) -> Option<PageInfo> {
    graph.node(id).filter(|node| node.kind == Kind::Page && !graph.is_project(id)).map(|node| model::page_info(graph, id, node))
}

fn group(graph: &View<'_>, groups: Vec<(NodeId, Vec<NodeId>)>) -> Vec<Backlinks> {
    groups
        .into_iter()
        .map(|(page, blocks)| Backlinks {
            page,
            title: graph.page_title(page),
            blocks: blocks.into_iter().filter_map(|id| model::block_info(graph, id)).collect(),
        })
        .collect()
}

/// The order key that puts a block at `position` under `parent`, counting siblings without `moving`.
fn order_for(graph: &Model, parent: NodeId, position: Position, moving: Option<NodeId>) -> Result<String> {
    let (before, after) = neighbours(graph, parent, position, moving)?;
    Ok(kastalia_domain::order::between(before.as_deref(), after.as_deref()))
}

/// The order keys on either side of `position` under `parent`, counting siblings without `moving`.
fn neighbours(graph: &Model, parent: NodeId, position: Position, moving: Option<NodeId>) -> Result<(Option<String>, Option<String>)> {
    let node = graph.node(parent).filter(|_| !graph.is_project(parent)).ok_or(Error::Missing { kind: "node", id: parent })?;
    let siblings: Vec<NodeId> = node.children.iter().copied().filter(|child| Some(*child) != moving).collect();
    let find = |sibling: NodeId| {
        siblings.iter().position(|child| *child == sibling).ok_or_else(|| Error::Invalid(format!("{sibling} is not a child of {parent}")))
    };
    let index = match position {
        Position::First => 0,
        Position::Last => siblings.len(),
        Position::Index(index) => index.min(siblings.len()),
        Position::Before(sibling) => find(sibling)?,
        Position::After(sibling) => find(sibling)? + 1,
    };
    let order = |index: usize| siblings.get(index).and_then(|sibling| graph.node(*sibling)).map(|sibling| sibling.order.clone());
    Ok((index.checked_sub(1).and_then(order), order(index)))
}

/// Lists `blocks` and their children parents first, as an import adds them, between the order keys
/// `between`, with leading task markers turned into statuses. Returns the ids of the top-level blocks.
fn flatten(
    parent: NodeId, blocks: &[Outline], between: (Option<String>, Option<String>), moment: &Moment, out: &mut Vec<ImportedBlock>,
) -> Result<Vec<NodeId>> {
    let (mut previous, next) = between;
    let mut top = Vec::with_capacity(blocks.len());
    for block in blocks {
        let id = NodeId::generate();
        let order = kastalia_domain::order::between(previous.as_deref(), next.as_deref());
        let mut properties = block
            .properties
            .iter()
            .map(|(key, value)| {
                Ok(Entry {
                    key: property_key(key)?,
                    value: value.to_property(),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let given = properties.iter().any(|entry| entry.key == task::STATUS);
        let marked = if given { None } else { moment.workflow.strip_marker(&block.content) };
        if let Some((state, _)) = marked {
            properties.extend(task::starting_in(state, moment.now, &moment.principal, NodeId::generate(), &moment.today));
        }
        out.push(ImportedBlock {
            id,
            parent,
            order: order.clone(),
            content: marked.map_or(block.content.as_str(), |(_, rest)| rest).to_owned(),
            collapsed: block.collapsed,
            properties,
        });
        flatten(id, &block.children, (None, None), moment, out)?;
        previous = Some(order);
        top.push(id);
    }
    Ok(top)
}

fn property_key(key: &str) -> Result<String> {
    let key = key.trim();
    if plugin::reserved(key) {
        return Err(Error::Invalid("plugin properties are reserved".into()));
    }
    match key.is_empty() {
        true => Err(Error::Invalid("a property needs a key".into())),
        false => Ok(key.to_owned()),
    }
}

fn change(record: ChangeRecord) -> Change {
    use kastalia_protocol::model::v1::op::Op as Variant;
    let (op, node) = match &record.op.op {
        Some(Variant::Create(op)) => (OpKind::Create, op.id.as_str()),
        Some(Variant::Place(op)) => (OpKind::Place, op.node.as_str()),
        Some(Variant::Text(op)) => (OpKind::Text, op.node.as_str()),
        Some(Variant::Title(op)) => (OpKind::Title, op.node.as_str()),
        Some(Variant::Fold(op)) => (OpKind::Fold, op.node.as_str()),
        Some(Variant::Value(op)) => (OpKind::Value, op.node.as_str()),
        Some(Variant::Delete(op)) => (OpKind::Delete, op.node.as_str()),
        Some(Variant::Undelete(op)) => (OpKind::Undelete, op.node.as_str()),
        Some(Variant::File(op)) => (OpKind::File, op.node.as_str()),
        None => (OpKind::Unknown, ""),
    };
    let cause = match record.cause.as_str() {
        "undo" => Cause::Undo,
        "redo" => Cause::Redo,
        _ => Cause::Edit,
    };
    Change {
        seq: record.seq,
        at_ms: record.at,
        node: NodeId::parse(node),
        actor: record.actor,
        cause,
        edit: record.edit,
        batch: record.batch,
        op,
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_attached_to_and_detached_from_a_blocks_text() {
        let tmp = tempfile::tempdir().unwrap();
        let mut workspace = Workspace::open(tmp.path().join("graph.db")).unwrap();
        let page = workspace.page("Files").unwrap();
        let block = workspace.read(|graph| graph.node(page).unwrap().children[0]);
        workspace.apply(kastalia_domain::EditBlock { block, content: "Notes".into() }).unwrap();
        // A Row Beside the Text, as an Older Version Wrote It.
        workspace.attach(block, "old.txt", b"old").unwrap();
        let mut graph = Graph::borrowed(&mut workspace, "test");
        let new = graph.attach(block, "new.txt", b"new").unwrap();
        let cover = graph.attach(page, "cover.txt", b"cover").unwrap();
        let names = |graph: &Graph, node| {
            graph.view(|graph| model::files(graph.node(node).unwrap()).into_iter().map(|file| file.name).collect::<Vec<_>>())
        };
        assert_eq!(names(&graph, block), ["old.txt", "new.txt"]);
        let old = graph.view(|graph| model::files(graph.node(block).unwrap())[0].id);
        graph.detach(block, old).unwrap();
        assert_eq!(names(&graph, block), ["new.txt"]);
        graph.detach(block, new.id).unwrap();
        assert_eq!(graph.view(|graph| graph.node(block).unwrap().content.clone()), "Notes");
        graph.undo().unwrap();
        assert_eq!(names(&graph, block), ["new.txt"]);
        graph.detach(page, cover.id).unwrap();
        assert!(names(&graph, page).is_empty());
    }

    #[test]
    fn project_is_absent_from_sdk_listings() {
        let tmp = tempfile::tempdir().unwrap();
        let mut workspace = Workspace::open(tmp.path().join("graph.db")).unwrap();
        let root = tmp.path().join("typst");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("lib.typ"), "hello").unwrap();
        workspace.sync_project(&tmp.path().join("user"), false).unwrap();
        let mut graph = Graph::borrowed(&mut workspace, "test");
        let carrier = NodeId::project(graph.id());
        assert!(graph.set_property(carrier, "private", "hidden").is_err());
        assert!(graph.attach(carrier, "new.typ", b"hidden").is_err());
        assert!(graph.detach(carrier, kastalia_runtime::project::file_id(carrier, "lib.typ")).is_err());
        assert!(graph.pages().is_empty());
        assert!(graph.page_by_id(carrier).is_none());
        assert!(graph.page(&NodeId::project_title(graph.id())).is_none());
        assert!(graph.children(carrier).is_err());
        assert!(graph.tree(carrier).is_err());
        assert!(graph.search("typst", 10).is_empty());
        assert!(graph.query_pages(&Query::default()).is_empty());
        assert!(graph.changes_since(0).unwrap().is_empty());
    }
}
