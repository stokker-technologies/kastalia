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
use crate::components::{BlockRow, Card, Disclosure, PropertyRow, TEXT_OFFSET, ToolButton, h_stack, icon, label, v_stack};
use crate::text::{self, Hit, Rendered};
use crate::theme::{LINE_HEIGHT, SLAB, TEXT_SIZE};
use syllogos_domain::NodeId;
use syllogos_domain::graph::FAVORITE;

/* === Constants === */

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
        let (undoable, redoable) = self.derived.reversals(&self.workspace);
        let where_ = match self.route {
            Route::Journals => "journals".to_owned(),
            Route::Page(page) => self.workspace.read(|graph| graph.node(page).map(|node| node.title.clone()).unwrap_or_default()),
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
            .child(
                ToolButton::new("undo", "undo-2")
                    .enabled(undoable)
                    .on_click(cx.listener(|this, _, window, cx| this.history(true, window, cx))),
            )
            .child(
                ToolButton::new("redo", "redo-2")
                    .enabled(redoable)
                    .on_click(cx.listener(|this, _, window, cx| this.history(false, window, cx))),
            )
            .child(ToolButton::new("right-toggle", "panel-right").on_click(cx.listener(|this, _, _, cx| this.toggle_right(cx))))
    }

    /// One page in the main column.
    fn render_page(&self, page: NodeId, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let shown = self.workspace.read(|graph| {
            let node = graph.node(page)?;
            let properties: Vec<_> = node
                .properties
                .iter()
                .filter(|(key, _)| key.as_str() != FAVORITE)
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            Some((node.title.clone(), properties))
        });
        let Some((title, properties)) = shown else { return column().child("This page no longer exists.") };
        let favorite = self.derived.favorites(&self.workspace).contains(&page);
        column()
            .pt_10()
            .child(
                h_stack()
                    .group("title")
                    .gap_3()
                    .pb_2()
                    .child(div().font_family(SLAB).text_size(px(34.)).line_height(px(44.)).font_weight(FontWeight::SEMIBOLD).child(title))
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
                        PropertyRow::new(
                            name,
                            property.value,
                            cx.listener(move |this, _, _, cx| this.remove_property(page, removed.clone(), cx)),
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
        let journals = self.derived.journals(&self.workspace);
        let days: Vec<(NodeId, String)> = self
            .workspace
            .read(|graph| journals.iter().take(JOURNAL_DAYS).filter_map(|page| Some((*page, graph.node(*page)?.title.clone()))).collect());
        column().pt_10().children(days.into_iter().enumerate().map(|(index, (page, title))| {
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
                        .on_click(self.opener(page, cx)),
                )
                .child(self.render_outline(page, cx))
        }))
    }

    /// The blocks of `page`, or a prompt to add the first one.
    pub(crate) fn render_outline(&self, page: NodeId, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let visible = self.workspace.read(|graph| graph.visible(page));
        if visible.is_empty() {
            return v_stack().id(("outline", key(page))).child(
                div()
                    .id("add")
                    .pl(px(TEXT_OFFSET))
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

    /// One block: its text, or the editor while it is being edited, in the block chrome.
    pub(crate) fn render_block(&self, id: NodeId, depth: usize, cx: &mut Context<Self>) -> AnyElement {
        let editing = self.editing == Some(id);
        // Markup Is Laid Out Inside the Read, So the Text Is Never Copied Out of the Graph.
        let shown = self.workspace.read(|graph| {
            let node = graph.node(id)?;
            let rendered = (!editing).then(|| Rendered::new(&node.content, &self.palette));
            Some((rendered, !node.children.is_empty(), node.collapsed))
        });
        let Some((rendered, parent, collapsed)) = shown else { return div().into_any_element() };
        let body = match rendered {
            Some(rendered) => self.render_text(id, rendered, cx).into_any_element(),
            None => self.render_editor().into_any_element(),
        };
        BlockRow::new(("block", key(id)), depth, body)
            .when(parent, |row| row.children(collapsed, cx.listener(move |this, _, _, cx| this.toggle(id, cx))))
            .into_any_element()
    }

    /// The block editor, its text placed exactly where the rendered text sits.
    fn render_editor(&self) -> impl IntoElement {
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
    }

    /// A block's rendered markup; a click opens a reference or starts editing at the caret.
    fn render_text(&self, id: NodeId, rendered: Rendered, cx: &mut Context<Self>) -> impl IntoElement {
        let styled = text::element(&rendered);
        let layout = styled.layout().clone();
        div().w_full().cursor_text().text_size(px(TEXT_SIZE)).line_height(px(LINE_HEIGHT)).child(styled).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                let hit = match layout.index_for_position(event.position) {
                    Ok(index) => rendered.hit(index),
                    Err(index) => match rendered.hit(index) {
                        Hit::Reference(_) => Hit::Caret(this.workspace.read(|graph| graph.node(id).map_or(0, |node| node.content.len()))),
                        caret => caret,
                    },
                };
                match hit {
                    Hit::Reference(title) => this.open_title(&title, event.modifiers.shift, window, cx),
                    Hit::Caret(offset) => this.edit(id, Caret::At(offset), window, cx),
                }
            }),
        )
    }

    /// Linked references, open by default, and unlinked references, computed only when opened.
    fn render_references(&self, page: NodeId, cx: &mut Context<Self>) -> impl IntoElement {
        let linked = self.derived.linked(&self.workspace, page);
        let linked_count: usize = linked.iter().map(|(_, blocks)| blocks.len()).sum();
        let unlinked = self.unlinked_open.then(|| self.derived.unlinked(&self.workspace, page));
        let unlinked_title = match &unlinked {
            Some(groups) => format!("{} Unlinked References", groups.iter().map(|(_, blocks)| blocks.len()).sum::<usize>()),
            None => "Unlinked References".to_owned(),
        };
        v_stack()
            .pt_12()
            .pb_16()
            .gap_6()
            .child(
                v_stack()
                    .gap_3()
                    .child(Disclosure::new("linked", self.linked_open, format!("{linked_count} Linked References")).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.linked_open = !this.linked_open;
                            cx.notify();
                        },
                    )))
                    .when(self.linked_open, |section| {
                        section.children(linked.iter().map(|(source, blocks)| self.render_group(*source, blocks, cx)))
                    }),
            )
            .child(
                v_stack()
                    .gap_3()
                    .child(Disclosure::new("unlinked", self.unlinked_open, unlinked_title).on_click(cx.listener(|this, _, _, cx| {
                        this.unlinked_open = !this.unlinked_open;
                        cx.notify();
                    })))
                    .children(
                        unlinked.iter().flat_map(|groups| groups.iter()).map(|(source, blocks)| self.render_group(*source, blocks, cx)),
                    ),
            )
    }

    /// The referencing blocks of one source page, each with its open children.
    fn render_group(&self, source: NodeId, blocks: &[NodeId], cx: &mut Context<Self>) -> AnyElement {
        let (title, shown) = self.workspace.read(|graph| {
            let title = graph.node(source).map(|node| node.title.clone()).unwrap_or_default();
            let mut shown = Vec::new();
            for &block in blocks {
                shown.push((block, 0));
                if !graph.node(block).is_some_and(|node| node.collapsed) {
                    shown.extend(graph.visible(block).into_iter().map(|(child, depth)| (child, depth + 1)));
                }
            }
            (title, shown)
        });
        let rows: Vec<_> = shown.into_iter().map(|(block, depth)| self.render_block(block, depth, cx)).collect();
        Card::new(("group", key(source)), title).on_title(self.opener(source, cx)).children(rows).into_any_element()
    }

    /// Opens `page` on click, or beside the main column on shift-click.
    pub(crate) fn opener(&self, page: NodeId, cx: &mut Context<Self>) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, event: &ClickEvent, window, cx| {
            if event.modifiers().shift {
                this.open_aside(page, cx);
            } else {
                this.open(page, window, cx);
            }
        })
    }

    /// Pages opened side by side; the page open in the main column is left out.
    pub(crate) fn render_right(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let shown: Vec<(NodeId, String)> = self.workspace.read(|graph| {
            let open = self.right.iter().copied().filter(|page| self.route != Route::Page(*page));
            open.filter_map(|page| Some((page, graph.node(page)?.title.clone()))).collect()
        });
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
                    .child(ToolButton::new("right-close", "x").on_click(cx.listener(|this, _, _, cx| this.toggle_right(cx)))),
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
                    .children(shown.into_iter().map(|(page, title)| {
                        Card::new(("aside", key(page)), title)
                            .page()
                            .on_title(cx.listener(move |this, _, window, cx| this.open(page, window, cx)))
                            .action(ToolButton::new("close", "x").on_click(cx.listener(move |this, _, _, cx| {
                                this.right.retain(|open| *open != page);
                                cx.notify();
                            })))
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

fn status_text(status: SharedString) -> Div {
    div().flex_1().truncate().child(status)
}

/* === Tests === */
