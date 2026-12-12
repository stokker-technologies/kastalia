/* ***
 *
 * Syllogos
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
use crate::error::{Result, WorkspaceError};
use crate::journal;
use syllogos_domain::{CreatePage, Edit, Graph, NodeId};
use syllogos_storage::Store;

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
    next: NodeId,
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
        let runtime = executor.block_on(Runtime::start(graph.clone(), ())).map_err(WorkspaceError::history)?;
        let principal = PrincipalId::new(LOCAL);
        let editor = runtime.state.as_principal(principal.clone());
        let next = graph.next_id();
        Ok(Self { executor, runtime, editor, principal, store, graph, next })
    }

    /// The graph as of the last accepted edit.
    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    /// A fresh node identifier, unique even across edits not yet applied.
    pub fn allocate(&mut self) -> NodeId {
        let id = self.next.max(self.graph.next_id());
        self.next = NodeId(id.0 + 1);
        id
    }

    /// Applies an edit through the Harmos history and stores the result.
    pub fn apply(&mut self, edit: impl Into<Edit>) -> Result<()> {
        let edit = edit.into();
        // Check Here Too, So a Refusal Reaches the Caller as a Typed Graph Error.
        edit.check(&self.graph)?;
        self.executor.block_on(self.editor.commit_owned(Response::new(edit))).map_err(WorkspaceError::history)?;
        self.refresh()
    }

    /// Undoes the latest local edit; returns whether there was one.
    pub fn undo(&mut self) -> Result<bool> {
        if !self.reversals()?.undoable {
            return Ok(false);
        }
        self.executor.block_on(self.runtime.state.undo(self.principal.clone(), Focus::all())).map_err(WorkspaceError::history)?;
        self.refresh().map(|()| true)
    }

    /// Redoes the latest undone local edit; returns whether there was one.
    pub fn redo(&mut self) -> Result<bool> {
        if !self.reversals()?.redoable {
            return Ok(false);
        }
        self.executor.block_on(self.runtime.state.redo(self.principal.clone(), Focus::all())).map_err(WorkspaceError::history)?;
        self.refresh().map(|()| true)
    }

    pub fn reversals(&self) -> Result<Reversals> {
        let at = self.executor.block_on(self.runtime.state.reversals(self.principal.clone(), Focus::all())).map_err(WorkspaceError::history)?;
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
        self.executor.block_on(self.runtime.stop()).map_err(WorkspaceError::history)?;
        Ok(())
    }

    fn ensure_page(&mut self, title: &str, journal: Option<u32>) -> Result<NodeId> {
        if let Some(page) = self.graph.find_page(title) {
            return Ok(page);
        }
        let page = self.allocate();
        let block = self.allocate();
        self.apply(CreatePage { page, title: title.trim().to_owned(), journal, block })?;
        Ok(page)
    }

    fn refresh(&mut self) -> Result<()> {
        let read = self.executor.block_on(self.runtime.state.state().read(Graph::clone)).map_err(WorkspaceError::history)?;
        self.graph = read.value;
        self.store.sync(&self.graph)?;
        Ok(())
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use syllogos_domain::{EditBlock, InsertBlock, MoveBlock};

    #[test]
    fn edits_undo_redo_and_persist_across_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("graph.db");

        let mut workspace = Workspace::open(&path).unwrap();
        let page = workspace.page("Rust").unwrap();
        let first = workspace.graph().node(page).unwrap().children[0];
        workspace.apply(EditBlock { block: first, content: "ownership".into() }).unwrap();
        let second = workspace.allocate();
        workspace.apply(InsertBlock { block: second, parent: page, index: 1, content: "borrowing".into() }).unwrap();

        // Indent, Then Undo and Redo It
        workspace.apply(MoveBlock { block: second, parent: first, index: 0 }).unwrap();
        assert_eq!(workspace.graph().visible(page), vec![(first, 0), (second, 1)]);
        assert!(workspace.undo().unwrap());
        assert_eq!(workspace.graph().visible(page), vec![(first, 0), (second, 0)]);
        assert!(workspace.redo().unwrap());
        assert_eq!(workspace.graph().visible(page), vec![(first, 0), (second, 1)]);

        // Refusals Leave the Graph Untouched
        let refused = workspace.apply(MoveBlock { block: first, parent: second, index: 0 });
        assert!(matches!(refused, Err(WorkspaceError::Refused(_))));

        let expected = workspace.graph().clone();
        workspace.close().unwrap();
        let reopened = Workspace::open(&path).unwrap();
        assert_eq!(reopened.graph(), &expected);
        assert!(!reopened.reversals().unwrap().undoable);
        reopened.close().unwrap();
    }

    #[test]
    fn today_is_created_once() {
        let mut workspace = Workspace::open_in_memory().unwrap();
        let today = workspace.today().unwrap();
        assert_eq!(workspace.today().unwrap(), today);
        assert_eq!(workspace.graph().node(today).unwrap().journal, Some(journal::key(journal::today())));
        workspace.close().unwrap();
    }
}
