/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// One open graph. Harmos owns the edit history and undo; SQLite receives each accepted change.
// The workspace blocks on its own Tokio executor so a synchronous UI thread can drive it directly.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::Path;

// Third Party Imports
use harmos_runtime::Response;
use harmos_runtime::state::{Focus, PrincipalId, Reversals, Transaction};

// Local Imports
use crate::application::{Runtime, StateManager};
use crate::error::{Error, Result};
use crate::journal;
use syllogos_domain::{CreatePage, Edit, Graph, NodeId};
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
            graph,
        })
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
        self.executor.block_on(self.editor.commit_owned(Response::new(edit))).map_err(Error::history)?;
        self.refresh(Cause::Edit, &name)
    }

    /// Undoes the latest local edit; returns whether there was one.
    pub fn undo(&mut self) -> Result<bool> {
        if !self.reversals()?.undoable {
            return Ok(false);
        }
        self.executor.block_on(self.runtime.state.undo(self.principal.clone(), Focus::all())).map_err(Error::history)?;
        self.refresh(Cause::Undo, "").map(|()| true)
    }

    /// Redoes the latest undone local edit; returns whether there was one.
    pub fn redo(&mut self) -> Result<bool> {
        if !self.reversals()?.redoable {
            return Ok(false);
        }
        self.executor.block_on(self.runtime.state.redo(self.principal.clone(), Focus::all())).map_err(Error::history)?;
        self.refresh(Cause::Redo, "").map(|()| true)
    }

    pub fn reversals(&self) -> Result<Reversals> {
        let at = self.executor.block_on(self.runtime.state.reversals(self.principal.clone(), Focus::all())).map_err(Error::history)?;
        Ok(at.value)
    }

    /// The page titled `title`, created with one empty block when missing.
    pub fn page(&mut self, title: &str) -> Result<NodeId> {
        self.ensure_page(title, None)
    }

    /// Today's journal page, created when missing.
    pub fn today(&mut self) -> Result<NodeId> {
        let date = journal::today();
        self.ensure_page(&journal::title(date), Some(journal::key(date)))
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

    fn refresh(&mut self, cause: Cause, edit: &str) -> Result<()> {
        let read = self.executor.block_on(self.runtime.state.state().read(Graph::clone)).map_err(Error::history)?;
        self.graph = read.value;
        self.store.sync(&self.graph, Context { principal: LOCAL, cause, edit })?;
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
