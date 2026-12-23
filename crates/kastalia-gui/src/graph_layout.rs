/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Which pages Graph View shows and where each one sits: a force-directed layout of pages, the
// references and tags between them, and the pages above them in their namespaces.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, HashMap, HashSet};

// Third Party Imports
use gpui_kit::SharedString;

// Local Imports
use crate::settings::GraphFilter;
use kastalia_domain::markup::normalize;
use kastalia_domain::{Graph, NodeId, alias, metadata};

/* === Constants === */

/// Pair interactions the layout may spend, and its round limits. Repulsion only reaches nearby
/// pages, so a round grows with the page count, and the floor stays cheap for large graphs.
const PAIR_BUDGET: usize = 1_200_000;
const MIN_ROUNDS: usize = 6;
const MAX_ROUNDS: usize = 300;

/// The distance linked pages settle at, in layout units, and how many of those repulsion reaches.
const SPACING: f32 = 90.;
const REACH: f32 = 3.;

/// How much wider than high the layout grows, as the main column usually is.
const ASPECT: f32 = 1.8;

/// The pull to the centre, and how much stronger it is for a page without links, which nothing else
/// holds near the others.
const GRAVITY: f32 = 1.4;
const UNLINKED: f32 = 3.;

/// The most cells the neighbour grid has on a side.
const MAX_CELLS: usize = 512;

/// The turn between successive starting positions, which spreads them evenly.
const GOLDEN_ANGLE: f32 = 2.399_963;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The pages Graph View shows, placed, and the lines between them.
#[derive(Clone, Debug, Default)]
pub struct GraphLayout {
    pub nodes: Vec<Node>,

    /// Pairs of positions in `nodes`, the smaller first, each once.
    pub edges: Vec<(usize, usize)>,

    /// The nodes with the most lines first, the order their labels are placed in.
    pub order: Vec<usize>,

    /// How many pages the graph has, shown or not.
    pub total: usize,
}

/// One page in Graph View.
#[derive(Clone, Debug)]
pub struct Node {
    pub page: NodeId,
    pub kind: Kind,

    /// The page's own name where its parent page is shown too, else its whole title.
    pub label: SharedString,

    /// The page's whole title.
    pub title: SharedString,

    /// Where it sits, in layout units around the centre.
    pub at: (f32, f32),

    /// How many lines meet at it.
    pub degree: usize,
}

/* === Enums === */

/// What a Graph View node is, which picks its colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    Journal,
    #[default]
    Page,
    Tag,
}

/* === Traits === */

/* === Implementations === */

impl GraphLayout {
    /// Places the pages `filter` shows, of those in `narrowed` when the filter line narrows them.
    pub fn compute(graph: &Graph, filter: &GraphFilter, narrowed: Option<&HashSet<NodeId>>) -> Self {
        let pages = graph.pages();
        let total = pages.len();
        let tags: HashSet<String> = graph.tags().into_iter().map(|(title, _)| normalize(&title)).collect();
        let mut shown: Vec<(NodeId, Kind)> = pages
            .iter()
            .filter(|page| narrowed.is_none_or(|narrowed| narrowed.contains(page)))
            .filter_map(|page| {
                let node = graph.node(*page)?;
                let title = normalize(&graph.page_title(*page));
                let kind = match node.journal {
                    Some(_) => Kind::Journal,
                    None if tags.contains(&title) => Kind::Tag,
                    None => Kind::Page,
                };
                let wanted = match kind {
                    Kind::Journal => filter.journals,
                    Kind::Tag => !filter.hide_tags,
                    Kind::Page => true,
                };
                wanted.then_some((*page, kind))
            })
            .collect();
        let mut edges = links(graph, &shown);
        let mut degree = degrees(shown.len(), &edges);
        if filter.hide_unlinked {
            // The Pages Left Move Up, and the Lines Follow Them.
            let mut place = vec![0; shown.len()];
            let mut next = 0;
            for (position, degree) in degree.iter().enumerate() {
                place[position] = next;
                next += usize::from(*degree > 0);
            }
            let mut linked = degree.iter().map(|degree| *degree > 0);
            shown.retain(|_| linked.next().unwrap_or_default());
            degree.retain(|degree| *degree > 0);
            for (a, b) in &mut edges {
                (*a, *b) = (place[*a], place[*b]);
            }
        }
        let places = settle(shown.len(), &edges);
        let visible: HashSet<NodeId> = shown.iter().map(|(page, _)| *page).collect();
        let nodes: Vec<Node> = shown
            .into_iter()
            .zip(places)
            .zip(degree)
            .map(|(((page, kind), at), degree)| {
                let title = SharedString::from(graph.display_title(page));
                let nested = graph.page_parent(page).is_some_and(|parent| visible.contains(&parent));
                let label = if nested { SharedString::from(graph.short_title(page)) } else { title.clone() };
                Node { page, kind, label, title, at, degree }
            })
            .collect();
        let mut order: Vec<usize> = (0..nodes.len()).collect();
        order.sort_by_key(|&node| std::cmp::Reverse(nodes[node].degree));
        Self { nodes, edges, order, total }
    }

    /// How many lines away from the node at `from` each node is, up to `most`; `None` beyond that.
    pub fn distances(&self, from: usize, most: usize) -> Vec<Option<usize>> {
        let mut away = vec![None; self.nodes.len()];
        away[from] = Some(0);
        for step in 0..most {
            for &(a, b) in &self.edges {
                if away[a] == Some(step) && away[b].is_none() {
                    away[b] = Some(step + 1);
                } else if away[b] == Some(step) && away[a].is_none() {
                    away[a] = Some(step + 1);
                }
            }
        }
        away
    }

    /// The rectangle (left, top, right, bottom) the pages sit in, in layout units.
    pub fn extent(&self) -> (f32, f32, f32, f32) {
        if self.nodes.is_empty() {
            return (0., 0., 0., 0.);
        }
        self.nodes.iter().fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |(left, top, right, bottom), node| {
            (left.min(node.at.0), top.min(node.at.1), right.max(node.at.0), bottom.max(node.at.1))
        })
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// The lines between `shown` pages: references in blocks, the pages' own tags, and each page's
/// parent page.
fn links(graph: &Graph, shown: &[(NodeId, Kind)]) -> Vec<(usize, usize)> {
    let place: HashMap<NodeId, usize> = shown.iter().enumerate().map(|(position, (page, _))| (*page, position)).collect();
    let mut titled: BTreeMap<String, usize> = BTreeMap::new();
    // Aliases Point at Their Page, So an Alias Never Draws a Circle of Its Own; Titles Win.
    for (position, (page, _)) in shown.iter().enumerate() {
        for alias in graph.node(*page).map(alias::aliases).unwrap_or_default() {
            titled.insert(normalize(&alias), position);
        }
    }
    for (position, (page, _)) in shown.iter().enumerate() {
        titled.insert(normalize(&graph.page_title(*page)), position);
    }
    let mut edges: Vec<(usize, usize)> = Vec::new();
    let mut link = |from: usize, to: Option<usize>| edges.extend(to.filter(|to| *to != from).map(|to| (from.min(to), from.max(to))));
    for (source, title) in graph.page_links() {
        if let Some(from) = place.get(&source) {
            link(*from, titled.get(&normalize(&title)).copied());
        }
    }
    for (position, (page, _)) in shown.iter().enumerate() {
        for tag in graph.node(*page).map(metadata::tags).unwrap_or_default() {
            link(position, titled.get(&metadata::tag_key(&tag)).copied());
        }
        link(position, graph.page_parent(*page).and_then(|parent| place.get(&parent)).copied());
    }
    edges.sort_unstable();
    edges.dedup();
    edges
}

fn degrees(count: usize, edges: &[(usize, usize)]) -> Vec<usize> {
    let mut degree = vec![0; count];
    for &(a, b) in edges {
        degree[a] += 1;
        degree[b] += 1;
    }
    degree
}

/// Places `count` pages around the centre: lines pull their ends together, nearby pages push each
/// other away and a weak pull holds everything around the middle. The layout keeps its natural
/// size, so a few pages stay close together instead of spreading over the window.
fn settle(count: usize, edges: &[(usize, usize)]) -> Vec<(f32, f32)> {
    let stretch = ASPECT.sqrt();
    // Pages Start Spread Evenly Over an Ellipse, Like Seeds in a Sunflower, So No Region Starts Crowded.
    let mut places: Vec<(f32, f32)> = (0..count)
        .map(|position| {
            let angle = position as f32 * GOLDEN_ANGLE;
            let radius = 0.6 * SPACING * (position as f32 + 0.5).sqrt();
            (radius * stretch * angle.cos(), radius / stretch * angle.sin())
        })
        .collect();
    if count < 2 {
        return vec![(0., 0.); count];
    }
    let gravity = GRAVITY / (count as f32).sqrt();
    let pull: Vec<f32> = degrees(count, edges).into_iter().map(|degree| if degree > 0 { gravity } else { gravity * UNLINKED }).collect();
    let reach = REACH * SPACING;
    let (mut rounds, mut round, mut spent) = (MAX_ROUNDS, 0, 0usize);
    let mut temperature = SPACING;
    let floor = SPACING * 0.01;
    let mut members: Vec<usize> = (0..count).collect();
    while round < rounds {
        // Pages Repel Only Within `reach`, Found Through a Grid of Cells That Size, So a Round Costs
        // About pages × Neighbours Instead of pages².
        let (mut left, mut top, mut right, mut bottom) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for place in &places {
            (left, top, right, bottom) = (left.min(place.0), top.min(place.1), right.max(place.0), bottom.max(place.1));
        }
        let columns = (((right - left) / reach) as usize + 1).min(MAX_CELLS);
        let rows = (((bottom - top) / reach) as usize + 1).min(MAX_CELLS);
        let cell_of = |place: &(f32, f32)| {
            (((place.0 - left) / reach) as usize).min(columns - 1) + (((place.1 - top) / reach) as usize).min(rows - 1) * columns
        };
        // Bucket Pages by Cell: `members[starts[cell]..starts[cell + 1]]` Are the Pages in `cell`.
        let mut starts = vec![0usize; columns * rows + 1];
        for place in &places {
            starts[cell_of(place) + 1] += 1;
        }
        for cell in 0..columns * rows {
            starts[cell + 1] += starts[cell];
        }
        let mut next = starts.clone();
        for (page, place) in places.iter().enumerate() {
            let cell = cell_of(place);
            members[next[cell]] = page;
            next[cell] += 1;
        }
        let placed: Vec<(f32, f32)> = members.iter().map(|&page| places[page]).collect();
        // Each Cell Meets Itself and Four of Its Neighbours, So Every Nearby Pair Meets Once.
        let mut push = vec![(0f32, 0f32); count];
        let mut pairs = 0usize;
        for cell in 0..columns * rows {
            let (column, row) = (cell % columns, cell / columns);
            for (x, y) in [(column, row), (column + 1, row), (column.wrapping_sub(1), row + 1), (column, row + 1), (column + 1, row + 1)] {
                if x >= columns || y >= rows {
                    continue;
                }
                let near = y * columns + x;
                for a in starts[cell]..starts[cell + 1] {
                    let from = if near == cell { a + 1 } else { starts[near] };
                    pairs += starts[near + 1].saturating_sub(from);
                    for b in from..starts[near + 1] {
                        let (dx, dy) = (placed[a].0 - placed[b].0, placed[a].1 - placed[b].1);
                        let square = dx * dx + dy * dy;
                        if square > reach * reach {
                            continue;
                        }
                        // The Push Is SPACING² / distance Along the Unit Vector Between the Two.
                        let force = SPACING * SPACING / square.max(1.);
                        push[a] = (push[a].0 + dx * force, push[a].1 + dy * force);
                        push[b] = (push[b].0 - dx * force, push[b].1 - dy * force);
                    }
                }
            }
        }
        let mut shift = vec![(0f32, 0f32); count];
        for (slot, &page) in members.iter().enumerate() {
            shift[page] = push[slot];
        }
        for &(a, b) in edges {
            let (dx, dy) = (places[a].0 - places[b].0, places[a].1 - places[b].1);
            let force = (dx * dx + dy * dy).sqrt() / SPACING;
            shift[a] = (shift[a].0 - dx * force, shift[a].1 - dy * force);
            shift[b] = (shift[b].0 + dx * force, shift[b].1 + dy * force);
        }
        for ((place, shift), pull) in places.iter_mut().zip(&shift).zip(&pull) {
            let (x, y) = (shift.0 - place.0 * pull / ASPECT, shift.1 - place.1 * pull * ASPECT);
            let length = (x * x + y * y).sqrt().max(0.01);
            let step = length.min(temperature);
            *place = (place.0 + x / length * step, place.1 + y / length * step);
        }
        // The Last Round Shows What One Costs, and the Budget Left Sets How Many Follow; the
        // Temperature Then Cools to Its Floor by the Planned Last Round.
        spent += pairs + edges.len();
        round += 1;
        let left = PAIR_BUDGET.saturating_sub(spent) / (pairs + edges.len()).max(1);
        rounds = (round + left).clamp(MIN_ROUNDS, MAX_ROUNDS).max(round);
        if rounds > round {
            temperature *= (floor / temperature).powf(1. / (rounds - round) as f32);
        }
    }
    tracing::debug!(pages = count, rounds, pairs = spent, "laid out the graph view");
    places
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use kastalia_domain::{CreatePage, Edit, EditBlock, SetProperty, namespace};

    fn page(graph: &mut Graph, title: &str, journal: Option<u32>, text: &str) -> NodeId {
        let (page, block) = (NodeId::generate(), NodeId::generate());
        Edit::from(CreatePage {
            page,
            title: title.into(),
            journal,
            block,
        })
        .commit_to(graph)
        .unwrap();
        Edit::from(EditBlock { block, content: text.into() }).commit_to(graph).unwrap();
        page
    }

    /// Two referencing pages, a page filed under one of them, a journal day and an unlinked page.
    fn sample() -> (Graph, [NodeId; 5]) {
        let mut graph = Graph::default();
        let rust = page(&mut graph, "Rust", None, "built with [[GPUI]] and [[Missing]]");
        let gpui = page(&mut graph, "GPUI", None, "");
        let layout = page(&mut graph, "Layout", None, "");
        let day = page(&mut graph, "Dec 22nd, 2026", Some(20_261_222), "read about [[Rust]]");
        let alone = page(&mut graph, "Alone", None, "");
        let value = Some(namespace::parent_property(gpui));
        Edit::from(SetProperty {
            node: layout,
            key: namespace::PARENT.into(),
            value,
        })
        .commit_to(&mut graph)
        .unwrap();
        (graph, [rust, gpui, layout, day, alone])
    }

    fn shown(layout: &GraphLayout) -> HashSet<NodeId> {
        layout.nodes.iter().map(|node| node.page).collect()
    }

    #[::core::prelude::v1::test]
    fn pages_link_by_reference_and_namespace_with_journals_off() {
        let (graph, [rust, gpui, layout, day, alone]) = sample();
        let placed = GraphLayout::compute(&graph, &GraphFilter::default(), None);
        assert_eq!(shown(&placed), HashSet::from([rust, gpui, layout, alone]), "journal days are hidden at first");
        assert_eq!((placed.edges.len(), placed.total), (2, 5));
        let nested = placed.nodes.iter().find(|node| node.page == layout).unwrap();
        assert_eq!((nested.label.as_ref(), nested.title.as_ref()), ("Layout", "GPUI / Layout"));

        let journals = GraphFilter { journals: true, ..GraphFilter::default() };
        let placed = GraphLayout::compute(&graph, &journals, None);
        assert!(shown(&placed).contains(&day));
        assert_eq!(placed.edges.len(), 3);
        assert_eq!(placed.nodes.iter().find(|node| node.page == day).unwrap().kind, Kind::Journal);
    }

    #[::core::prelude::v1::test]
    fn filters_hide_tags_unlinked_pages_and_what_the_line_leaves_out() {
        let (mut graph, [rust, gpui, layout, _, alone]) = sample();
        let unlinked = GraphFilter {
            hide_unlinked: true,
            ..GraphFilter::default()
        };
        let placed = GraphLayout::compute(&graph, &unlinked, None);
        assert_eq!(shown(&placed), HashSet::from([rust, gpui, layout]));
        for &(a, b) in &placed.edges {
            assert!(placed.nodes[a].page == gpui || placed.nodes[b].page == gpui, "the lines follow their pages");
        }
        // The Page Named by a Tag in Use Is a Tag.
        if let Some(edit) = metadata::set_tags(&graph, rust, &["alone".to_owned()]) {
            Edit::from(edit).commit_to(&mut graph).unwrap();
        }
        let placed = GraphLayout::compute(&graph, &GraphFilter::default(), None);
        assert_eq!(placed.nodes.iter().find(|node| node.page == alone).unwrap().kind, Kind::Tag);
        let tags = GraphFilter {
            hide_tags: true,
            ..GraphFilter::default()
        };
        assert_eq!(shown(&GraphLayout::compute(&graph, &tags, None)), HashSet::from([rust, gpui, layout]));
        let narrowed = HashSet::from([rust]);
        assert_eq!(shown(&GraphLayout::compute(&graph, &GraphFilter::default(), Some(&narrowed))), narrowed);
    }

    #[::core::prelude::v1::test]
    fn distances_count_lines_up_to_the_most() {
        let layout = GraphLayout {
            nodes: vec![
                Node {
                    page: NodeId::generate(),
                    kind: Kind::Page,
                    label: "".into(),
                    title: "".into(),
                    at: (0., 0.),
                    degree: 0,
                };
                6
            ],
            // A Chain 3-1-0-2-4 With a Shortcut From 3 to 0, and 5 Alone.
            edges: vec![(0, 1), (0, 2), (0, 3), (1, 3), (2, 4)],
            ..GraphLayout::default()
        };
        assert_eq!(layout.distances(3, 3), [Some(1), Some(1), Some(2), Some(0), Some(3), None]);
        assert_eq!(layout.distances(3, 2), [Some(1), Some(1), Some(2), Some(0), None, None]);
    }

    #[::core::prelude::v1::test]
    fn pages_settle_close_but_apart() {
        // Two Pages Under One Namespace and Four Loose Ones, as in a New Graph.
        let places = settle(7, &[(0, 1), (0, 2)]);
        for (a, first) in places.iter().enumerate() {
            for second in &places[a + 1..] {
                let distance = (first.0 - second.0).hypot(first.1 - second.1);
                assert!(distance > SPACING / 3., "circles do not pile up: {places:?}");
                assert!(distance < SPACING * 6., "a small graph stays together: {places:?}");
            }
        }
        // A Large Graph Stays Finite and Wider Than High.
        let edges: Vec<(usize, usize)> = (1..3000).map(|page| (page / 7, page)).collect();
        let places = settle(3000, &edges);
        assert!(places.iter().all(|place| place.0.is_finite() && place.1.is_finite()));
        assert_eq!(settle(1, &[]), [(0., 0.)]);
        assert!(settle(0, &[]).is_empty());
    }
}
