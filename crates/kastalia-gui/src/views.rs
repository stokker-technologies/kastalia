/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The sidebar's other destinations: all pages, tags, properties and a
// force-directed graph of pages and the references between them.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, HashMap};

// Third Party Imports
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, key};
use crate::components::{Chip, h_stack, page_name, v_stack, whole_name};
use crate::page::column;
use crate::theme::{Palette, mono_family, serif_family, ui};
use kastalia_domain::markup::normalize;
use kastalia_domain::{Graph, NodeId};

/* === Type Aliases === */

/// One node's value for a property, with the page it is on and that page's title.
type PropertyUse = (NodeId, Option<(NodeId, String)>, String);

/* === Constants === */

/// Pair interactions the graph layout may spend, and its round limits. Repulsion only reaches
/// nearby pages, so a round grows with the page count, and the floor stays cheap for large graphs.
const PAIR_BUDGET: usize = 1_200_000;
const MIN_ROUNDS: usize = 6;
const MAX_ROUNDS: usize = 240;

/// How far apart pages settle at least, and how many of those spacings repulsion reaches.
const MIN_SPACING: f32 = 6.;
const REACH: f32 = 2.;

/// The turn between successive starting positions, which spreads them evenly.
const GOLDEN_ANGLE: f32 = 2.399_963;

const GRAPH_WIDTH: f32 = 860.;
const GRAPH_HEIGHT: f32 = 620.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Page positions for the graph view, laid out once per workspace revision.
#[derive(Clone, Debug, Default)]
pub struct GraphLayout {
    pub nodes: Vec<(NodeId, SharedString, Point<f32>, usize)>,
    // Each node's kind, in the order of `nodes`.
    pub kinds: Vec<Kind>,
    pub edges: Vec<(usize, usize)>,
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
    /// Lays out every page with a simple spring embedding: references pull, all pages repel.
    pub fn compute(graph: &Graph) -> Self {
        let pages = graph.pages();
        let mut index: BTreeMap<String, usize> = BTreeMap::new();
        // Aliases Point at Their Page, So an Alias Never Draws a Circle of Its Own; Titles Win.
        for (position, id) in pages.iter().enumerate() {
            for alias in graph.node(*id).map(kastalia_domain::alias::aliases).unwrap_or_default() {
                index.insert(normalize(&alias), position);
            }
        }
        for (position, id) in pages.iter().enumerate() {
            if graph.node(*id).is_some() {
                index.insert(normalize(&graph.page_title(*id)), position);
            }
        }
        let positions_of: HashMap<NodeId, usize> = pages.iter().enumerate().map(|(position, id)| (*id, position)).collect();
        let mut edges: Vec<(usize, usize)> = graph
            .page_links()
            .into_iter()
            .filter_map(|(source, title)| {
                let from = *positions_of.get(&source)?;
                let to = *index.get(&normalize(&title))?;
                (from != to).then_some((from.min(to), from.max(to)))
            })
            .collect();
        edges.sort_unstable();
        edges.dedup();

        let count = pages.len().max(1) as f32;
        let (width, height) = (GRAPH_WIDTH - 80., GRAPH_HEIGHT - 80.);
        // Each Page Gets an Equal Share of the Canvas, So Large Graphs Pack Tighter Instead of Piling Up.
        let ideal = ((width * height) / count).sqrt().clamp(MIN_SPACING, 160.);
        // Pages Start Spread Evenly Over a Disc, Like Seeds in a Sunflower, So No Region Starts Crowded.
        let mut positions: Vec<Point<f32>> = (0..pages.len())
            .map(|position| {
                let angle = position as f32 * GOLDEN_ANGLE;
                let radius = 0.45 * width.min(height) * ((position as f32 + 0.5) / count).sqrt();
                point(width / 2. + radius * angle.cos(), height / 2. + radius * angle.sin())
            })
            .collect();
        // Pages Repel Only Within `reach`, Found Through a Grid of Cells That Size, So a Round Costs
        // About pages × Neighbours Instead of pages².
        let reach = REACH * ideal;
        let (columns, rows) = ((width / reach) as usize + 1, (height / reach) as usize + 1);
        let cell_of = |position: Point<f32>| {
            ((position.x / reach) as usize).min(columns - 1) + ((position.y / reach) as usize).min(rows - 1) * columns
        };
        let (mut rounds, mut round, mut spent) = (MAX_ROUNDS, 0, 0usize);
        let mut temperature = width / 8.;
        let floor = temperature * 0.01;
        let mut members: Vec<usize> = (0..positions.len()).collect();
        let mut starts = vec![0usize; columns * rows + 1];
        while round < rounds {
            // Bucket Pages by Cell: `members[starts[cell]..starts[cell + 1]]` Are the Pages in `cell`.
            starts.fill(0);
            for position in &positions {
                starts[cell_of(*position) + 1] += 1;
            }
            for cell in 0..columns * rows {
                starts[cell + 1] += starts[cell];
            }
            let mut next = starts.clone();
            for (page, position) in positions.iter().enumerate() {
                let cell = cell_of(*position);
                members[next[cell]] = page;
                next[cell] += 1;
            }
            let placed: Vec<Point<f32>> = members.iter().map(|&page| positions[page]).collect();
            // Each Cell Meets Itself and Four of Its Neighbours, So Every Nearby Pair Meets Once.
            let mut push = vec![point(0f32, 0f32); positions.len()];
            let mut pairs = 0usize;
            for cell in 0..columns * rows {
                let (column, row) = (cell % columns, cell / columns);
                let here = starts[cell]..starts[cell + 1];
                for (x, y) in
                    [(column, row), (column + 1, row), (column.wrapping_sub(1), row + 1), (column, row + 1), (column + 1, row + 1)]
                {
                    if x >= columns || y >= rows {
                        continue;
                    }
                    let near = y * columns + x;
                    for a in here.clone() {
                        let from = if near == cell { a + 1 } else { starts[near] };
                        pairs += starts[near + 1].saturating_sub(from);
                        for b in from..starts[near + 1] {
                            let delta = placed[a] - placed[b];
                            let square = delta.x * delta.x + delta.y * delta.y;
                            if square > reach * reach {
                                continue;
                            }
                            // The Push Is ideal² / distance Along the Unit Vector Between the Two.
                            let force = ideal * ideal / square.max(0.25);
                            let shove = point(delta.x * force, delta.y * force);
                            push[a] += shove;
                            push[b] -= shove;
                        }
                    }
                }
            }
            let mut shift = vec![point(0f32, 0f32); positions.len()];
            for (slot, &page) in members.iter().enumerate() {
                shift[page] = push[slot];
            }
            for &(a, b) in &edges {
                let delta = positions[a] - positions[b];
                let distance = (delta.x * delta.x + delta.y * delta.y).sqrt().max(0.5);
                let force = distance * distance / ideal;
                let pull = point(delta.x / distance * force, delta.y / distance * force);
                shift[a] -= pull;
                shift[b] += pull;
            }
            for (position, shift) in positions.iter_mut().zip(&shift) {
                // A Weak Pull to the Centre Keeps Unlinked Pages From Drifting to the Edge.
                let centre = point(width / 2. - position.x, height / 2. - position.y);
                let shift = point(shift.x + centre.x * 0.02 * ideal, shift.y + centre.y * 0.02 * ideal);
                let length = (shift.x * shift.x + shift.y * shift.y).sqrt().max(0.01);
                let step = length.min(temperature);
                position.x = (position.x + shift.x / length * step).clamp(0., width);
                position.y = (position.y + shift.y / length * step).clamp(0., height);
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
        // Springs and Nearby Repulsion Settle Into a Cloud of Their Own Size; It Is Stretched to Fill the Canvas.
        let (low, high) = positions.iter().fold((point(f32::MAX, f32::MAX), point(f32::MIN, f32::MIN)), |(low, high), position| {
            (point(low.x.min(position.x), low.y.min(position.y)), point(high.x.max(position.x), high.y.max(position.y)))
        });
        let span = point((high.x - low.x).max(1.), (high.y - low.y).max(1.));
        if positions.len() > 1 {
            for position in &mut positions {
                *position = point((position.x - low.x) / span.x * width, (position.y - low.y) / span.y * height);
            }
        }
        tracing::debug!(pages = pages.len(), rounds, pairs = spent, "laid out the graph view");

        let mut degree = vec![0usize; pages.len()];
        for &(a, b) in &edges {
            degree[a] += 1;
            degree[b] += 1;
        }
        let tags: std::collections::HashSet<String> = graph.tags().into_iter().map(|(title, _)| normalize(&title)).collect();
        let kinds = pages
            .iter()
            .map(|id| match graph.node(*id) {
                Some(node) if node.journal.is_some() => Kind::Journal,
                Some(_) if tags.contains(&normalize(&graph.page_title(*id))) => Kind::Tag,
                _ => Kind::Page,
            })
            .collect();
        let nodes = pages
            .iter()
            .zip(positions)
            .zip(degree)
            .map(|((id, position), degree)| {
                let title = graph.node(*id).map(|_| SharedString::from(graph.display_title(*id))).unwrap_or_default();
                (*id, title, point(position.x + 40., position.y + 40.), degree)
            })
            .collect();
        Self { nodes, kinds, edges }
    }
}

impl Outliner {
    pub(crate) fn render_tags(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let tags = self.derived.tags(&self.workspace);
        column(cx)
            .pt_10()
            .child(heading("Tags", &format!("{} tags", tags.len())))
            .when(tags.is_empty(), |page| page.child(empty("Write #tag in a block to file it under a tag.", &palette)))
            .child(div().flex().flex_row().flex_wrap().gap_2().children(tags.iter().map(|(title, count)| {
                let target = title.clone();
                Chip::new(SharedString::from(format!("tag-{title}")), format!("#{title}"), *count).on_click(
                    cx.listener(move |this, event: &ClickEvent, window, cx| this.open_title(&target, event.modifiers().shift, window, cx)),
                )
            })))
    }

    pub(crate) fn render_properties(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let keys = self.workspace.read(|graph| {
            // Each Use With the Page It Is On, Which the Row Links To.
            let mut keys: BTreeMap<String, Vec<PropertyUse>> = BTreeMap::new();
            for (id, node) in &graph.nodes {
                // The Page the Typst Files Sync On Is Not the Person's.
                if graph.is_project(*id) {
                    continue;
                }
                let page = graph.page_of(*id).and_then(|page| graph.node(page).is_some().then(|| (page, graph.display_title(page))));
                // A Member of a Multi-Valued Property, Such as One Time Log Entry, Is Listed Under Its Key.
                for (name, property) in node.visible_properties() {
                    let name = name.split_once('/').map_or(name.as_str(), |(key, _)| key);
                    keys.entry(name.to_owned()).or_default().push((*id, page.clone(), property.value.clone()));
                }
            }
            keys
        });
        column(cx)
            .pt_10()
            .child(heading("Properties", &format!("{} keys", keys.len())))
            .when(keys.is_empty(), |page| {
                page.child(empty("Add an attribute to a page in its Page Settings, from the cog beside its title.", &palette))
            })
            .children(keys.into_iter().map(|(name, uses)| {
                v_stack()
                    .pb_5()
                    .gap_1()
                    .child(
                        h_stack()
                            .gap_2()
                            .child(div().font_family(mono_family()).text_size(ui(13.)).child(name.clone()))
                            .child(numeral(uses.len(), &palette)),
                    )
                    .children(uses.into_iter().filter_map(|(id, page, value)| {
                        let (page, title) = page?;
                        Some(
                            h_stack()
                                .id(SharedString::from(format!("use-{name}-{id}")))
                                .gap_3()
                                .pl_3()
                                .text_size(ui(14.))
                                .cursor_pointer()
                                .hover(|row| row.bg(palette.plate))
                                .child(div().w(px(220.)).truncate().text_color(palette.link).child(title))
                                .child(div().text_color(palette.muted).child(value))
                                .on_click(cx.listener(move |this, _, window, cx| this.open(page, window, cx))),
                        )
                    }))
            }))
    }

    pub(crate) fn render_graph(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let layout = self.derived.graph_layout(&self.workspace);
        let radius = |degree: usize| (8. + (degree as f32).sqrt() * 4.) / 2.;
        let colour = |kind: Kind| match kind {
            Kind::Journal => palette.journal,
            Kind::Page => palette.page,
            Kind::Tag => palette.tag,
        };
        // Hovering a Node Lights It and Its Neighbours and Dims the Rest.
        let hovered = self.graph_hover.filter(|&node| node < layout.nodes.len());
        let mut lit = vec![hovered.is_none(); layout.nodes.len()];
        if let Some(node) = hovered {
            lit[node] = true;
            for &(a, b) in &layout.edges {
                if a == node {
                    lit[b] = true;
                } else if b == node {
                    lit[a] = true;
                }
            }
        }
        let edges: Vec<(Point<f32>, Point<f32>, Hsla)> = layout
            .edges
            .iter()
            .filter_map(|&(a, b)| {
                let (from, to) = (layout.nodes[a].2, layout.nodes[b].2);
                let delta = to - from;
                let length = (delta.x * delta.x + delta.y * delta.y).sqrt();
                let (start, end) = (radius(layout.nodes[a].3) + 1., radius(layout.nodes[b].3) + 1.);
                // Lines End at Each Circle's Edge; Overlapping Circles Need None.
                (length > start + end).then(|| {
                    let unit = point(delta.x / length, delta.y / length);
                    let touches = hovered.is_some_and(|node| node == a || node == b);
                    let tint = match (hovered, touches) {
                        (Some(_), true) => colour(layout.kinds[if hovered == Some(a) { a } else { b }]).opacity(0.9),
                        (Some(_), false) => palette.faint.opacity(0.15),
                        (None, _) => palette.faint.opacity(0.6),
                    };
                    (point(from.x + unit.x * start, from.y + unit.y * start), point(to.x - unit.x * end, to.y - unit.y * end), tint)
                })
            })
            .collect();
        let current = self.shown_page();
        let legend = |kind: Kind, caption: &'static str| {
            h_stack()
                .gap_1p5()
                .child(div().size(px(8.)).rounded_full().bg(colour(kind)))
                .child(div().text_size(ui(12.)).text_color(palette.muted).child(caption))
        };
        v_stack()
            .w_full()
            .px_8()
            .pt_10()
            .pb_10()
            .child(
                div()
                    .max_w(px(GRAPH_WIDTH))
                    .mx_auto()
                    .w_full()
                    .child(heading("Graph View", &format!("{} pages, {} links", layout.nodes.len(), layout.edges.len()))),
            )
            .child(
                h_stack()
                    .mx_auto()
                    .w(px(GRAPH_WIDTH))
                    .pb_2()
                    .gap_4()
                    .child(legend(Kind::Page, "Pages"))
                    .child(legend(Kind::Journal, "Journals"))
                    .child(legend(Kind::Tag, "Tags")),
            )
            .child(
                div()
                    .relative()
                    .mx_auto()
                    .w(px(GRAPH_WIDTH))
                    .h(px(GRAPH_HEIGHT))
                    .rounded(px(2.))
                    .border_1()
                    .border_color(palette.rule)
                    .bg(palette.sidebar)
                    .overflow_hidden()
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, (), window, _| {
                                for (from, to, tint) in &edges {
                                    let mut path = PathBuilder::stroke(px(1.));
                                    path.move_to(bounds.origin + point(px(from.x), px(from.y)));
                                    path.line_to(bounds.origin + point(px(to.x), px(to.y)));
                                    if let Ok(path) = path.build() {
                                        window.paint_path(path, *tint);
                                    }
                                }
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .children(layout.nodes.iter().enumerate().map(|(index, &(id, ref title, position, degree))| {
                        let size = radius(degree) * 2.;
                        let fill = colour(layout.kinds[index]);
                        let dim = !lit[index];
                        let focused = current == Some(id) || hovered == Some(index);
                        div()
                            .id(("node", key(id)))
                            .absolute()
                            .left(px(position.x - 70.))
                            .top(px(position.y - size / 2.))
                            .w(px(140.))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_0p5()
                            .cursor_pointer()
                            .when(dim, |node| node.opacity(0.25))
                            .when_some(whole_name(title), |node, whole| node.tooltip(whole))
                            .child(
                                div().size(px(size)).rounded_full().bg(fill).when(focused, |dot| dot.border_2().border_color(palette.ink)),
                            )
                            // Labels Sit Above the Lines on the Canvas Colour, So No Line Crosses Text.
                            .child(
                                page_name(title.clone())
                                    .px_1()
                                    .rounded(px(2.))
                                    .bg(palette.sidebar)
                                    .text_size(ui(11.5))
                                    .text_color(if focused { palette.ink } else { palette.muted })
                                    .max_w(px(140.)),
                            )
                            .on_hover(cx.listener(move |this, hovering: &bool, _, cx| {
                                let next = if *hovering { Some(index) } else { this.graph_hover.filter(|&node| node != index) };
                                if next != this.graph_hover {
                                    this.graph_hover = next;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                                if event.modifiers().shift {
                                    this.open_aside(id, cx);
                                } else {
                                    this.open(id, window, cx);
                                }
                            }))
                    })),
            )
    }
}

/* === Public Functions === */

/* === Private Functions === */

pub(crate) fn heading(title: &str, caption: &str) -> Div {
    h_stack()
        .pb_6()
        .gap_3()
        // Centered on the Title, Since Text Baselines of Two Sizes Do Not Line Up in a Flex Row Here.
        .items_center()
        .child(div().font_family(serif_family()).text_size(ui(30.)).font_weight(FontWeight::SEMIBOLD).child(title.to_owned()))
        .child(div().font_family(mono_family()).text_size(ui(12.)).opacity(0.6).child(caption.to_owned()))
}

fn numeral(value: usize, palette: &Palette) -> Div {
    div().w(px(90.)).font_family(mono_family()).text_size(ui(12.5)).text_color(palette.muted).child(value.to_string())
}

pub(crate) fn empty(text: &str, palette: &Palette) -> Div {
    div().py_4().text_size(ui(14.)).text_color(palette.faint).child(text.to_owned())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use kastalia_domain::{CreatePage, Edit, EditBlock, Kind};

    #[::core::prelude::v1::test]
    fn layout_places_every_page_and_links_referencing_pages() {
        let mut graph = Graph::default();
        let ids = [(); 6].map(|()| NodeId::generate());
        for (index, title) in ["Rust", "GPUI"].into_iter().enumerate() {
            Edit::from(CreatePage {
                page: ids[index * 2],
                title: title.into(),
                journal: None,
                block: ids[index * 2 + 1],
            })
            .commit_to(&mut graph)
            .unwrap();
        }
        Edit::from(EditBlock {
            block: ids[1],
            content: "built with [[GPUI]] and [[Missing]]".into(),
        })
        .commit_to(&mut graph)
        .unwrap();
        let layout = GraphLayout::compute(&graph);
        assert_eq!(layout.nodes.len(), 2);
        assert_eq!(layout.edges.len(), 1);
        assert_eq!(layout.kinds, vec![super::Kind::Page; 2], "neither page is a journal day or a tag");
        assert!(layout.nodes.iter().all(|(_, _, position, _)| position.x <= GRAPH_WIDTH && position.y <= GRAPH_HEIGHT));
        assert!(graph.nodes.values().any(|node| node.kind == Kind::Page));
    }
}
