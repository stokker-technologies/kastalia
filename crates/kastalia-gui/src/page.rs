/* ***
 *
 * kastalia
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
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

// Third Party Imports
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu as _};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::agents::Identity;
use crate::app::{Caret, Outliner, Route, key};
use crate::components::{
    BlockRow, Card, Disclosure, INDENT, TEXT_GAP, TEXT_OFFSET, ToolButton, crumb_separator, h_stack, icon, label, v_stack,
};
use crate::derived::Groups;
use crate::dragdrop::{DraggedBlocks, drop_line};
use crate::fenced::Fenced;
use crate::files::{Holder, Row};
use crate::math::Shown;
use crate::page_list::tag_pill;
use crate::page_menu::plural;
use crate::page_settings::{Field, Section};
use crate::problem::Problem;
use crate::stream::Listing;
use crate::text::{self, Body, Hit, Rendered, Segment};
use crate::theme::{LINE_HEIGHT, TEXT_SIZE, line_px, sans_family, serif_family, text_px, ui, zoom};
use kastalia_domain::NodeId;
use kastalia_domain::file_block::{self, InlineFile};
use kastalia_domain::markup::{self, BlockType, PrefixKind};
use kastalia_domain::metadata;

/* === Constants === */

/// How many attributes the summary under a page's title shows before `+N More`.
const SUMMARY_ATTRIBUTES: usize = 4;

/// Space on each side of the text, including room for hanging bullets on the left.
const COLUMN_PADDING: f32 = 48.;

/// Horizontal text inset of a medium gpui-component multi-line editor.
pub(crate) const EDITOR_INSET_X: f32 = 10.;
/// Vertical text inset of a medium gpui-component multi-line editor.
pub(crate) const EDITOR_INSET_Y: f32 = 8.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Which of the sections under a page are open.
pub struct Sections {
    linked: bool,
    pub(crate) unlinked: bool,
    tagged: bool,
    child_pages: bool,
}

/// One word of a block laid out word by word, exactly as wide as its glyphs. Text elements round their
/// width up to a whole pixel, which would add up along a line and shift it when editing starts.
#[derive(IntoElement)]
struct Word {
    run: Div,
    text: SharedString,
    runs: Vec<TextRun>,
    size: Pixels,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Default for Sections {
    fn default() -> Self {
        Self {
            linked: true,
            unlinked: false,
            tagged: true,
            child_pages: true,
        }
    }
}

impl RenderOnce for Word {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let width = window.text_system().shape_line(self.text, self.size, &self.runs, None).width;
        self.run.mr(width - width.ceil())
    }
}

impl Outliner {
    pub(crate) fn render_main(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body: AnyElement = match self.route {
            Route::Journals | Route::Page(_) | Route::Block(_) => self.render_stream(window, cx).into_any_element(),
            Route::Pages => self.render_all_pages(cx).into_any_element(),
            Route::Tags => self.render_tags(cx).into_any_element(),
            Route::Properties => self.render_properties(cx).into_any_element(),
            Route::Tasks => self.render_tasks(cx).into_any_element(),
            Route::Graph => self.render_graph(cx).into_any_element(),
            Route::Graphs => self.render_graphs(cx).into_any_element(),
            Route::Builtin(_) => div().into_any_element(),
        };
        // A Built-In Page Is an Outliner of Its Own, Which Scrolls Its Page Itself.
        let reader = match self.route {
            Route::Builtin(page) => self.builtin_reader(page).cloned(),
            _ => None,
        };
        v_stack()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(self.render_toolbar(cx))
            .children(self.render_find(cx))
            .map(|main| match reader {
                Some(reader) => main.child(div().flex_1().min_h_0().child(reader)),
                // Graph View Fills the Column and Pans Instead of Scrolling.
                None if self.route == Route::Graph => main.child(div().flex_1().min_h_0().child(body)),
                // The Outline Scrolls Itself, Drawing Only What Is in View.
                None if matches!(self.route, Route::Journals | Route::Page(_) | Route::Block(_)) => main.child(body),
                None => main.child(div().id("main").flex_1().min_h_0().overflow_y_scroll().child(body)),
            })
            .children(self.compact_player(cx))
    }

    /// The status bar across the whole window's foot, under the sidebars too, while there is a
    /// problem or a note to show.
    pub(crate) fn render_status(&self) -> Option<impl IntoElement> {
        let palette = self.palette;
        let (status, problem) = self.status.clone().map(|text| (text, true)).or_else(|| self.notice.clone().map(|text| (text, false)))?;
        Some(
            h_stack()
                .flex_none()
                .px_4()
                .py_1p5()
                .gap_2()
                .border_t_1()
                .border_color(palette.rule)
                .text_size(ui(13.))
                // Problems in the Danger Color; Reports in the Muted One.
                .text_color(if problem { palette.danger } else { palette.muted })
                .child(label(if problem { "Problem" } else { "Note" }, &palette))
                .child(status_text(status)),
        )
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let (undoable, redoable) = self.derived.reversals(&self.workspace);
        // The Graph, Then the Page's Namespace Trail, Each Page a Link, or the View's Name.
        let trail: Vec<(Option<NodeId>, String)> = match self.route {
            Route::Page(page) => {
                self.workspace.read(|graph| graph.page_path(page)).into_iter().map(|(id, title)| (Some(id), title)).collect()
            }
            Route::Block(block) => self
                .workspace
                .read(|graph| graph.page_of(block).map(|page| graph.page_path(page)).unwrap_or_default())
                .into_iter()
                .map(|(id, title)| (Some(id), title))
                .collect(),
            Route::Journals => vec![(None, "Journals".to_owned())],
            Route::Pages => vec![(None, "All Pages".to_owned())],
            Route::Tags => vec![(None, "Tags".to_owned())],
            Route::Properties => vec![(None, "Properties".to_owned())],
            Route::Tasks => vec![(None, "Tasks".to_owned())],
            Route::Graph => vec![(None, "Graph View".to_owned())],
            Route::Graphs => vec![(None, "Graphs".to_owned())],
            Route::Builtin(page) => vec![(None, page.title().to_owned())],
        };
        h_stack()
            .h(px(40.))
            .px_4()
            .gap_1()
            .flex_shrink_0()
            .child(
                ToolButton::new("go-back", "arrow-left")
                    .enabled(!self.back.is_empty())
                    .on_click(cx.listener(|this, _, window, cx| this.go_back(window, cx))),
            )
            .child(
                ToolButton::new("go-forward", "arrow-right")
                    .enabled(!self.forward.is_empty())
                    .on_click(cx.listener(|this, _, window, cx| this.go_forward(window, cx))),
            )
            .child(self.render_trail(trail, cx))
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
            .when_some(self.sync_report(), |bar, report| {
                bar.child(
                    div()
                        .id("sync-status")
                        .px_2()
                        .text_size(ui(12.))
                        .text_color(palette.muted)
                        .max_w(px(360.))
                        .truncate()
                        .child(report.line.clone())
                        .tooltip(move |window, cx| {
                            let report = report.clone();
                            Tooltip::element(move |_, cx| crate::sync_status::render(&report, &crate::theme::Palette::get(cx)))
                                .build(window, cx)
                        }),
                )
            })
            .when_some(self.update_badge(), |bar, badge| {
                bar.child(
                    Button::new("update-badge")
                        .label(badge)
                        .xsmall()
                        .outline()
                        .mr_1()
                        .on_click(cx.listener(|this, _, window, cx| this.click_update_badge(window, cx))),
                )
            })
            .child(ToolButton::new("share", "share-2").on_click(cx.listener(|this, _, window, cx| this.open_share(window, cx))))
            .child(ToolButton::new("right-toggle", "panel-right").on_click(cx.listener(|this, _, _, cx| this.toggle_right(cx))))
    }

    /// One page in the main column.
    /// The top of a page: its title, description, tags and properties.
    pub(crate) fn render_head(&self, page: NodeId, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let shown = self.workspace.read(|graph| {
            let node = graph.node(page)?;
            // The Pages Above It Show in the Toolbar's Breadcrumb; Description, Tags and Attributes Under the Title.
            let properties: Vec<(String, String)> = crate::page_settings::attributes(node)
                .into_iter()
                .map(|(key, property)| (key, crate::page_settings::shown_value(graph, &property)))
                .collect();
            let aliases = kastalia_domain::alias::aliases(node);
            let description = node.properties.get(metadata::DESCRIPTION).map(|property| property.value.clone());
            Some((
                kastalia_domain::namespace::display(&graph.short_title(page)),
                description,
                metadata::tags(node),
                properties,
                aliases,
                node.journal.is_some(),
            ))
        });
        let Some((title, description, tags, properties, aliases, journal)) = shown else {
            return v_stack().child("This page no longer exists.");
        };
        let favorite = self.derived.favorites(&self.workspace).contains(&page);
        let is_tag = self.workspace.read(|graph| graph.node(page).is_some_and(kastalia_domain::tag::is_tag));
        v_stack()
            .w_full()
            .pt_10()
            .child(
                // The Buttons Go Under a Title That Leaves Them No Room, Even in the Page's Margin.
                h_stack()
                    .flex_wrap()
                    .gap_x_3()
                    .pb_2()
                    .child(self.render_title(page, title, journal, cx))
                    .when(is_tag, |row| {
                        row.child(
                            div()
                                .px_1p5()
                                .rounded(px(2.))
                                .border_1()
                                .border_color(palette.rule)
                                .text_size(ui(12.))
                                .text_color(palette.bronze)
                                .child("Tag"),
                        )
                    })
                    // The What's New Notes Are Read Only: No Star, Page Menu or New Properties.
                    .when(!self.reader, |title| {
                        let buttons = h_stack()
                            .flex_none()
                            .mr(ui(-36.))
                            .gap_3()
                            .child(
                                div()
                                    .id("favorite")
                                    .test_support()
                                    .cursor_pointer()
                                    .child(icon("star", if favorite { palette.bronze } else { palette.faint }, 18.))
                                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_favorite(page, cx))),
                            )
                            .child(
                                Button::new("page-settings")
                                    .icon(Icon::empty().path("icons/settings.svg"))
                                    .ghost()
                                    .small()
                                    .tooltip("Page Settings")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_page_settings(page, Section::General, None, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("page-more")
                                    .icon(Icon::empty().path("icons/ellipsis.svg"))
                                    .ghost()
                                    .small()
                                    .tooltip("More")
                                    .dropdown_menu_with_anchor(Anchor::TopLeft, self.page_menu(page, cx)),
                            );
                        title.child(buttons)
                    }),
            )
            .when_some(description, |page_column, description| {
                page_column.child(
                    h_stack()
                        .id("description")
                        .group("description")
                        .items_start()
                        .gap_2()
                        .pb_2()
                        .text_size(ui(15.))
                        .text_color(palette.muted)
                        .child(
                            div()
                                .id("description-text")
                                .test_support()
                                .min_w_0()
                                .when(!self.reader, |text| {
                                    text.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_page_settings(page, Section::General, Some(Field::Description), window, cx)
                                    }))
                                })
                                .child(description),
                        )
                        .child(
                            div()
                                .id("remove-description")
                                .flex_none()
                                .h(ui(22.))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .opacity(0.)
                                .group_hover("description", |style| style.opacity(1.))
                                .child(icon("x", palette.faint, 13.))
                                .on_click(cx.listener(move |this, _, _, cx| this.set_description(page, "", cx))),
                        ),
                )
            })
            .when(!tags.is_empty(), |page_column| {
                page_column.child(h_stack().flex_wrap().gap_1p5().pb_3().children(tags.iter().map(|tag| {
                    let (opened, removed) = (tag.clone(), tag.clone());
                    h_stack()
                        .id(SharedString::from(format!("page-tag-{tag}")))
                        .group("page-tag")
                        .gap_1()
                        .cursor_pointer()
                        .child(tag_pill(tag, &palette))
                        .child(
                            div()
                                .id("remove-tag")
                                .opacity(0.)
                                .group_hover("page-tag", |style| style.opacity(1.))
                                .child(icon("x", palette.faint, 12.))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.remove_tag(page, &removed, cx);
                                })),
                        )
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            this.open_title(&opened, event.modifiers().shift, window, cx)
                        }))
                })))
            })
            .when(!properties.is_empty() || !aliases.is_empty(), |page_column| {
                page_column.child(self.render_summary(page, &aliases, properties, cx))
            })
            .child(div().h_px().bg(palette.rule).mb_3())
    }

    /// The page's other names and first few attributes as quiet chips under its title; a click
    /// opens Page Settings at them.
    fn render_summary(
        &self, page: NodeId, aliases: &[String], properties: Vec<(String, String)>, cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = self.palette;
        let reader = self.reader;
        let hidden = properties.len().saturating_sub(SUMMARY_ATTRIBUTES);
        let chip =
            |id: SharedString, name: Option<String>, value: String, section: Section, field: Option<Field>, cx: &mut Context<Self>| {
                h_stack()
                    .id(id)
                    .min_w_0()
                    .max_w(ui(320.))
                    .gap_1()
                    .px_1p5()
                    .rounded(px(2.))
                    .bg(palette.rule.opacity(0.35))
                    .text_size(ui(12.))
                    .when_some(name, |chip, name| chip.child(div().flex_shrink_0().text_color(palette.faint).child(name)))
                    .child(div().min_w_0().truncate().text_color(palette.muted).child(value))
                    .when(!reader, |chip| {
                        chip.cursor_pointer()
                            .hover(|chip| chip.bg(palette.rule.opacity(0.7)))
                            .on_click(cx.listener(move |this, _, window, cx| this.open_page_settings(page, section, field, window, cx)))
                    })
            };
        let mut chips = Vec::new();
        if !aliases.is_empty() {
            chips.push(chip("page-aliases".into(), Some("Also".into()), aliases.join(", "), Section::General, Some(Field::Aliases), cx));
        }
        for (name, value) in properties.into_iter().take(SUMMARY_ATTRIBUTES) {
            chips.push(chip(SharedString::from(format!("page-attribute-{name}")), Some(name), value, Section::Attributes, None, cx));
        }
        if hidden > 0 {
            chips.push(chip("page-attributes-more".into(), None, format!("+{hidden} More"), Section::Attributes, None, cx));
        }
        h_stack().flex_wrap().gap_1p5().pb_3().children(chips)
    }

    /// The pages above a namespaced page, outermost first, each a link, as `Projects / Acme`.
    /// The page's title, or its rename field while it is renamed. A click on a named page's title
    /// starts renaming it; a journal's title is its date.
    fn render_title(&self, page: NodeId, title: String, journal: bool, cx: &mut Context<Self>) -> AnyElement {
        if self.renaming == Some(page) {
            return title_style(div().key_context("TitleEditor").flex_1().min_w(ui(240.)))
                .on_action(cx.listener(|this, _: &crate::rename::CancelRename, window, cx| this.cancel_rename(window, cx)))
                .child(Input::new(&self.title_input).appearance(false).p_0().text_size(ui(34.)))
                .into_any_element();
        }
        div()
            .id("page-title")
            .test_support()
            .min_w_0()
            .max_w_full()
            .when(!journal, |title| {
                title.cursor_text().on_click(cx.listener(move |this, _, window, cx| this.start_rename(page, window, cx)))
            })
            .child(title_style(div().id("page-title-text")).child(title).context_menu(self.page_menu(page, cx)))
            .into_any_element()
    }

    /// The toolbar's breadcrumb: the graph's name, then `trail`, each page in it a link
    /// with the page menu on a right-click.
    fn render_trail(&self, trail: Vec<(Option<NodeId>, String)>, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let steps = trail.into_iter().flat_map(|(page, title)| {
            let step = match page {
                Some(page) => div()
                    .id(("toolbar-path", key(page)))
                    .test_support()
                    .min_w_0()
                    .truncate()
                    .cursor_pointer()
                    .hover(|link| link.text_color(palette.link))
                    .child(title)
                    .on_click(self.opener(page, cx))
                    .context_menu(self.page_menu(page, cx))
                    .into_any_element(),
                None => div().min_w_0().truncate().child(title).into_any_element(),
            };
            [crumb_separator(&palette).into_any_element(), step]
        });
        h_stack()
            .id("toolbar-trail")
            .flex_1()
            .min_w_0()
            .pl_1()
            .gap_1p5()
            .overflow_hidden()
            .text_size(ui(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(palette.faint)
            .child(div().flex_shrink_0().child(self.graph_name.clone()))
            .children(steps)
    }

    /// The pages filed under `page`, as a tree, when there are any.
    pub(crate) fn render_child_pages(&self, page: NodeId, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let hierarchy = self.derived.hierarchy(&self.workspace);
        if hierarchy.children_of(page).is_empty() {
            return div();
        }
        // Every Page Beneath, Not Only the Direct Children, Indented Under Its Parent.
        let mut rows = Vec::new();
        let mut stack: Vec<(NodeId, usize)> = hierarchy.children_of(page).iter().rev().map(|child| (*child, 0)).collect();
        while let Some((child, depth)) = stack.pop() {
            rows.push((child, depth));
            stack.extend(hierarchy.children_of(child).iter().rev().map(|grandchild| (*grandchild, depth + 1)));
        }
        let titles: Vec<String> = self
            .workspace
            .read(|graph| rows.iter().map(|(child, _)| kastalia_domain::namespace::display(&graph.short_title(*child))).collect());
        let count = hierarchy.children_of(page).len();
        let heading = if count == 1 { "1 Child Page".to_owned() } else { format!("{count} Child Pages") };
        div().pt_12().child(
            v_stack()
                .gap_2()
                .child(Disclosure::new("child-pages", self.sections.child_pages, heading).on_click(cx.listener(|this, _, _, cx| {
                    this.sections.child_pages = !this.sections.child_pages;
                    cx.notify();
                })))
                .when(self.sections.child_pages, |section| {
                    section.children(rows.into_iter().zip(titles).map(|((child, depth), title)| {
                        h_stack()
                            .id(("child-page", key(child)))
                            .gap_2()
                            .pl(ui(6. + 18. * depth as f32))
                            .py_0p5()
                            .cursor_pointer()
                            .hover(|row| row.text_color(palette.link))
                            .child(icon("file-text", palette.faint, 14.))
                            .child(title)
                            .on_click(self.opener(child, cx))
                            .context_menu(self.page_menu(child, cx))
                    }))
                }),
        )
    }

    /// The title of a journal day, under a rule unless it is the first one shown.
    pub(crate) fn render_day(&self, page: NodeId, first: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let title = self.workspace.read(|graph| graph.node(page).map(|node| node.name.clone()).unwrap_or_default());
        v_stack()
            .id(("journal", key(page)))
            .when(first, |day| day.pt_10())
            .when(!first, |day| day.mt_8().pt_8().border_t_1().border_color(palette.rule))
            .child(
                div()
                    .id("title")
                    .pb_3()
                    .font_family(serif_family())
                    .text_size(ui(26.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .hover(|title| title.text_color(palette.link))
                    .child(title)
                    .on_click(self.opener(page, cx))
                    .context_menu(self.page_menu(page, cx)),
            )
    }

    /// The blocks of `page`, or a prompt to add the first one.
    pub(crate) fn render_outline(&self, page: NodeId, cx: &mut Context<Self>) -> impl IntoElement {
        let visible = self.workspace.read(|graph| graph.visible(page));
        let outline = v_stack().id(("outline", key(page)));
        match visible.is_empty() {
            true => outline.child(self.render_prompt(page, cx)),
            false => outline.children(self.render_rows(visible, &[], cx)),
        }
    }

    /// What a page without blocks shows: a click adds its first one.
    pub(crate) fn render_prompt(&self, page: NodeId, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("add")
            .pl(px(TEXT_OFFSET))
            .text_size(text_px(cx))
            .line_height(line_px(cx))
            .text_color(self.palette.faint)
            .cursor_text()
            .child("Click to write")
            .on_click(cx.listener(move |this, _, window, cx| this.append_block(page, window, cx)))
    }

    /// One block: its text, or the editor while it is being edited, in the block chrome.
    pub(crate) fn render_block(&self, id: NodeId, depth: usize, cx: &mut Context<Self>) -> AnyElement {
        let row = Row {
            block: id,
            depth,
            inside: Vec::new(),
            cell: false,
        };
        self.render_block_in(&row, &[], cx)
    }

    /// The block of `row` shown inside `hosts`: the embeds and reference lists it is drawn in, outermost
    /// first. A block shown in two places edits only where it was clicked.
    pub(crate) fn render_block_in(&self, row: &Row, hosts: &[NodeId], cx: &mut Context<Self>) -> AnyElement {
        let (id, depth) = (row.block, row.depth);
        let outliner = cx.entity().downgrade();
        let host = hosts.last().copied();
        let editing = self.editing == Some(id) && self.edit_host == host;
        // Markup Is Laid Out Inside the Read, So the Text Is Never Copied Out of the Graph.
        let shown = self.workspace.read(|graph| {
            let node = graph.node(id)?;
            // Files Kept Beside the Text by an Older Version or the Graph Service Show in It All the Same.
            let content = file_block::text(node);
            // A Fenced Block Is Drawn as Its Diagram or Code; Any Other as Its Markup, with Formulas
            // Typeset Only While the Block Is Not Being Edited; the Editor Shows Their Source.
            let scale = crate::format::heading_scale(&content);
            let rendered = (!editing).then(|| match AtRest::of(&content) {
                Some(special) => Err(special),
                None => Ok((
                    text::body(
                        &content,
                        &self.palette,
                        &self.math,
                        &self.snippets,
                        scale,
                        &text::resolver(graph, self.workspace.index(), &self.typst.project),
                    ),
                    scale,
                    crate::format::is_heading(&content),
                )),
            });
            // A Numbered Item Counts the Numbered Items Right Before It Among Its Siblings.
            let numbered = |id: &NodeId| {
                graph.node(*id).and_then(|node| markup::prefix(&node.content)).is_some_and(|prefix| prefix.kind == PrefixKind::Numbered)
            };
            let number = numbered(&id).then(|| {
                let siblings =
                    node.parent.and_then(|parent| graph.node(parent)).map(|parent| parent.children.as_slice()).unwrap_or_default();
                let at = siblings.iter().position(|sibling| *sibling == id).unwrap_or(0);
                1 + siblings[..at].iter().rev().take_while(|sibling| numbered(sibling)).count()
            });
            // An Empty Leaf Among Siblings Is a Spacer: Only Its Row Is Stored, and It Is Drawn as a Gap.
            // An Only Child Stays Visible, So an Empty Page Still Shows Where to Write.
            // A Column or Cell of a Layout Is Never a Spacer: Its Box Shows It, Empty or Not.
            let parent_node = node.parent.and_then(|parent| graph.node(parent));
            let siblings = parent_node.map_or(0, |parent| parent.children.len());
            let cell = parent_node.is_some_and(|parent| markup::layout(&parent.content).is_some());
            let spacer = siblings > 1
                && !cell
                && node.content.trim().is_empty()
                && node.children.is_empty()
                && node.files.is_empty()
                && node.properties.is_empty();
            let template = node.properties.get(kastalia_domain::template::TEMPLATE).map(|name| name.value.clone());
            // The Pictures and Players of the Files in the Text Show Under It; File Rows the Text Cannot
            // Take Show There as Cards Too.
            let held: Vec<InlineFile> = file_block::spans(&content).into_iter().map(|(_, held)| held).collect();
            let files = file_block::loose(node);
            let document = graph.in_document(id);
            // A Callout Shows Its Body in a Panel of Its Kind's Colour; the Editor Shows the Call.
            let callout = markup::callout(&node.content).map(|callout| (callout.kind, callout.title));
            Some((
                rendered,
                !node.children.is_empty(),
                node.collapsed,
                held,
                files,
                spacer,
                graph.task(id),
                template,
                number,
                scale,
                document,
                callout,
            ))
        });
        let Some((rendered, parent, collapsed, held, files, spacer, task, template, number, scale, document, callout)) = shown else {
            return div().into_any_element();
        };
        // While Edited, the Block Takes the Size of the Text Typed, So a New Heading Grows at Once.
        let scale = if editing { crate::format::heading_scale(&self.editor.read(cx).value()) } else { scale };
        // The Pictures Follow the Text Being Typed Too, So One Goes the Moment Its File Does.
        let held = match editing && self.code_box.open.is_none() {
            true => file_block::spans(&self.editor.read(cx).value()).into_iter().map(|(_, held)| held).collect(),
            false => held,
        };
        let figures = self.render_figures(Holder::Text(id), host, &held, cx);
        // What the Block Was Missing Is Asked for Now, Off the UI Thread.
        self.snippets.start(cx);
        self.math.start(cx);
        self.attachments.start(cx);
        // Find Matches Are Painted on the Rendered Text, and the Current One Is Scrolled To.
        let marks = self.find_marks(id, cx);
        let rendered = rendered.map(|rendered| rendered.map(|(body, scale, heading)| (body.mark(&marks), scale, heading)));
        let marker = hosts.is_empty().then(|| self.stream.marker(id)).flatten();
        let problems = self.block_problems(id, &rendered, cx);
        let text = match rendered {
            Some(Ok((rendered, scale, heading))) => {
                let text = self.render_text(id, rendered, scale, heading, cx).into_any_element();
                match callout {
                    Some((kind, title)) => self.render_callout(id, kind, title, text, cx),
                    None => text,
                }
            }
            Some(Err(AtRest::Fenced(fenced))) => self.render_fenced(id, fenced, cx),
            Some(Err(AtRest::Embed(embed))) => self.render_embed(id, embed, hosts, cx),
            Some(Err(AtRest::Layout(layout))) if !row.inside.is_empty() => self.render_columns(row, layout, hosts, cx),
            Some(Err(AtRest::Layout((kind, tracks)))) => self.render_layout_label(id, kind, tracks, false, cx),
            None => {
                // The Slash Palette and the Link List Open Under the Editor, Painted Above the Blocks That Follow.
                let top = line_px(cx) + px(6.);
                let editor = div()
                    .relative()
                    .w_full()
                    .when(self.code_box.open.is_some(), |editor| editor.child(self.render_code_editor(cx)))
                    .when(self.code_box.open.is_none(), |editor| editor.child(self.render_editor(cx)))
                    .when(self.code_box.open.is_none(), |editor| {
                        editor.child(deferred(div().absolute().top(px(-36.)).left_0().child(self.format_bar.clone())).with_priority(1))
                    })
                    .when_some(self.render_slash(cx), |editor, palette| {
                        editor.child(deferred(div().absolute().top(top).left_0().child(palette)).with_priority(1))
                    })
                    .when_some(self.render_completion(cx), |editor, list| {
                        editor.child(deferred(div().absolute().top(top).left_0().child(list)).with_priority(1))
                    })
                    .into_any_element();
                let editor = self.render_diagram_editor(editor, cx);
                // The Columns of a Layout Stay in Sight Under Its Call While the Call Is Edited.
                match self.layout_of(id).filter(|_| !row.inside.is_empty()) {
                    Some(layout) => {
                        v_stack().w_full().gap_1().child(editor).child(self.render_columns(row, layout, hosts, cx)).into_any_element()
                    }
                    None => editor,
                }
            }
        };
        // A Task Shows Its Status Marker Before the Text, Its Chips at the Right End of Its First Line, Its
        // Time Log Under It, and Fades Once Closed. The Chips Sit at the Block's Edge at Every Depth.
        let closed = task.as_ref().is_some_and(|task| task.status.closed()) && !editing;
        let line_height = line_px(cx) * scale;
        let text = match &task {
            Some(task) => h_stack()
                .items_start()
                .w_full()
                .child(self.render_task_marker(id, task, cx))
                .child(div().flex_1().min_w_0().when(closed, |text| text.opacity(0.55)).child(text))
                .when_some(self.render_task_chips(id, task, cx), |line, chips| {
                    line.child(div().flex_none().h(line_height).flex().items_center().pl_2().child(chips))
                })
                .into_any_element(),
            None => text,
        };
        // A Referenced Block Shows How Often It Is Referenced; the Count Opens the Referencing Blocks.
        let references = self.workspace.index().block_reference_count(id);
        let text = match references {
            0 => text,
            count => h_stack()
                .items_start()
                .w_full()
                .child(div().flex_1().min_w_0().child(text))
                .child(self.render_ref_count(id, count, cx))
                .into_any_element(),
        };
        // Plugin Badges Sit at the Right End of the First Line, Like the Reference Count.
        let text = match self.render_plugin_badges(id) {
            None => text,
            Some(badges) => h_stack().items_start().w_full().child(div().flex_1().min_w_0().child(text)).child(badges).into_any_element(),
        };
        // A Highlight Shows Its Colour Beside the Quote and Its Page or Chapter at the End, Which Opens
        // the PDF or the Book at the Highlight.
        let marked = self
            .workspace
            .read(|graph| graph.node(id).and_then(kastalia_domain::highlight::of))
            .map(|(anchor, color, _)| (anchor.page, anchor.format == kastalia_domain::highlight::Format::Epub, color));
        let text = match marked {
            None => text,
            Some((page, book, color)) => h_stack()
                .items_start()
                .w_full()
                .child(div().flex_none().w(px(3.)).h(line_height).mr_2().rounded_sm().bg(crate::reader::swatch(color)))
                .child(div().flex_1().min_w_0().child(text))
                .child(
                    div()
                        .id(SharedString::from(format!("highlight-page-{id}")))
                        .flex_none()
                        .h(line_height)
                        .flex()
                        .items_center()
                        .pl_2()
                        .child(
                            div()
                                .px_1p5()
                                .rounded_sm()
                                .text_size(ui(11.))
                                .text_color(self.palette.muted)
                                .bg(self.palette.plate)
                                .cursor_pointer()
                                .hover(|chip| chip.text_color(self.palette.link))
                                .child(if book { format!("ch. {}", page + 1) } else { format!("p. {}", page + 1) }),
                        )
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(if book { "Show in Book" } else { "Show in PDF" }).build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_highlight(id, window, cx);
                        })),
                )
                .into_any_element(),
        };
        // An Agent's Change Flashes in Its Colour, and Its Cursor Sits on the Block It Last Changed, With Its
        // Name at the Right End of the First Line, Clear of the Text and the Chips.
        let now = Instant::now();
        let (flash, cursor) = match self.agents.is_empty() {
            true => (None, None),
            false => (self.agents.flash(id, now), self.agents.cursor_at(id, now)),
        };
        let text = match &cursor {
            None => text,
            Some((identity, seq)) => h_stack()
                .items_start()
                .w_full()
                .child(div().flex_1().min_w_0().child(text))
                .child(div().flex_none().h(line_height).flex().items_center().pl_2().child(agent_tag(id, identity, *seq)))
                .into_any_element(),
        };
        let referrers = (references > 0 && self.refs_open.contains(&id)).then(|| self.render_referrers(id, hosts, cx));
        let badge = template.map(|name| self.render_template_badge(id, name, cx).into_any_element());
        let logbook = task.as_ref().and_then(|task| self.render_logbook(id, task));
        let body = v_stack()
            .w_full()
            .child(text)
            .when_some(badge, |body, badge| body.child(badge))
            .when_some(logbook, |body, logbook| body.child(div().pl(px(22.)).child(logbook)))
            .children(figures)
            .children(self.render_adding(id, cx))
            .when(!files.is_empty(), |body| body.child(self.render_files(id, host, files, cx)))
            .when(!problems.is_empty(), |body| body.child(self.render_problems(id, problems, cx)))
            .when_some(referrers, |body, referrers| body.child(referrers));
        let palette = self.palette;
        let selected = self.selected_now.contains(&id);
        let dragged = self.dragged(id);
        // A Click on the Bullet Zooms Into the Block; a Drag Moves It.
        let zoom = cx.listener(move |this, _: &ClickEvent, window, cx| this.zoom_into(id, window, cx));
        // The Bullet Shows the Block's Label on Hover, So It Can Be Referenced by Name.
        let index = self.workspace.index();
        let hint = crate::blockref::bullet_hint(index.label_of(id), index.label_shadowed(id));
        let drop = self.drop_target.filter(|(target, _)| *target == id).map(|(_, place)| place);
        // Files Dropped on a Block Are Attached to It; Blocks Dropped on It Move Beside or Beneath It.
        div()
            .id(("drop", key(id)))
            // A Press Anywhere on a Block Says Which Copy of It Was Pressed, Innermost Last.
            .capture_any_mouse_down(cx.listener(move |this, _: &MouseDownEvent, _, _| this.edit_host = host))
            .relative()
            .rounded_md()
            .when(selected, |row| row.bg(palette.accent.opacity(0.14)))
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(palette.plate))
            .on_drop(cx.listener(move |this, paths: &ExternalPaths, window, cx| this.attach_paths(id, paths.paths(), window, cx)))
            .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<DraggedBlocks>, _, cx| {
                let dragged = event.drag(cx).clone();
                this.drag_over_block(id, depth, &dragged, event.event.position, event.bounds, cx);
            }))
            .on_drop(cx.listener(move |this, dragged: &DraggedBlocks, window, cx| this.drop_blocks(id, dragged, window, cx)))
            .when_some(flash, |row, (color, seq)| row.child(agent_flash(id, color, seq)))
            .children(marker)
            .child(
                BlockRow::new(("block", key(id)), depth, body.into_any_element())
                    .spacer(spacer && !editing)
                    .cell(row.cell)
                    .document(document)
                    .number(number)
                    .line_scale(scale)
                    .when(parent, |row| row.children(collapsed, cx.listener(move |this, _, _, cx| this.toggle(id, cx))))
                    .bullet(move |bullet| {
                        bullet
                            .when_some(hint, |bullet, hint| {
                                bullet.tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(hint.clone()).build(window, cx))
                            })
                            .test_support()
                            .cursor_grab()
                            .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                            .on_click(zoom)
                            .context_menu(move |popup, _, _| crate::blockref::bullet_menu(popup, id, outliner.clone()))
                            .into_any_element()
                    }),
            )
            .when_some(drop, |row, place| row.child(drop_line(place, depth, &palette)))
            .when_some(cursor, |row, (identity, seq)| row.child(agent_cursor(id, depth, &identity, seq)))
            .into_any_element()
    }

    /// What keeps a block at rest from showing as written, each shown as an error card under it.
    /// A block being edited shows none: its editor and preview say what is wrong as it is typed.
    fn block_problems(&self, id: NodeId, rendered: &Option<Result<(Body, f32, bool), AtRest>>, cx: &mut Context<Self>) -> Vec<Problem> {
        let mut problems = Vec::new();
        match rendered {
            Some(Ok((Body::Segments(segments), _, _))) => {
                let messages: Vec<String> = segments
                    .iter()
                    .filter_map(|segment| match segment {
                        Segment::Failed { message, .. } => Some(message.clone()),
                        _ => None,
                    })
                    .collect();
                if !messages.is_empty() {
                    problems.push(Problem::formulas(&messages));
                }
                for segment in segments {
                    // The Red Card of a Missing File Says Enough.
                    if let Segment::File { file, .. } = segment
                        && !self.file_missing(&file.file)
                    {
                        problems.extend(self.file_problem(Some(&file.file), cx));
                    }
                }
            }
            Some(Err(AtRest::Fenced(Fenced::Diagram(source)))) => {
                if let crate::diagram::State::Failed(message) = self.diagrams.state(source, cx) {
                    problems.push(Problem::diagram(message));
                }
            }
            // A `file` Fence That Names No File Shows as Written.
            Some(Err(AtRest::Fenced(Fenced::Code { language, .. }))) if language == file_block::LANGUAGE => {
                problems.extend(self.file_problem(None, cx));
            }
            // An Open Drawing Was Read Already, and Its Text Changes With Every Stroke.
            Some(Err(AtRest::Fenced(Fenced::Drawing(body)))) if self.drawing.sketch.as_ref().is_none_or(|sketch| sketch.block != id) => {
                let inked = self.drawing.inks.get(body);
                if !inked.unread.is_empty() {
                    problems.push(Problem::drawing(&inked.unread));
                }
            }
            _ => {}
        }
        problems
    }

    /// The block editor, its text placed exactly where the rendered text sits, at the size and weight
    /// the block renders in once it is a heading.
    /// Typst calls in it are coloured, and resting on a function's name describes the function.
    fn render_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (scale, heading) = {
            let value = self.editor.read(cx).value();
            (crate::format::heading_scale(&value), crate::format::is_heading(&value))
        };
        self.mark_calls(cx);
        // The Editor Asks for the Card of Each File in Its Text by the Call That Writes It.
        let cards: HashMap<SharedString, InlineFile> = {
            let value = self.editor.read(cx).value();
            let spans = file_block::spans(&value);
            spans.into_iter().map(|(range, held)| (value[range].to_owned().into(), held)).collect()
        };
        let outliner = cx.entity().downgrade();
        let opened: Rc<HashMap<SharedString, InlineFile>> = Rc::new(cards);
        let (drawn, drawer, clicked) = (opened.clone(), outliner.clone(), outliner.clone());
        let editor = self.editor.clone();
        div()
            .id("block-editor")
            .key_context("BlockEditor")
            .w_full()
            .on_action(cx.listener(Self::fix_spelling))
            .on_action(cx.listener(Self::on_file_command))
            // A Press Is on No File Until the File's Card Says So.
            .capture_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, _, _| this.pressed_file = None))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| this.hover_call(event.position, window, cx)))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered {
                    this.close_call_docs(cx);
                }
            }))
            .when(heading, |editor| editor.font_weight(FontWeight::BOLD))
            // The multi-line editor pads its text by the medium input insets
            // (10 horizontal, 8 vertical) inside its own layout, so negative
            // margins put the caret line exactly where the rendered text sits.
            .child(
                div().mx(px(-EDITOR_INSET_X)).my(px(-EDITOR_INSET_Y)).child(
                    Textarea::new(&self.editor)
                        .appearance(false)
                        .p_0()
                        .text_size(text_px(cx) * scale)
                        .line_height(line_px(cx) * scale)
                        .token(move |token, _, cx| {
                            let card = drawn.get(token.token().text()).zip(drawer.upgrade());
                            card.map(|(held, outliner)| {
                                outliner.update(cx, |this, cx| {
                                    this.render_token(held, token.line_height(), token.available_width(), token.is_selected(), cx)
                                })
                            })
                            .unwrap_or_else(|| div().child(token.token().label().clone()).into_any_element())
                        })
                        .on_token_click(move |event, window, cx| {
                            let Some(held) = opened.get(event.token().text()) else { return };
                            outliner
                                .update(cx, |this, cx| {
                                    if let Some(block) = this.editing {
                                        this.open_held(block, &held.file, window, cx);
                                    }
                                })
                                .ok();
                        })
                        .context_menu(move |menu, _, cx| {
                            let on_file = clicked.upgrade().and_then(|outliner| outliner.read(cx).editor_file_menu(NativeMenu::new()));
                            on_file.unwrap_or_else(|| crate::spelling::context_menu(menu, &editor, cx))
                        }),
                ),
            )
    }

    /// A block's rendered markup; a click opens a reference or starts editing at the caret.
    fn render_text(&self, id: NodeId, body: Body, scale: f32, heading: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let row = div()
            .w_full()
            .cursor_text()
            .text_size(text_px(cx) * scale)
            .line_height(line_px(cx) * scale)
            .when(heading, |row| row.font_weight(FontWeight::BOLD));
        match body {
            Body::Text(rendered) => row.child(self.render_run(id, rendered, false, cx).w_full()),
            Body::Segments(segments) => {
                // Words and Formulas Share One Baseline: Each Word Is a Line Tall and Bottom-Aligned,
                // So a Formula Sits as Far Above the Row's Bottom as the Text's Baseline Does.
                let (size, line) = (TEXT_SIZE * zoom(cx) * scale, LINE_HEIGHT * zoom(cx) * scale);
                let system = cx.text_system();
                let font_id = system.resolve_font(&font(sans_family()));
                let (ascent, descent) = (system.ascent(font_id, px(size)), system.descent(font_id, px(size)));
                // Line Layout Centres Ascent Plus Descent in the Line; Some Platforms Report Descent as Negative.
                let below = (line - f32::from(ascent) - f32::from(descent).abs()) / 2. + f32::from(descent).abs();
                row.flex().flex_wrap().items_end().children(segments.into_iter().enumerate().flat_map(|(index, segment)| {
                    // A Row of No Height Sends What Follows a Line's End to the Next Line.
                    let ends = matches!(segment, Segment::LineEnd { more: true, .. });
                    let shown = match segment {
                        Segment::File { file, opens } => div()
                            .relative()
                            .h(px(line))
                            .max_w_full()
                            .flex()
                            .items_center()
                            .child(self.render_file(index, Holder::Text(id), &file, px(line), cx))
                            // The Room Left of a Card That Opens Its Line Puts the Caret Before It.
                            .when_some(opens, |card, caret| {
                                card.child(
                                    div()
                                        .id(("line-start", index))
                                        .test_support()
                                        .absolute()
                                        .top_0()
                                        .left(px(-TEXT_GAP))
                                        .w(px(TEXT_GAP))
                                        .h_full()
                                        .on_mouse_down(MouseButton::Left, self.edit_at(id, caret, cx)),
                                )
                            })
                            .into_any_element(),
                        // The Room After a Line Puts the Caret at Its End, and the Next Line Starts Below.
                        Segment::LineEnd { caret, blank, .. } => div()
                            .id(("line-end", index))
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .when(blank, |end| end.h(px(line)))
                            .when(!blank, |end| end.self_stretch())
                            .on_mouse_down(MouseButton::Left, self.edit_at(id, caret, cx))
                            .into_any_element(),
                        Segment::Text(rendered) => {
                            let (text, runs) = (rendered.text.clone().into(), rendered.runs.clone());
                            let run = self.render_run(id, rendered, false, cx);
                            Word { run, text, runs, size: px(size) }.into_any_element()
                        }
                        Segment::Formula { shown, caret } => self.render_formula(id, index, shown, caret, below, cx).into_any_element(),
                        Segment::Failed { source, message } => div()
                            .id(("failed", index))
                            .child(self.render_run(id, source, false, cx))
                            .tooltip(move |window, cx| Tooltip::new(message.clone()).build(window, cx))
                            .into_any_element(),
                    };
                    std::iter::once(shown).chain(ends.then(|| div().w_full().into_any_element()))
                }))
            }
        }
    }

    /// A press that puts the caret at byte `caret` of a block; with Shift it selects blocks up to it.
    fn edit_at(
        &self, id: NodeId, caret: usize, cx: &mut Context<Self>,
    ) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static + use<> {
        let outliner = cx.entity().downgrade();
        move |event, window, cx| {
            outliner
                .update(cx, |this, cx| {
                    cx.stop_propagation();
                    this.close_preview(cx);
                    match event.modifiers.shift {
                        true => this.select_to(id, window, cx),
                        false => this.edit(id, Caret::At(caret), window, cx),
                    }
                })
                .ok();
        }
    }

    /// One styled text run of a block, mapping clicks back to the source.
    pub(crate) fn render_run(&self, id: NodeId, rendered: Rendered, preview: bool, cx: &mut Context<Self>) -> Div {
        let edit_host = self.edit_host;
        let styled = text::element(&rendered);
        let layout = styled.layout().clone();
        // A Run Is One Text Element, So the Hand Shows While the Pointer Is Over One of Its Links.
        let run = (id, text::fingerprint(&rendered));
        let (hover_layout, hover_rendered) = (layout.clone(), rendered.clone());
        div()
            .child(styled)
            .when(self.link_hover == Some(run), |run| run.cursor_pointer())
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                let hit = hover_layout.index_for_position(event.position).ok().map(|index| hover_rendered.hit(index));
                let over = match hit {
                    Some(Hit::Timestamp(..)) => true,
                    Some(Hit::Caret(_)) | None => false,
                    _ => !preview,
                };
                // Resting on a Page Link or Tag Previews Its Page.
                let title = match hit {
                    Some(Hit::Reference(title)) => Some(title),
                    _ => None,
                };
                if !preview {
                    this.hover_link(run, hover_layout.bounds(), title, event.position, window, cx);
                }
                let wanted = if over { Some(run) } else { this.link_hover.filter(|current| *current != run) };
                if wanted != this.link_hover {
                    this.link_hover = wanted;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.close_preview(cx);
                    let hit = match layout.index_for_position(event.position) {
                        Ok(index) => rendered.hit(index),
                        Err(index) => match rendered.hit(index) {
                            caret @ Hit::Caret(_) => caret,
                            _ => Hit::Caret(this.workspace.read(|graph| graph.node(id).map_or(0, |node| node.content.len()))),
                        },
                    };
                    match hit {
                        Hit::Timestamp(millis, target) => {
                            window.prevent_default();
                            this.edit_host = edit_host;
                            this.play_timestamp(id, millis, target, cx);
                        }
                        _ if preview => {}
                        Hit::Reference(title) => this.open_title(&title, event.modifiers.shift, window, cx),
                        Hit::Block(block) => this.jump_to_block(block, event.modifiers.shift, window, cx),
                        Hit::Url(url) => cx.open_url(&url),
                        Hit::Caret(_) if event.modifiers.shift => this.select_to(id, window, cx),
                        Hit::Caret(offset) => this.edit(id, Caret::At(offset), window, cx),
                    }
                }),
            )
    }

    /// A typeset formula: inline on the text's baseline, or display math centred on its own line.
    /// A click edits the block with the caret inside the formula's source.
    fn render_formula(&self, id: NodeId, index: usize, shown: Shown, caret: usize, below: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let image = img(shown.image).flex_none().w(px(shown.width)).h(px(shown.height));
        let edit = cx.listener(move |this, _: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            this.edit(id, Caret::At(caret), window, cx);
        });
        let formula = div().id(("formula", index)).flex_none().on_mouse_down(MouseButton::Left, edit);
        if shown.display {
            return formula.w_full().flex().justify_center().py_1().child(image);
        }
        formula.mb(px(below - (shown.height - shown.baseline))).child(image)
    }

    /// Whether the pages of `listing` are shown under its title.
    pub(crate) fn listing_open(&self, listing: Listing) -> bool {
        match listing {
            Listing::Tagged => self.sections.tagged,
            Listing::Linked => self.sections.linked,
            Listing::Unlinked => self.sections.unlinked,
        }
    }

    /// The blocks in `listing` of `page`, by the page they are on. Unlinked references are found only
    /// while they are shown.
    pub(crate) fn groups_of(&self, page: NodeId, listing: Listing) -> Groups {
        match listing {
            Listing::Tagged => self.derived.tagging(&self.workspace, page).1.clone(),
            Listing::Linked => self.derived.linked(&self.workspace, page),
            Listing::Unlinked if self.sections.unlinked => self.derived.unlinked(&self.workspace, page),
            Listing::Unlinked => Groups::default(),
        }
    }

    /// The title of `listing` with its count, which opens and closes it, and the pages a tag tags.
    pub(crate) fn render_listing_title(&self, page: NodeId, listing: Listing, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let open = self.listing_open(listing);
        let count: usize = self.groups_of(page, listing).iter().map(|(_, blocks)| blocks.len()).sum();
        let title = |id: &'static str, title: String| Disclosure::new(id, open, title);
        let toggle = cx.listener(move |this, _: &ClickEvent, _, cx| {
            let open = match listing {
                Listing::Tagged => &mut this.sections.tagged,
                Listing::Linked => &mut this.sections.linked,
                Listing::Unlinked => &mut this.sections.unlinked,
            };
            *open = !*open;
            cx.notify();
        });
        match listing {
            Listing::Linked => v_stack().child(title("linked", plural(count, "Linked Reference")).on_click(toggle)),
            Listing::Unlinked if open => v_stack().child(title("unlinked", plural(count, "Unlinked Reference")).on_click(toggle)),
            Listing::Unlinked => v_stack().child(title("unlinked", "Unlinked References".to_owned()).on_click(toggle)),
            Listing::Tagged => {
                let tagging = self.derived.tagging(&self.workspace, page);
                let pages = self.workspace.read(|graph| {
                    tagging.0.iter().filter_map(|id| graph.node(*id).map(|_| (*id, graph.display_title(*id)))).collect::<Vec<_>>()
                });
                v_stack().gap_3().child(title("tagged", format!("{} Tagged", tagging.0.len() + count)).on_click(toggle)).when(
                    open && !pages.is_empty(),
                    |section| {
                        section.child(h_stack().flex_wrap().gap_2().children(pages.into_iter().map(|(id, title)| {
                            div()
                                .id(("tagged-page", key(id)))
                                .px_2()
                                .py_0p5()
                                .rounded(px(3.))
                                .border_1()
                                .border_color(palette.rule)
                                .cursor_pointer()
                                .hover(move |chip| chip.text_color(palette.link))
                                .child(title)
                                .on_click(self.opener(id, cx))
                        })))
                    },
                )
            }
        }
    }

    /// The referencing blocks of one source page, each with its open children.
    pub(crate) fn render_group(&self, source: NodeId, blocks: &[NodeId], cx: &mut Context<Self>) -> AnyElement {
        let (title, shown) = self.workspace.read(|graph| {
            let title = graph.display_title(source);
            let mut shown = Vec::new();
            for &block in blocks {
                shown.push((block, 0));
                if !graph.node(block).is_some_and(|node| node.collapsed) {
                    shown.extend(graph.visible(block).into_iter().map(|(child, depth)| (child, depth + 1)));
                }
            }
            (title, shown)
        });
        let rows = self.render_rows(shown, &[], cx);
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
}

/// What a block at rest shows instead of its markup.
pub(crate) enum AtRest {
    Fenced(Fenced),
    Embed(kastalia_domain::markup::Embed),
    Layout((markup::LayoutKind, usize)),
}

impl AtRest {
    /// Only ordinary text goes through inline typesetting.
    pub(crate) fn of(content: &str) -> Option<Self> {
        match BlockType::of(content) {
            BlockType::Embed(embed) => Some(Self::Embed(embed)),
            BlockType::Layout(layout) => Some(Self::Layout((layout.kind, layout.tracks))),
            kind => Fenced::of(kind).map(Self::Fenced),
        }
    }
}

/* === Public Functions === */

/// An agent's badge: its initials on its colour.
/// A page title's type: the slab face, large and semibold.
fn title_style<E: Styled>(element: E) -> E {
    element.font_family(serif_family()).text_size(ui(34.)).line_height(ui(44.)).font_weight(FontWeight::SEMIBOLD)
}

pub fn agent_badge(identity: &Identity) -> Div {
    div()
        .h(px(18.))
        .min_w(px(18.))
        .px_1()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .bg(identity.color)
        .text_color(white())
        .text_size(ui(10.))
        .font_weight(FontWeight::BOLD)
        .child(identity.badge.clone())
}

/// A changed block's flash in the agent's colour, fading out.
fn agent_flash(id: NodeId, color: Hsla, seq: i64) -> impl IntoElement {
    div().absolute().inset_0().rounded_md().bg(color.opacity(0.18)).with_animation(
        ElementId::Name(format!("agent-flash-{}-{seq}", key(id)).into()),
        Animation::new(crate::agents::FLASH).with_easing(ease_in_out),
        |flash, delta| flash.opacity(1. - delta),
    )
}

/// An agent's cursor on the block it last changed: a caret before the text. It slides in when the
/// agent arrives, standing in for typing an agent never does.
fn agent_cursor(id: NodeId, depth: usize, identity: &Identity, seq: i64) -> impl IntoElement {
    let left = depth as f32 * INDENT + TEXT_OFFSET - 5.;
    let caret = div().absolute().top(px(3.)).bottom(px(3.)).left(px(left)).w(px(2.)).rounded_full().bg(identity.color);
    div().absolute().inset_0().child(caret).with_animation(
        ElementId::Name(format!("agent-cursor-{}-{seq}", key(id)).into()),
        Animation::new(std::time::Duration::from_millis(280)).with_easing(ease_in_out),
        |cursor, delta| cursor.opacity(delta).top(px(8. * (1. - delta))),
    )
}

/// The agent's name on the block its cursor sits on, fading in with the cursor.
fn agent_tag(id: NodeId, identity: &Identity, seq: i64) -> impl IntoElement {
    h_stack()
        .px_2()
        .h(ui(18.))
        .rounded_full()
        .bg(identity.color)
        .text_color(white())
        .text_size(ui(11.))
        .line_height(ui(18.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(identity.name.clone())
        .with_animation(
            ElementId::Name(format!("agent-tag-{}-{seq}", key(id)).into()),
            Animation::new(std::time::Duration::from_millis(280)).with_easing(ease_in_out),
            |tag, delta| tag.opacity(delta),
        )
}

/// The centred page column. Measure both the text and its padding in zoomed UI units.
pub fn column(cx: &App) -> Div {
    line(cx).pb_16()
}

/// Part of the centred column, as wide as all of it.
pub(crate) fn line(cx: &App) -> Div {
    v_stack()
        .w_full()
        .when_some(cx.global::<crate::theme::ContentWidth>().0, |column, width| column.max_w(ui(f32::from(width) + 2. * COLUMN_PADDING)))
        .mx_auto()
        .px(ui(COLUMN_PADDING))
}

/// Hang the whole tree in the main column's padding so all row-relative geometry moves with it.
pub(crate) fn block_tree() -> Div {
    v_stack().ml(px(-TEXT_OFFSET))
}

/* === Private Functions === */

fn status_text(status: SharedString) -> Div {
    div().flex_1().truncate().child(status)
}

/* === Tests === */
