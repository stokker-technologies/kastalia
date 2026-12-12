/* ***
 *
 * syllogos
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
use std::path::Path;

// Third Party Imports
use harmos_runtime::Response;
use harmos_runtime::state::{Focus, Link, Position, PrincipalId, Reversals, Transaction};

// Local Imports
use crate::application::{Runtime, StateManager};
use crate::error::{Error, Result};
use crate::journal;
use syllogos_domain::{CreatePage, Edit, Graph, Index, NodeId};
use syllogos_storage::{Cause, Context, Store};

/* === Constants === */

/// The principal every local edit is attributed to; undo and redo act on its history.
const LOCAL: &str = "local";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

pub struct Workspace {
    executor: tokio::runtime::Runtime,
    runtime: Runtime,
    editor: StateManager,
    principal: PrincipalId,
    store: Store,
    graph: Graph,
    index: Index,

    /// The last Harmos entry applied to the served graph and SQLite. Commits, undos and redos are
    /// followed through the history's feed of applied transactions, so the workspace keeps no undo
    /// stack of its own.
    seen: Position,
    revision: u64,

    /// Set when a write to SQLite failed, so the next one compares the whole graph.
    stale: bool,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Workspace {
    /// Opens the graph database at `path`, creating it when missing.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::with(Store::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::with(Store::open_in_memory()?)
    }

    fn with(store: Store) -> Result<Self> {
        let graph = store.graph().clone();
        let executor = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("syllogos-harmos").enable_all().build()?;
        let runtime = executor.block_on(Runtime::start(graph.clone(), ())).map_err(Error::history)?;
        let principal = PrincipalId::new(LOCAL);
        let editor = runtime.state.as_principal(principal.clone());
        let seen = runtime.state.applied();
        Ok(Self {
            executor,
            runtime,
            editor,
            principal,
            store,
            index: Index::build(&graph),
            graph,
            seen,
            revision: 0,
            stale: false,
        })
    }

    /// Counts accepted changes, so views can cache what they derive from the graph.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether the graph this workspace serves equals the one the Harmos history holds; a diagnostic
    /// for tests, since it copies the whole graph.
    pub fn is_consistent(&self) -> Result<bool> {
        let same = self.runtime.state.state().blocking_read(|graph| *graph == self.graph).map_err(Error::history)?;
        Ok(same.value)
    }

    /// The references and page titles of [`Self::graph`], for backlinks, tags and lookups.
    pub fn index(&self) -> &Index {
        &self.index
    }

    /// The graph as of the last accepted edit.
    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    /// A fresh, stable node identifier. Edits carry it, so undo and redo keep a node's identity.
    pub fn allocate(&mut self) -> NodeId {
        NodeId::generate()
    }

    /// Applies an edit through the Harmos history and stores the result.
    pub fn apply(&mut self, edit: impl Into<Edit>) -> Result<()> {
        let edit = edit.into();
        // Check Here Too, So a Refusal Reaches the Caller as a Typed Graph Error.
        edit.check(&self.graph)?;
        self.editor.blocking_commit_owned(Response::new(edit)).map_err(Error::history)?;
        self.follow()
    }

    /// Undoes the latest local edit; returns whether there was one.
    pub fn undo(&mut self) -> Result<bool> {
        if !self.reversals()?.undoable {
            return Ok(false);
        }
        self.runtime.state.blocking_undo(self.principal.clone(), Focus::all()).map_err(Error::history)?;
        self.follow()?;
        Ok(true)
    }

    /// Redoes the latest undone local edit; returns whether there was one.
    pub fn redo(&mut self) -> Result<bool> {
        if !self.reversals()?.redoable {
            return Ok(false);
        }
        self.runtime.state.blocking_redo(self.principal.clone(), Focus::all()).map_err(Error::history)?;
        self.follow()?;
        Ok(true)
    }

    pub fn reversals(&self) -> Result<Reversals> {
        let at = self.runtime.state.blocking_reversals(self.principal.clone(), Focus::all()).map_err(Error::history)?;
        Ok(at.value)
    }

    /// The page titled `title`, created with one empty block when missing.
    pub fn page(&mut self, title: &str) -> Result<NodeId> {
        self.ensure_page(title, None)
    }

    /// Today's journal page, created when missing. Its ids derive from the graph and the day, so two
    /// devices that each open the day offline create the same page.
    pub fn today(&mut self) -> Result<NodeId> {
        let date = journal::today();
        let (title, day) = (journal::title(date), journal::key(date));
        if let Some(page) = self.graph.find_page(&title) {
            return Ok(page);
        }
        let graph = self.store.graph_id();
        let (page, block) = (NodeId::derive(graph, &format!("journal/{day}")), NodeId::derive(graph, &format!("journal/{day}/block")));
        if self.graph.require_free(page).is_err() || self.graph.require_free(block).is_err() {
            return self.ensure_page(&title, Some(day));
        }
        self.apply(CreatePage { page, title, journal: Some(day), block })?;
        Ok(page)
    }

    /// Stops the Harmos runtime after its pending work settles.
    pub fn close(self) -> Result<()> {
        self.executor.block_on(self.runtime.stop()).map_err(Error::history)?;
        Ok(())
    }

    fn ensure_page(&mut self, title: &str, journal: Option<u32>) -> Result<NodeId> {
        if let Some(page) = self.graph.find_page(title) {
            return Ok(page);
        }
        let page = self.allocate();
        let block = self.allocate();
        self.apply(CreatePage {
            page,
            title: title.trim().to_owned(),
            journal,
            block,
        })?;
        Ok(page)
    }

    /// Applies every transaction Harmos applied since the last one seen, in order: the edit itself
    /// for a commit or redo, and the patch Harmos made for an undo.
    fn follow(&mut self) -> Result<()> {
        let entries: Vec<_> = self.runtime.state.blocking_query::<Edit>(self.seen).collect();
        for entry in entries {
            let entry = entry.map_err(Error::history)?;
            let (cause, name) = match entry.metadata.link {
                Some(Link::UndoOf(_)) => (Cause::Undo, String::new()),
                Some(Link::RedoOf(_)) => (Cause::Redo, String::new()),
                None => (Cause::Edit, snake(entry.value.name())),
            };
            self.commit(cause, &name, &entry.value)?;
            self.seen = entry.position;
        }
        Ok(())
    }

    /// Applies an edit Harmos accepted to the served graph, the index and SQLite, with its operations.
    fn commit(&mut self, cause: Cause, name: &str, edit: &Edit) -> Result<()> {
        let touched = edit.touched(&self.graph);
        // Harmos Applied the Same Deterministic Transaction; Applying It Here Avoids Copying the Graph Back.
        edit.commit_to(&mut self.graph)?;
        self.revision += 1;
        self.index.update(&self.graph, touched.iter().copied());
        let ops = edit.ops();
        let context = Context {
            actor: LOCAL,
            cause,
            edit: name,
            ops: &ops,
        };
        let written = if self.stale { self.store.sync(&self.graph, context) } else { self.store.sync_nodes(&self.graph, touched, context) };
        // A Failed Write Leaves SQLite Behind the Graph; the Next One Catches Up in Full.
        self.stale = written.is_err();
        written?;
        Ok(())
    }

    /// The store, for reads such as the change log.
    pub fn store(&self) -> &Store {
        &self.store
    }
}

/* === Public Functions === */

/* === Private Functions === */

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
        assert_eq!(workspace.graph().node(today).unwrap().journal, Some(journal::key(journal::today())));
        workspace.close().unwrap();
    }
}
