/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// What views derive from the graph, cached until the workspace revision changes, so a render that follows a hover or a key press repeats no graph query.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

// Third Party Imports

// Local Imports

use kastalia_domain::{Graph, Hierarchy, NodeId};
use kastalia_runtime::Workspace;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/// Referencing blocks grouped by their page.
pub type Groups = Rc<Vec<(NodeId, Vec<NodeId>)>>;

/* === Structs === */

/// One row of the all-pages table.
#[derive(Clone, Debug)]
pub struct PageRow {
    pub id: NodeId,
    pub title: String,
    /// The title as it shows under its parent page, such as `Acme` for `Projects/Acme`.
    pub short: String,
    pub journal: bool,
    pub blocks: usize,
    pub references: usize,
}

/// Graph queries for views, each computed once per workspace revision on first use.
#[derive(Default)]
pub struct Derived {
    cache: RefCell<Cache>,
}

#[derive(Default)]
struct Cache {
    revision: Option<u64>,
    journals: Option<Rc<Vec<NodeId>>>,
    favorites: Option<Rc<Vec<NodeId>>>,
    tags: Option<Rc<Vec<(String, usize)>>>,
    pages: Option<Rc<Vec<PageRow>>>,
    hierarchy: Option<Rc<Hierarchy>>,
    reversals: Option<(bool, bool)>,
    linked: HashMap<NodeId, Groups>,
    unlinked: HashMap<NodeId, Groups>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Derived {
    /// Journal pages, newest first.
    pub fn journals(&self, workspace: &Workspace) -> Rc<Vec<NodeId>> {
        self.with(workspace, |cache| cache.journals.get_or_insert_with(|| Rc::new(workspace.read(Graph::journals))).clone())
    }

    /// Pages starred as favorites, by title.
    pub fn favorites(&self, workspace: &Workspace) -> Rc<Vec<NodeId>> {
        self.with(workspace, |cache| cache.favorites.get_or_insert_with(|| Rc::new(workspace.read(Graph::favorites))).clone())
    }

    /// Every tag with its use count.
    pub fn tags(&self, workspace: &Workspace) -> Rc<Vec<(String, usize)>> {
        self.with(workspace, |cache| cache.tags.get_or_insert_with(|| Rc::new(workspace.index().tags())).clone())
    }

    /// Every page with its block and reference counts: named pages by title, then journals.
    pub fn pages(&self, workspace: &Workspace) -> Rc<Vec<PageRow>> {
        self.with(workspace, |cache| {
            cache
                .pages
                .get_or_insert_with(|| {
                    let mut rows: Vec<_> = workspace.read(|graph| {
                        graph
                            .pages()
                            .into_iter()
                            .filter_map(|id| {
                                let node = graph.node(id)?;
                                Some(PageRow {
                                    id,
                                    title: node.title.clone(),
                                    short: graph.short_title(id),
                                    journal: node.journal.is_some(),
                                    blocks: graph.block_count(id),
                                    references: workspace.index().reference_count(id),
                                })
                            })
                            .collect()
                    });
                    rows.sort_by_key(|row| (row.journal, row.title.to_lowercase()));
                    Rc::new(rows)
                })
                .clone()
        })
    }

    /// Named pages as a tree of namespaces.
    pub fn hierarchy(&self, workspace: &Workspace) -> Rc<Hierarchy> {
        self.with(workspace, |cache| cache.hierarchy.get_or_insert_with(|| Rc::new(workspace.read(Graph::hierarchy))).clone())
    }

    /// Whether there is an edit to undo, and one to redo.
    pub fn reversals(&self, workspace: &Workspace) -> (bool, bool) {
        self.with(workspace, |cache| {
            *cache
                .reversals
                .get_or_insert_with(|| workspace.reversals().map(|reversals| (reversals.undoable, reversals.redoable)).unwrap_or_default())
        })
    }

    /// Blocks on other pages that reference `page`.
    pub fn linked(&self, workspace: &Workspace, page: NodeId) -> Groups {
        self.with(workspace, |cache| {
            cache.linked.entry(page).or_insert_with(|| Rc::new(workspace.read(|graph| workspace.index().backlinks(graph, page)))).clone()
        })
    }

    /// Blocks on other pages that mention `page`'s title without referencing it.
    pub fn unlinked(&self, workspace: &Workspace, page: NodeId) -> Groups {
        self.with(workspace, |cache| {
            cache.unlinked.entry(page).or_insert_with(|| Rc::new(workspace.read(|graph| workspace.index().unlinked(graph, page)))).clone()
        })
    }

    /// Runs `query` on a cache that matches the workspace's revision, clearing a stale one first.
    fn with<T>(&self, workspace: &Workspace, query: impl FnOnce(&mut Cache) -> T) -> T {
        let mut cache = self.cache.borrow_mut();
        if cache.revision != Some(workspace.revision()) {
            *cache = Cache {
                revision: Some(workspace.revision()),
                ..Cache::default()
            };
        }
        query(&mut cache)
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
