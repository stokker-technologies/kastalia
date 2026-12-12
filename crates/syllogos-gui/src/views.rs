/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The sidebar's other destinations: all pages, tags, properties, a flashcards placeholder and a
// force-directed graph of pages and the references between them.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;

// Third Party Imports
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, key};
use crate::page::column;
use crate::sidebar::{h_stack, icon, label, v_stack};
use crate::theme::{MONO, Palette, SLAB};
use syllogos_domain::markup::normalize;
use syllogos_domain::{Graph, NodeId};

/* === Constants === */

const GRAPH_WIDTH: f32 = 860.;
const GRAPH_HEIGHT: f32 = 620.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Page positions for the graph view, laid out once per graph change.
#[derive(Clone, Debug, Default)]
pub struct GraphLayout {
    pub nodes: Vec<(NodeId, String, Point<f32>, usize)>,
    pub edges: Vec<(usize, usize)>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl GraphLayout {
    /// Lays out every page with a simple spring embedding: references pull, all pages repel.
    pub fn compute(graph: &Graph) -> Self {
        let pages = graph.pages();
        let index: BTreeMap<String, usize> =
            pages.iter().enumerate().filter_map(|(position, id)| graph.node(*id).map(|node| (normalize(&node.title), position))).collect();
        let mut edges: Vec<(usize, usize)> = graph
            .page_links()
            .into_iter()
            .filter_map(|(source, title)| {
                let from = pages.iter().position(|page| *page == source)?;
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
        let mut temperature = width / 8.;
        for _ in 0..240 {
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
            temperature *= 0.97;
        }

        let mut degree = vec![0usize; pages.len()];
        for &(a, b) in &edges {
            degree[a] += 1;
            degree[b] += 1;
        }
        let nodes = pages
            .iter()
            .zip(positions)
            .zip(degree)
            .map(|((id, position), degree)| {
                let title = graph.node(*id).map(|node| node.title.clone()).unwrap_or_default();
                (*id, title, point(position.x + 40., position.y + 40.), degree)
            })
            .collect();
        Self { nodes, edges }
    }
}

impl Outliner {
    pub(crate) fn render_all_pages(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let graph = self.workspace.graph();
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for (_, title) in graph.page_links() {
            *counts.entry(normalize(&title)).or_default() += 1;
        }
        let mut pages: Vec<_> = graph.pages().into_iter().filter_map(|id| graph.node(id).map(|node| (id, node))).collect();
        pages.sort_by_key(|(_, node)| (node.journal.is_some(), normalize(&node.title)));
        column()
            .pt_10()
            .child(heading("All pages", &format!("{} pages", pages.len())))
            .child(
                h_stack()
                    .px_2()
                    .pb_1()
                    .border_b_1()
                    .border_color(palette.rule)
                    .child(div().flex_1().child(label("title", &palette)))
                    .child(div().w(px(90.)).child(label("blocks", &palette)))
                    .child(div().w(px(90.)).child(label("references", &palette))),
            )
            .children(pages.into_iter().map(|(id, node)| {
                let references = counts.get(&normalize(&node.title)).copied().unwrap_or_default();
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
                            .gap_2()
                            .child(icon(if node.journal.is_some() { "calendar-days" } else { "file-text" }, palette.faint, 14.))
                            .child(node.title.clone()),
                    )
                    .child(numeral(graph.block_count(id), &palette))
                    .child(numeral(references, &palette))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if event.modifiers().shift {
                            this.open_aside(id, cx);
                        } else {
                            this.open(id, window, cx);
                        }
                    }))
            }))
    }

    pub(crate) fn render_tags(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let tags = self.workspace.graph().tags();
        column()
            .pt_10()
            .child(heading("Tags", &format!("{} tags", tags.len())))
            .when(tags.is_empty(), |page| page.child(empty("Write #tag in a block to file it under a tag.", &palette)))
            .child(div().flex().flex_row().flex_wrap().gap_2().children(tags.into_iter().map(|(title, count)| {
                let target = title.clone();
                h_stack()
                    .id(SharedString::from(format!("tag-{title}")))
                    .gap_2()
                    .px_3()
                    .py_1()
                    .rounded(px(2.))
                    .border_1()
                    .border_color(palette.rule)
                    .cursor_pointer()
                    .hover(|tag| tag.bg(palette.plate))
                    .child(div().text_color(palette.bronze).child(format!("#{title}")))
                    .child(div().font_family(MONO).text_xs().text_color(palette.faint).child(count.to_string()))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.open_title(&target, event.modifiers().shift, window, cx)
                    }))
            })))
    }

    pub(crate) fn render_properties(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let graph = self.workspace.graph();
        let mut keys: BTreeMap<String, Vec<(NodeId, String)>> = BTreeMap::new();
        for (id, node) in &graph.nodes {
            for (name, property) in &node.properties {
                keys.entry(name.clone()).or_default().push((*id, property.value.clone()));
            }
        }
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
                            .child(div().font_family(MONO).text_size(px(13.)).child(name.clone()))
                            .child(numeral(uses.len(), &palette)),
                    )
                    .children(uses.into_iter().filter_map(|(id, value)| {
                        let page = graph.page_of(id)?;
                        let title = graph.node(page)?.title.clone();
                        Some(
                            h_stack()
                                .id(SharedString::from(format!("use-{name}-{id}")))
                                .gap_3()
                                .pl_3()
                                .text_size(px(14.))
                                .cursor_pointer()
                                .hover(|row| row.bg(palette.plate))
                                .child(div().w(px(220.)).truncate().text_color(palette.link).child(title))
                                .child(div().text_color(palette.muted).child(value))
                                .on_click(cx.listener(move |this, _, window, cx| this.open(page, window, cx))),
                        )
                    }))
            }))
    }

    pub(crate) fn render_flashcards(&self) -> impl IntoElement {
        let palette = self.palette;
        column().pt_10().child(heading("Flashcards", "not yet available")).child(empty(
            "Spaced-repetition review of blocks tagged #card will live here. Tag blocks now and they will be ready.",
            &palette,
        ))
    }

    pub(crate) fn render_graph(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let layout = self.layout.clone().unwrap_or_default();
        let edges: Vec<(Point<f32>, Point<f32>)> = layout.edges.iter().map(|&(a, b)| (layout.nodes[a].2, layout.nodes[b].2)).collect();
        let rule = palette.faint.opacity(0.6);
        let current = match self.route {
            crate::app::Route::Page(page) => Some(page),
            _ => None,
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
                    .child(heading("Graph view", &format!("{} pages, {} links", layout.nodes.len(), layout.edges.len()))),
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
                                for (from, to) in &edges {
                                    let mut path = PathBuilder::stroke(px(1.));
                                    path.move_to(bounds.origin + point(px(from.x), px(from.y)));
                                    path.line_to(bounds.origin + point(px(to.x), px(to.y)));
                                    if let Ok(path) = path.build() {
                                        window.paint_path(path, rule);
                                    }
                                }
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .children(layout.nodes.into_iter().map(|(id, title, position, degree)| {
                        let size = 8. + (degree as f32).sqrt() * 4.;
                        let accent = current == Some(id) || degree > 2;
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
                            .group("node")
                            .child(
                                div()
                                    .size(px(size))
                                    .rounded_full()
                                    .bg(if accent { palette.accent } else { palette.ink.opacity(0.7) })
                                    .group_hover("node", |dot| dot.bg(palette.link)),
                            )
                            .child(div().text_size(px(11.5)).text_color(palette.muted).truncate().max_w(px(140.)).child(title))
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

fn heading(title: &str, caption: &str) -> Div {
    h_stack()
        .pb_6()
        .gap_3()
        .items_baseline()
        .child(div().font_family(SLAB).text_size(px(30.)).font_weight(FontWeight::SEMIBOLD).child(title.to_owned()))
        .child(div().font_family(MONO).text_size(px(12.)).opacity(0.6).child(caption.to_owned()))
}

fn numeral(value: usize, palette: &Palette) -> Div {
    div().w(px(90.)).font_family(MONO).text_size(px(12.5)).text_color(palette.muted).child(value.to_string())
}

fn empty(text: &str, palette: &Palette) -> Div {
    div().py_4().text_size(px(14.)).text_color(palette.faint).child(text.to_owned())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use syllogos_domain::{CreatePage, Edit, EditBlock, Kind};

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
        assert!(layout.nodes.iter().all(|(_, _, position, _)| position.x <= GRAPH_WIDTH && position.y <= GRAPH_HEIGHT));
        assert!(graph.nodes.values().any(|node| node.kind == Kind::Page));
    }
}
