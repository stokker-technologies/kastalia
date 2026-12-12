/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Pages: a centred column with a large title, the page's properties, the outline with nesting guides
// and hover arrows, then collapsible linked and unlinked references. The journals stream and the
// right sidebar reuse the same outline. A block renders and edits with the same font, size, line
// height and insets, so starting to edit never moves its text.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::component::Sizable;
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Caret, JOURNAL_DAYS, Outliner, Route, key};
use crate::sidebar::{h_stack, icon, label, v_stack};
use crate::text::{self, Hit, Rendered};
use crate::theme::{LINE_HEIGHT, MONO, SLAB, TEXT_SIZE};
use syllogos_domain::NodeId;
use syllogos_domain::graph::FAVORITE;

/* === Constants === */

/// The width of one nesting level; the arrow and bullet slots together.
const INDENT: f32 = 26.;
const ARROW: f32 = 16.;
const BULLET: f32 = 18.;

/// The readable column width of a page.
const COLUMN: f32 = 780.;

const RIGHT_WIDTH: f32 = 400.;
/// Horizontal text inset of a medium gpui-component multi-line editor.
const EDITOR_INSET_X: f32 = 10.;
/// Vertical text inset of a medium gpui-component multi-line editor.
const EDITOR_INSET_Y: f32 = 8.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    pub(crate) fn render_main(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let body: AnyElement = match self.route {
            Route::Journals => self.render_journals(cx).into_any_element(),
            Route::Page(page) => self.render_page(page, cx).into_any_element(),
            Route::Pages => self.render_all_pages(cx).into_any_element(),
            Route::Tags => self.render_tags(cx).into_any_element(),
            Route::Properties => self.render_properties(cx).into_any_element(),
            Route::Flashcards => self.render_flashcards().into_any_element(),
            Route::Graph => self.render_graph(cx).into_any_element(),
        };
        v_stack()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(self.render_toolbar(cx))
            .child(div().id("main").flex_1().min_h_0().overflow_y_scroll().child(body))
            .when_some(self.status.clone(), |main, status| {
                main.child(
                    h_stack()
                        .px_4()
                        .py_1p5()
                        .gap_2()
                        .border_t_1()
                        .border_color(palette.rule)
                        .text_size(px(13.))
                        .text_color(palette.danger)
                        .child(label("note", &palette))
                        .child(status_text(status)),
                )
            })
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let reversals = self.workspace.reversals().ok();
        let undoable = reversals.as_ref().is_some_and(|reversals| reversals.undoable);
        let redoable = reversals.as_ref().is_some_and(|reversals| reversals.redoable);
        let where_ = match self.route {
            Route::Journals => "journals".to_owned(),
            Route::Page(page) => self.workspace.graph().node(page).map(|node| node.title.clone()).unwrap_or_default(),
            Route::Pages => "all pages".to_owned(),
            Route::Tags => "tags".to_owned(),
            Route::Properties => "properties".to_owned(),
            Route::Flashcards => "flashcards".to_owned(),
            Route::Graph => "graph view".to_owned(),
        };
        h_stack()
            .h(px(40.))
            .px_4()
            .gap_1()
            .flex_shrink_0()
            .child(div().flex_1().truncate().child(label(&format!("{} / {where_}", self.graph_name), &palette)))
            .child(tool("undo", "undo-2", undoable, &palette).on_click(cx.listener(|this, _, window, cx| this.history(true, window, cx))))
            .child(tool("redo", "redo-2", redoable, &palette).on_click(cx.listener(|this, _, window, cx| this.history(false, window, cx))))
            .child(tool("right-toggle", "panel-right", true, &palette).on_click(cx.listener(|this, _, _, cx| this.toggle_right(cx))))
    }

    /// One page in the main column.
    fn render_page(&self, page: NodeId, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let graph = self.workspace.graph();
        let Some(node) = graph.node(page) else { return column().child("This page no longer exists.") };
        let favorite = graph.favorites().contains(&page);
        let properties: Vec<_> =
            node.properties.iter().filter(|(key, _)| key.as_str() != FAVORITE).map(|(key, value)| (key.clone(), value.clone())).collect();
        column()
            .pt_10()
            .child(
                h_stack()
                    .group("title")
                    .gap_3()
                    .pb_2()
                    .child(
                        div()
                            .font_family(SLAB)
                            .text_size(px(34.))
                            .line_height(px(44.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(node.title.clone()),
                    )
                    .child(
                        div()
                            .id("favorite")
                            .cursor_pointer()
                            .when(!favorite, |star| star.opacity(0.).group_hover("title", |style| style.opacity(1.)))
                            .child(icon("star", if favorite { palette.bronze } else { palette.faint }, 18.))
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle_favorite(page, cx))),
                    ),
            )
            .child(
                v_stack()
                    .pb_4()
                    .gap_0p5()
                    .children(properties.into_iter().map(|(name, property)| {
                        let removed = name.clone();
                        h_stack()
                            .id(SharedString::from(format!("property-{name}")))
                            .group("property")
                            .gap_3()
                            .text_size(px(14.))
                            .child(div().w(px(120.)).font_family(MONO).text_size(px(12.5)).text_color(palette.muted).child(name))
                            .child(div().flex_1().child(property.value))
                            .child(
                                div()
                                    .id("remove")
                                    .cursor_pointer()
                                    .opacity(0.)
                                    .group_hover("property", |style| style.opacity(1.))
                                    .child(icon("x", palette.faint, 13.))
                                    .on_click(cx.listener(move |this, _, _, cx| this.remove_property(page, removed.clone(), cx))),
                            )
                    }))
                    .child(div().w(px(320.)).pt_1().child(Input::new(&self.new_property).small().appearance(false).text_size(px(13.)))),
            )
            .child(div().h_px().bg(palette.rule).mb_3())
            .child(self.render_outline(page, cx))
            .child(self.render_references(page, cx))
    }

    /// Today and earlier journal days, newest first, as one stream.
    fn render_journals(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let graph = self.workspace.graph();
        let days: Vec<_> = graph.journals().into_iter().take(JOURNAL_DAYS).collect();
        column().pt_10().children(days.into_iter().enumerate().filter_map(|(index, page)| {
            let title = graph.node(page)?.title.clone();
            Some(
                v_stack()
                    .id(("journal", key(page)))
                    .when(index > 0, |day| day.mt_8().pt_8().border_t_1().border_color(palette.rule))
                    .child(
                        div()
                            .id("title")
                            .pb_3()
                            .font_family(SLAB)
                            .text_size(px(26.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|title| title.text_color(palette.link))
                            .child(title)
                            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                                if event.modifiers().shift {
                                    this.open_aside(page, cx);
                                } else {
                                    this.open(page, window, cx);
                                }
                            })),
                    )
                    .child(self.render_outline(page, cx)),
            )
        }))
    }

    /// The blocks of `page`, or a prompt to add the first one.
    pub(crate) fn render_outline(&self, page: NodeId, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let visible = self.workspace.graph().visible(page);
        if visible.is_empty() {
            return v_stack().id(("outline", key(page))).child(
                div()
                    .id("add")
                    .pl(px(ARROW + BULLET + 4.))
                    .text_size(px(TEXT_SIZE))
                    .line_height(px(LINE_HEIGHT))
                    .text_color(palette.faint)
                    .cursor_text()
                    .child("Click to write")
                    .on_click(cx.listener(move |this, _, window, cx| this.append_block(page, window, cx))),
            );
        }
        v_stack().id(("outline", key(page))).children(visible.into_iter().map(|(id, depth)| self.render_block(id, depth, cx)))
    }

    /// One block row: nesting guides, the hover arrow, the bullet and the text.
    pub(crate) fn render_block(&self, id: NodeId, depth: usize, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let graph = self.workspace.graph();
        let Some(node) = graph.node(id) else { return div().into_any_element() };
        let parent = !node.children.is_empty();
        let collapsed = parent && node.collapsed;
        let guides = (0..depth)
            .map(|level| div().absolute().top_0().bottom_0().left(px(level as f32 * INDENT + ARROW + BULLET / 2.)).w_px().bg(palette.rule));
        let arrow = div().id("arrow").w(px(ARROW)).h(px(LINE_HEIGHT)).flex().items_center().justify_center().flex_shrink_0().when(
            parent,
            |arrow| {
                arrow
                    .cursor_pointer()
                    .opacity(0.)
                    .group_hover("block", |style| style.opacity(1.))
                    .child(icon(if collapsed { "chevron-right" } else { "chevron-down" }, palette.muted, 13.))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(id, cx)))
            },
        );
        let bullet = div()
            .id("bullet")
            .w(px(BULLET))
            .h(px(LINE_HEIGHT))
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .when(parent, |bullet| bullet.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.toggle(id, cx))))
            .child(
                div()
                    .size(px(16.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(collapsed, |halo| halo.bg(palette.plate))
                    .child(div().size(px(6.)).rounded_full().bg(if collapsed { palette.ink } else { palette.faint })),
            );
        let body: AnyElement = if self.editing == Some(id) {
            div()
                .key_context("BlockEditor")
                .w_full()
                // The multi-line editor pads its text by the medium input insets
                // (10 horizontal, 8 vertical) inside its own layout, so negative
                // margins put the caret line exactly where the rendered text sits.
                .child(
                    div()
                        .mx(px(-EDITOR_INSET_X))
                        .my(px(-EDITOR_INSET_Y))
                        .child(Textarea::new(&self.editor).appearance(false).p_0().text_size(px(TEXT_SIZE)).line_height(px(LINE_HEIGHT))),
                )
                .into_any_element()
        } else {
            let rendered = Rendered::new(&node.content, &palette);
            let styled = text::element(&rendered);
            let layout = styled.layout().clone();
            div()
                .w_full()
                .cursor_text()
                .text_size(px(TEXT_SIZE))
                .line_height(px(LINE_HEIGHT))
                .child(styled)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        let hit = match layout.index_for_position(event.position) {
                            Ok(index) => rendered.hit(index),
                            Err(index) => match rendered.hit(index) {
                                Hit::Reference(_) => Hit::Caret(this.workspace.graph().node(id).map_or(0, |node| node.content.len())),
                                caret => caret,
                            },
                        };
                        match hit {
                            Hit::Reference(title) => this.open_title(&title, event.modifiers.shift, window, cx),
                            Hit::Caret(offset) => this.edit(id, Caret::At(offset), window, cx),
                        }
                    }),
                )
                .into_any_element()
        };
        div()
            .id(("block", key(id)))
            .test_support()
            .group("block")
            .relative()
            .flex()
            .flex_row()
            .items_start()
            .pl(px(depth as f32 * INDENT))
            .py(px(1.))
            .children(guides)
            .child(arrow)
            .child(bullet)
            .child(div().flex_1().min_w_0().pl_1().child(body))
            .into_any_element()
    }

    /// Linked references, open by default, and unlinked references, computed only when opened.
    fn render_references(&self, page: NodeId, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let graph = self.workspace.graph();
        let linked = graph.backlinks(page);
        let linked_count: usize = linked.iter().map(|(_, blocks)| blocks.len()).sum();
        let unlinked = if self.unlinked_open { graph.unlinked(page) } else { Vec::new() };
        let unlinked_count: usize = unlinked.iter().map(|(_, blocks)| blocks.len()).sum();
        v_stack()
            .pt_12()
            .pb_16()
            .gap_6()
            .child(
                v_stack()
                    .gap_3()
                    .child(disclosure("linked", self.linked_open, &format!("{linked_count} Linked References"), &palette).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.linked_open = !this.linked_open;
                            cx.notify();
                        }),
                    ))
                    .when(self.linked_open, |section| {
                        section.children(linked.into_iter().map(|(source, blocks)| self.render_group(source, blocks, cx)))
                    }),
            )
            .child(
                v_stack()
                    .gap_3()
                    .child(
                        disclosure(
                            "unlinked",
                            self.unlinked_open,
                            &if self.unlinked_open {
                                format!("{unlinked_count} Unlinked References")
                            } else {
                                "Unlinked References".to_owned()
                            },
                            &palette,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.unlinked_open = !this.unlinked_open;
                            cx.notify();
                        })),
                    )
                    .when(self.unlinked_open, |section| {
                        section.children(unlinked.into_iter().map(|(source, blocks)| self.render_group(source, blocks, cx)))
                    }),
            )
    }

    /// The referencing blocks of one source page, each with its open children.
    fn render_group(&self, source: NodeId, blocks: Vec<NodeId>, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let graph = self.workspace.graph();
        let title = graph.node(source).map(|node| node.title.clone()).unwrap_or_default();
        let mut rows = Vec::new();
        for block in blocks {
            rows.push(self.render_block(block, 0, cx));
            let collapsed = graph.node(block).is_some_and(|node| node.collapsed);
            if !collapsed {
                rows.extend(graph.visible(block).into_iter().map(|(child, depth)| self.render_block(child, depth + 1, cx)));
            }
        }
        v_stack()
            .id(("group", key(source)))
            .gap_1()
            .px_4()
            .py_3()
            .rounded(px(2.))
            .bg(palette.sidebar)
            .border_1()
            .border_color(palette.rule)
            .child(
                div()
                    .id("source")
                    .pb_1()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.link)
                    .cursor_pointer()
                    .hover(|title| title.underline())
                    .child(title)
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if event.modifiers().shift {
                            this.open_aside(source, cx);
                        } else {
                            this.open(source, window, cx);
                        }
                    })),
            )
            .children(rows)
            .into_any_element()
    }

    /// Pages opened side by side; the page open in the main column is left out.
    pub(crate) fn render_right(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let graph = self.workspace.graph();
        let shown: Vec<_> =
            self.right.iter().copied().filter(|page| self.route != Route::Page(*page) && graph.node(*page).is_some()).collect();
        v_stack()
            .id("right")
            .w(px(RIGHT_WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(palette.sidebar)
            .border_l_1()
            .border_color(palette.rule)
            .child(
                h_stack()
                    .h(px(40.))
                    .px_4()
                    .child(div().flex_1().child(label("sidebar", &palette)))
                    .child(tool("right-close", "x", true, &palette).on_click(cx.listener(|this, _, _, cx| this.toggle_right(cx)))),
            )
            .child(
                v_stack()
                    .id("right-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_4()
                    .pb_4()
                    .gap_4()
                    .when(shown.is_empty(), |stack| {
                        stack.child(
                            div().text_size(px(13.)).text_color(palette.faint).child("Shift-click a page or a reference to open it here."),
                        )
                    })
                    .children(shown.into_iter().map(|page| {
                        let title = graph.node(page).map(|node| node.title.clone()).unwrap_or_default();
                        v_stack()
                            .id(("aside", key(page)))
                            .p_3()
                            .gap_2()
                            .rounded(px(2.))
                            .bg(palette.ground)
                            .border_1()
                            .border_color(palette.rule)
                            .child(
                                h_stack()
                                    .child(
                                        div()
                                            .id("title")
                                            .flex_1()
                                            .font_family(SLAB)
                                            .text_size(px(18.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .cursor_pointer()
                                            .hover(|title| title.text_color(palette.link))
                                            .child(title)
                                            .on_click(cx.listener(move |this, _, window, cx| this.open(page, window, cx))),
                                    )
                                    .child(tool("close", "x", true, &palette).on_click(cx.listener(move |this, _, _, cx| {
                                        this.right.retain(|open| *open != page);
                                        cx.notify();
                                    }))),
                            )
                            .child(self.render_outline(page, cx))
                    })),
            )
    }
}

/* === Public Functions === */

/// The centred, width-limited page column.
pub fn column() -> Div {
    div().flex().flex_col().w_full().max_w(px(COLUMN)).mx_auto().px_12().pb_16()
}

/* === Private Functions === */

fn tool(id: &'static str, glyph: &str, enabled: bool, palette: &crate::theme::Palette) -> Stateful<Div> {
    let palette = *palette;
    div()
        .id(id)
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(2.))
        .when(enabled, |tool| tool.cursor_pointer().hover(move |tool| tool.bg(palette.plate)))
        .when(!enabled, |tool| tool.opacity(0.35))
        .child(icon(glyph, palette.muted, 16.))
}

fn disclosure(id: &'static str, open: bool, text: &str, palette: &crate::theme::Palette) -> Stateful<Div> {
    h_stack()
        .id(id)
        .gap_2()
        .cursor_pointer()
        .child(icon(if open { "chevron-down" } else { "chevron-right" }, palette.muted, 14.))
        .child(div().font_family(SLAB).text_size(px(16.)).font_weight(FontWeight::MEDIUM).child(text.to_owned()))
}

fn status_text(status: SharedString) -> Div {
    div().flex_1().truncate().child(status)
}

/* === Tests === */
