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
use harmos_runtime::state::{Focus, Invertible, PrincipalId, Reversals, Transaction};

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

    // Each undoable edit with the patch that undoes it, and each undone edit, mirroring the Harmos
    // history: undo applies the patch and redo the edit again, as Harmos does, so the served graph
    // follows without being copied back from the history.
    undone: Vec<Edit>,
    done: Vec<(Edit, Edit)>,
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
        Ok(Self {
            executor,
            runtime,
            editor,
            principal,
            store,
            index: Index::build(&graph),
            graph,
            undone: Vec::new(),
            done: Vec::new(),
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
        let read = self.executor.block_on(self.runtime.state.state().read(Graph::clone)).map_err(Error::history)?;
        Ok(read.value == self.graph)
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
        let name = snake(edit.name());
        self.executor.block_on(self.editor.commit_owned(Response::new(edit.clone()))).map_err(Error::history)?;
        self.done.push((edit.inverse(&self.graph), edit.clone()));
        self.undone.clear();
        self.commit(Cause::Edit, &name, &edit)
    }

    /// Undoes the latest local edit; returns whether there was one.
    pub fn undo(&mut self) -> Result<bool> {
        if !self.reversals()?.undoable {
            return Ok(false);
        }
        self.executor.block_on(self.runtime.state.undo(self.principal.clone(), Focus::all())).map_err(Error::history)?;
        let Some((undo, edit)) = self.done.pop() else { return self.reload().map(|()| true) };
        self.undone.push(edit);
        self.commit(Cause::Undo, "", &undo)?;
        Ok(true)
    }

    /// Redoes the latest undone local edit; returns whether there was one.
    pub fn redo(&mut self) -> Result<bool> {
        if !self.reversals()?.redoable {
            return Ok(false);
        }
        self.executor.block_on(self.runtime.state.redo(self.principal.clone(), Focus::all())).map_err(Error::history)?;
        let Some(edit) = self.undone.pop() else { return self.reload().map(|()| true) };
        self.done.push((edit.inverse(&self.graph), edit.clone()));
        self.commit(Cause::Redo, "", &edit)?;
        Ok(true)
    }

    pub fn reversals(&self) -> Result<Reversals> {
        let at = self.executor.block_on(self.runtime.state.reversals(self.principal.clone(), Focus::all())).map_err(Error::history)?;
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

    /// Copies the whole graph back from the history and stores it; the fallback for an undo or redo
    /// this workspace has no patch for.
    fn reload(&mut self) -> Result<()> {
        let read = self.executor.block_on(self.runtime.state.state().read(Graph::clone)).map_err(Error::history)?;
        self.graph = read.value;
        self.index = Index::build(&self.graph);
        self.revision += 1;
        self.store.sync(
            &self.graph,
            Context {
                actor: LOCAL,
                cause: Cause::Undo,
                edit: "",
                ops: &[],
            },
        )?;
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
