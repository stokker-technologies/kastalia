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
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, key};
use crate::components::{Chip, h_stack, icon, label, v_stack};
use crate::derived::PageRow;
use crate::page::column;
use crate::theme::{MONO, Palette, SLAB, ui};
use kastalia_domain::markup::normalize;
use kastalia_domain::{Graph, NodeId};

/* === Type Aliases === */

/// One node's value for a property, with the page it is on and that page's title.
type PropertyUse = (NodeId, Option<(NodeId, String)>, String);

/* === Constants === */

/// Pair interactions the graph layout may spend, and its round limits.
const PAIR_BUDGET: f32 = 2_400_000.;
const MIN_ROUNDS: f32 = 12.;
const MAX_ROUNDS: f32 = 240.;

const GRAPH_WIDTH: f32 = 860.;
const GRAPH_HEIGHT: f32 = 620.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Page positions for the graph view, laid out once per graph change.
#[derive(Clone, Debug, Default)]
pub struct GraphLayout {
    pub nodes: Vec<(NodeId, String, Point<f32>, usize)>,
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
        let index: BTreeMap<String, usize> =
            pages.iter().enumerate().filter_map(|(position, id)| graph.node(*id).map(|node| (normalize(&node.title), position))).collect();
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
        let ideal = ((width * height) / count).sqrt().clamp(40., 160.);
        let mut positions: Vec<Point<f32>> = (0..pages.len())
            .map(|position| {
                let angle = position as f32 / count * std::f32::consts::TAU;
                let radius = 0.35 * width.min(height) * (0.6 + 0.4 * ((position * 7 % 11) as f32 / 11.));
                point(width / 2. + radius * angle.cos(), height / 2. + radius * angle.sin())
            })
            .collect();
        // Repulsion Is Quadratic, So Large Graphs Get Fewer Rounds Within the Same Pair Budget.
        let rounds = (PAIR_BUDGET / (count * count)).clamp(MIN_ROUNDS, MAX_ROUNDS) as usize;
        let cooling = 0.01_f32.powf(1. / rounds as f32);
        let mut temperature = width / 8.;
        for _ in 0..rounds {
            let mut shift = vec![point(0f32, 0f32); positions.len()];
            for a in 0..positions.len() {
                for b in (a + 1)..positions.len() {
                    let delta = positions[a] - positions[b];
                    let distance = (delta.x * delta.x + delta.y * delta.y).sqrt().max(0.5);
                    let force = ideal * ideal / distance;
                    let push = point(delta.x / distance * force, delta.y / distance * force);
                    shift[a] += push;
                    shift[b] -= push;
                }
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
            temperature *= cooling;
        }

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
                Some(node) if tags.contains(&normalize(&node.title)) => Kind::Tag,
                _ => Kind::Page,
            })
            .collect();
        let nodes = pages
            .iter()
            .zip(positions)
            .zip(degree)
            .map(|((id, position), degree)| {
                let title = graph.node(*id).map(|node| node.title.clone()).unwrap_or_default();
                (*id, title, point(position.x + 40., position.y + 40.), degree)
            })
            .collect();
        Self { nodes, kinds, edges }
    }
}

impl Outliner {
    /// Every page: named pages as a tree of namespaces, each folded until opened, then journals.
    pub(crate) fn render_all_pages(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let pages = self.derived.pages(&self.workspace);
        let hierarchy = self.derived.hierarchy(&self.workspace);
        let by_id: HashMap<NodeId, &PageRow> = pages.iter().map(|row| (row.id, row)).collect();
        let tree = hierarchy.rows(|page| self.expanded_pages.contains(&page));
        let journals = pages.iter().filter(|row| row.journal).map(|row| (row.id, 0));
        column()
            .pt_10()
            .child(heading("All Pages", &format!("{} pages", pages.len())))
            .child(
                h_stack()
                    .px_2()
                    .pb_1()
                    .border_b_1()
                    .border_color(palette.rule)
                    .child(div().flex_1().child(label("Title", &palette)))
                    .child(div().w(px(90.)).child(label("Blocks", &palette)))
                    .child(div().w(px(90.)).child(label("References", &palette))),
            )
            .children(tree.into_iter().chain(journals).filter_map(|(id, depth)| {
                let page = by_id.get(&id)?;
                let children = hierarchy.children_of(id).len();
                let open = self.expanded_pages.contains(&id);
                let twisty = div().id(("page-fold", key(id))).w(ui(16.)).flex_shrink_0().when(children > 0, |twisty| {
                    twisty.cursor_pointer().child(icon(if open { "chevron-down" } else { "chevron-right" }, palette.muted, 14.)).on_click(
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if !this.expanded_pages.remove(&id) {
                                this.expanded_pages.insert(id);
                            }
                            cx.notify();
                        }),
                    )
                });
                Some(
                    h_stack()
                        .id(("page-row", key(id)))
                        .px_2()
                        .h(px(34.))
                        .border_b_1()
                        .border_color(palette.rule)
                        .cursor_pointer()
                        .hover(|row| row.bg(palette.plate))
                        .child(
                            h_stack()
                                .flex_1()
                                .min_w_0()
                                .gap_2()
                                .pl(ui(18. * depth as f32))
                                .child(twisty)
                                .child(icon(if page.journal { "calendar-days" } else { "file-text" }, palette.faint, 14.))
                                .child(div().truncate().child(page.short.clone()))
                                .when(children > 0, |row| {
                                    row.child(div().text_size(ui(12.)).text_color(palette.faint).child(children.to_string()))
                                }),
                        )
                        .child(numeral(page.blocks, &palette))
                        .child(numeral(page.references, &palette))
                        .on_click(self.opener(id, cx))
                        .context_menu(self.page_menu(id, cx)),
                )
            }))
    }

    pub(crate) fn render_tags(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let tags = self.derived.tags(&self.workspace);
        column()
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
                let page = graph.page_of(*id).and_then(|page| Some((page, graph.node(page)?.title.clone())));
                // A Member of a Multi-Valued Property, Such as One Time Log Entry, Is Listed Under Its Key.
                for (name, property) in &node.properties {
                    let name = name.split_once('/').map_or(name.as_str(), |(key, _)| key);
                    keys.entry(name.to_owned()).or_default().push((*id, page.clone(), property.value.clone()));
                }
            }
            keys
        });
        column()
            .pt_10()
            .child(heading("Properties", &format!("{} keys", keys.len())))
            .when(keys.is_empty(), |page| page.child(empty("Add a property under a page title, written as key: value.", &palette)))
            .children(keys.into_iter().map(|(name, uses)| {
                v_stack()
                    .pb_5()
                    .gap_1()
                    .child(
                        h_stack()
                            .gap_2()
                            .child(div().font_family(MONO).text_size(ui(13.)).child(name.clone()))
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
        let layout = self.layout.clone().unwrap_or_default();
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
        let current = match self.route {
            crate::app::Route::Page(page) => Some(page),
            _ => None,
        };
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
                    .children(layout.nodes.into_iter().enumerate().map(|(index, (id, title, position, degree))| {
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
                            .child(
                                div().size(px(size)).rounded_full().bg(fill).when(focused, |dot| dot.border_2().border_color(palette.ink)),
                            )
                            // Labels Sit Above the Lines on the Canvas Colour, So No Line Crosses Text.
                            .child(
                                div()
                                    .px_1()
                                    .rounded(px(2.))
                                    .bg(palette.sidebar)
                                    .text_size(ui(11.5))
                                    .text_color(if focused { palette.ink } else { palette.muted })
                                    .truncate()
                                    .max_w(px(140.))
                                    .child(title),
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
        .child(div().font_family(SLAB).text_size(ui(30.)).font_weight(FontWeight::SEMIBOLD).child(title.to_owned()))
        .child(div().font_family(MONO).text_size(ui(12.)).opacity(0.6).child(caption.to_owned()))
}

fn numeral(value: usize, palette: &Palette) -> Div {
    div().w(px(90.)).font_family(MONO).text_size(ui(12.5)).text_color(palette.muted).child(value.to_string())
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
