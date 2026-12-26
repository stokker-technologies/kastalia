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
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

// Third Party Imports

// Local Imports
use kastalia_domain::markup::normalize;
use kastalia_domain::tag;

use crate::graph_layout::GraphLayout;
use crate::page_list::{Filter, Order};
use crate::settings::GraphFilter;
use kastalia_domain::{Graph, Hierarchy, NodeId, Property, PropertyKind, Query, Sort, metadata};
use kastalia_runtime::{QueryScope, Workspace};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/// Referencing blocks grouped by their page.
pub type Groups = Rc<Vec<(NodeId, Vec<NodeId>)>>;

/// What a tag tags: pages, then blocks grouped by page.
pub type Tagging = Rc<(Vec<NodeId>, Groups)>;

/* === Structs === */

/// One row of the all-pages table.
#[derive(Clone, Debug, Default)]
pub struct PageRow {
    pub id: NodeId,
    pub title: String,
    /// The title as it shows under its parent page, such as `Acme` for `Projects/Acme`.
    pub short: String,
    pub journal: bool,

    /// Whether websites may show the page.
    pub public: bool,
    pub blocks: usize,
    pub references: usize,

    /// The page's own tags, as written.
    pub tags: Vec<String>,

    /// Property values by key, as text, for property columns.
    pub attributes: BTreeMap<String, String>,

    pub created_at: i64,
    pub updated_at: i64,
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
    positions: Option<Rc<HashMap<NodeId, usize>>>,
    hierarchy: Option<Rc<Hierarchy>>,
    listed: Option<(Filter, Order, Rc<Vec<usize>>)>,
    reversals: Option<(bool, bool)>,
    graph_layout: Option<(GraphFilter, Rc<GraphLayout>)>,
    linked: HashMap<NodeId, Groups>,
    unlinked: HashMap<NodeId, Groups>,
    tagging: HashMap<NodeId, Tagging>,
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
        self.with(workspace, |cache| {
            cache
                .tags
                .get_or_insert_with(|| {
                    // Tags in Use, Then Tag Pages Nothing Tags Yet.
                    let mut tags = workspace.index().tags();
                    let unused: Vec<String> = workspace.read(|graph| {
                        graph
                            .nodes
                            .iter()
                            .filter(|(id, node)| tag::is_tag(node) && !graph.is_project(**id))
                            .map(|(id, _)| graph.page_title(*id))
                            .filter(|title| !tags.iter().any(|(tag, _)| normalize(tag) == normalize(title)))
                            .collect()
                    });
                    tags.extend(unused.into_iter().map(|title| (title, 0)));
                    Rc::new(tags)
                })
                .clone()
        })
    }

    /// What the tag page `page` tags: pages, then blocks grouped by page.
    pub fn tagging(&self, workspace: &Workspace, page: NodeId) -> Tagging {
        self.with(workspace, |cache| {
            let find = || {
                let (pages, blocks) = workspace.read(|graph| workspace.index().tagging(graph, page));
                Rc::new((pages, Rc::new(blocks)))
            };
            cache.tagging.entry(page).or_insert_with(find).clone()
        })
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
                                let stamp = workspace.stamp(id);
                                Some(PageRow {
                                    id,
                                    title: graph.page_title(id),
                                    short: graph.short_title(id),
                                    journal: node.journal.is_some(),
                                    public: graph.is_public(id),
                                    blocks: graph.block_count(id),
                                    references: workspace.index().reference_count(id),
                                    tags: metadata::tags(node),
                                    attributes: node
                                        .properties
                                        .iter()
                                        .filter(|(key, _)| !metadata::is_reserved(key))
                                        .map(|(key, property)| (key.clone(), attribute_text(graph, property)))
                                        .collect(),
                                    created_at: stamp.created_at,
                                    updated_at: stamp.updated_at,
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

    /// Each page's position in [`Self::pages`].
    pub fn positions(&self, workspace: &Workspace) -> Rc<HashMap<NodeId, usize>> {
        let rows = self.pages(workspace);
        self.with(workspace, |cache| {
            cache
                .positions
                .get_or_insert_with(|| Rc::new(rows.iter().enumerate().map(|(position, row)| (row.id, position)).collect()))
                .clone()
        })
    }

    /// Named pages as a tree of namespaces.
    pub fn hierarchy(&self, workspace: &Workspace) -> Rc<Hierarchy> {
        self.with(workspace, |cache| cache.hierarchy.get_or_insert_with(|| Rc::new(workspace.read(Graph::hierarchy))).clone())
    }

    /// The pages All Pages lists for `filter`, in `order`, as positions in [`Self::pages`]. The
    /// unsorted order is named pages by title, then journals.
    pub fn listed(&self, workspace: &Workspace, filter: &Filter, order: &Order) -> Rc<Vec<usize>> {
        let rows = self.pages(workspace);
        let positions = self.positions(workspace);
        self.with(workspace, |cache| {
            if let Some((cached_filter, cached_order, listed)) = &cache.listed
                && cached_filter == filter
                && cached_order == order
            {
                return listed.clone();
            }
            // The Query Picks the Pages; a Clicked Column Orders Them, Else the Query's Sort, Else the List.
            let selected: Option<Vec<usize>> = filter.statement.as_ref().map(|statement| {
                let scope = QueryScope {
                    rows: rows.len() + 1,
                    ..QueryScope::now()
                };
                let found = workspace.run_query(statement, scope).map(|results| results.rows).unwrap_or_default();
                found.iter().filter_map(|row| positions.get(&row.id).copied()).collect()
            });
            let sorted_by_query = filter.statement.as_ref().is_some_and(|statement| !statement.sort.is_empty());
            let mut listed: Vec<usize> = match (selected, order.sort != Sort::Default) {
                (selected, true) => {
                    let ordered = workspace.query(&Query {
                        kind: Some(kastalia_domain::Kind::Page),
                        sort: order.sort.clone(),
                        descending: order.descending,
                        ..Query::default()
                    });
                    let keep: Option<std::collections::HashSet<usize>> = selected.map(|selected| selected.into_iter().collect());
                    ordered
                        .into_iter()
                        .filter_map(|id| positions.get(&id).copied())
                        .filter(|position| keep.as_ref().is_none_or(|keep| keep.contains(position)))
                        .collect()
                }
                (Some(selected), false) if sorted_by_query => selected,
                (Some(mut selected), false) => {
                    selected.sort_unstable();
                    selected
                }
                (None, false) => (0..rows.len()).collect(),
            };
            if order.sort == Sort::Default && order.descending {
                listed.reverse();
            }
            let listed = Rc::new(listed);
            // A Query Reads the Database, Which May Not Hold the Latest Edit Yet.
            if filter.statement.is_none() || workspace.is_settled() {
                cache.listed = Some((filter.clone(), order.clone(), listed.clone()));
            }
            listed
        })
    }

    /// The pages Graph View shows with `filter`, whose line reads as `line`, and where each one sits.
    pub fn graph_layout(&self, workspace: &Workspace, filter: &GraphFilter, line: &Filter) -> Rc<GraphLayout> {
        let kept =
            self.with(workspace, |cache| cache.graph_layout.as_ref().filter(|(of, _)| of == filter).map(|(_, layout)| layout.clone()));
        if let Some(layout) = kept {
            return layout;
        }
        let narrowed = line.statement.is_some().then(|| {
            let rows = self.pages(workspace);
            self.listed(workspace, line, &Order::default()).iter().map(|&position| rows[position].id).collect()
        });
        let layout = Rc::new(workspace.read(|graph| GraphLayout::compute(graph, filter, narrowed.as_ref())));
        if line.statement.is_none() || workspace.is_settled() {
            self.with(workspace, |cache| cache.graph_layout = Some((filter.clone(), layout.clone())));
        }
        layout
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

/// A property value as a cell shows it: a page link as the page's title, anything else as stored.
fn attribute_text(graph: &Graph, property: &Property) -> String {
    match property.kind {
        PropertyKind::Node => NodeId::parse(property.value.trim()).and_then(|id| Some((id, graph.node(id)?))).map_or_else(
            || property.value.clone(),
            |(id, node)| if node.kind == kastalia_domain::Kind::Page { graph.page_title(id) } else { node.content.clone() },
        ),
        _ => property.value.clone(),
    }
}

/* === Tests === */
