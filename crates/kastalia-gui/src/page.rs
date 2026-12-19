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

// Third Party Imports
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::component::Icon;
use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::agents::Identity;
use crate::app::{Caret, JOURNAL_DAYS, Outliner, Route, key};
use crate::components::{
    BlockRow, Card, Disclosure, HoverTools, INDENT, Masonry, PropertyRow, TEXT_OFFSET, Tile, ToolButton, crumb_separator, h_stack, icon,
    label, v_stack,
};
use crate::dragdrop::{DraggedBlocks, drop_line};
use crate::fenced::Fenced;
use crate::math::Shown;
use crate::page_list::tag_pill;
use crate::problem::Problem;
use crate::text::{self, Body, Hit, Rendered, Segment};
use crate::theme::{LINE_HEIGHT, MONO, SANS, SLAB, TEXT_SIZE, line_px, text_px, ui, zoom};
use kastalia_domain::graph::FAVORITE;
use kastalia_domain::markup::{self, PrefixKind};
use kastalia_domain::metadata;
use kastalia_domain::namespace::PARENT;
use kastalia_domain::task::Task;
use kastalia_domain::{File, NodeId};

/* === Constants === */

/// The narrowest an attachment tile gets before the masonry drops a column.
const TILE_MIN_WIDTH: f32 = 200.;
/// The widest an attachment tile gets, so a lone image keeps a readable size.
const TILE_MAX_WIDTH: f32 = 480.;
/// The space between attachment tiles, across and down.
const TILE_GAP: f32 = 12.;
/// How tall an attached image is shown at most; taller ones are scaled to fit.
const IMAGE_MAX_HEIGHT: f32 = 420.;
/// The height of an attachment's name row: one line of 13 px text and its padding.
const CAPTION_HEIGHT: f32 = 33.;

/// The readable column width of a page.
const COLUMN: f32 = 780.;

/// Horizontal text inset of a medium gpui-component multi-line editor.
const EDITOR_INSET_X: f32 = 10.;
/// Vertical text inset of a medium gpui-component multi-line editor.
const EDITOR_INSET_Y: f32 = 8.;

/* === Macros === */

/* === Type Aliases === */

/// Where a block is shown: the embed it is drawn in, if any, and the block.
type ShownAt = (Option<NodeId>, NodeId);

/* === Structs === */

/// The attachments of the blocks shown: the width each block's masonry had when last laid out,
/// by the embed it is shown in and the block, and the pixel size of each attached image, read
/// from its header once per blob.
#[derive(Default)]
pub struct Attachments {
    widths: RefCell<HashMap<ShownAt, Rc<Cell<f32>>>>,
    sizes: RefCell<HashMap<String, Option<(u32, u32)>>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Attachments {
    /// Where the masonry of `block` shown in the embed `host` keeps its laid-out width.
    pub fn width(&self, host: Option<NodeId>, block: NodeId) -> Rc<Cell<f32>> {
        self.widths.borrow_mut().entry((host, block)).or_default().clone()
    }

    /// The width and height in pixels of the image stored at `path`, read from its header once
    /// per blob; `None` when it does not read.
    pub fn image_size(&self, hash: &str, path: &std::path::Path) -> Option<(u32, u32)> {
        if let Some(size) = self.sizes.borrow().get(hash) {
            return *size;
        }
        // Blobs Are Stored Without an Extension, So the Format Is Read From the Header.
        let size = image::ImageReader::open(path)
            .and_then(|reader| reader.with_guessed_format())
            .ok()
            .and_then(|reader| reader.into_dimensions().ok());
        self.sizes.borrow_mut().insert(hash.to_owned(), size);
        size
    }
}

impl Outliner {
    pub(crate) fn render_main(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let body: AnyElement = match self.route {
            Route::Journals => self.render_journals(cx).into_any_element(),
            Route::Page(page) => self.render_page(page, cx).into_any_element(),
            Route::Block(block) => self.render_zoom(block, cx).into_any_element(),
            Route::Pages => self.render_all_pages(cx).into_any_element(),
            Route::Tags => self.render_tags(cx).into_any_element(),
            Route::Properties => self.render_properties(cx).into_any_element(),
            Route::Tasks => self.render_tasks(cx).into_any_element(),
            Route::Graph => self.render_graph(cx).into_any_element(),
            Route::Graphs => self.render_graphs(cx).into_any_element(),
        };
        v_stack()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(self.render_toolbar(cx))
            .children(self.render_find(cx))
            .child(div().id("main").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.main_scroll).child(body))
            .when_some(
                self.status.clone().map(|text| (text, true)).or_else(|| self.notice.clone().map(|text| (text, false))),
                |main, (status, problem)| {
                    main.child(
                        h_stack()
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
                },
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
            .when_some(self.sharing_line(), |bar, line| {
                bar.child(div().px_2().text_size(ui(12.)).text_color(palette.muted).flex_shrink_0().child(line))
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
    fn render_page(&self, page: NodeId, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let shown = self.workspace.read(|graph| {
            let node = graph.node(page)?;
            let properties: Vec<_> = node
                .properties
                .iter()
                // The Parent Shows as the Path Above the Title; Description and Tags Show Under It.
                .filter(|(key, _)| key.as_str() != FAVORITE && key.as_str() != PARENT && !metadata::is_reserved(key))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            let mut path = graph.page_path(page);
            path.pop();
            let description = node.properties.get(metadata::DESCRIPTION).map(|property| property.value.clone());
            Some((
                kastalia_domain::namespace::display(&graph.short_title(page)),
                path,
                description,
                metadata::tags(node),
                properties,
                node.journal.is_some(),
            ))
        });
        let Some((title, path, description, tags, properties, journal)) = shown else {
            return column().child("This page no longer exists.");
        };
        let favorite = self.derived.favorites(&self.workspace).contains(&page);
        let is_tag = self.workspace.read(|graph| graph.node(page).is_some_and(kastalia_domain::tag::is_tag));
        column()
            .pt_10()
            .when(!path.is_empty(), |column| column.child(self.render_path(&path, cx)))
            .child(
                h_stack()
                    .group("title")
                    .gap_3()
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
                    .child(
                        div()
                            .id("favorite")
                            .cursor_pointer()
                            .when(!favorite, |star| star.opacity(0.).group_hover("title", |style| style.opacity(1.)))
                            .child(icon("star", if favorite { palette.bronze } else { palette.faint }, 18.))
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle_favorite(page, cx))),
                    )
                    .child(
                        Button::new("page-more")
                            .icon(Icon::empty().path("icons/ellipsis.svg"))
                            .ghost()
                            .small()
                            .tooltip("More")
                            .dropdown_menu_with_anchor(Anchor::TopLeft, self.page_menu(page, cx)),
                    ),
            )
            .when_some(description, |page_column, description| {
                page_column.child(
                    h_stack()
                        .id("description")
                        .group("description")
                        .gap_2()
                        .pb_2()
                        .text_size(ui(15.))
                        .text_color(palette.muted)
                        .child(div().child(description))
                        .child(
                            div()
                                .id("remove-description")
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
                    .child(div().w(px(320.)).pt_1().child(Input::new(&self.new_property).small().appearance(false).text_size(ui(13.)))),
            )
            .child(div().h_px().bg(palette.rule).mb_3())
            .child(self.render_outline(page, cx))
            .child(self.render_child_pages(page, cx))
            .child(self.render_references(page, cx))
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
            .when(!journal, |title| {
                title.cursor_text().on_click(cx.listener(move |this, _, window, cx| this.start_rename(page, window, cx)))
            })
            .child(title_style(div().id("page-title-text")).child(title).context_menu(self.page_menu(page, cx)))
            .into_any_element()
    }

    fn render_path(&self, path: &[(NodeId, String)], cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        h_stack().gap_1p5().flex_wrap().text_size(ui(13.)).text_color(palette.muted).children(path.iter().enumerate().flat_map(
            |(position, (above, title))| {
                let link = div()
                    .id(("page-path", key(*above)))
                    .cursor_pointer()
                    .hover(|link| link.text_color(palette.link))
                    .child(title.clone())
                    .on_click(self.opener(*above, cx))
                    .context_menu(self.page_menu(*above, cx))
                    .into_any_element();
                let separator = (position > 0).then(|| crumb_separator(&palette).into_any_element());
                separator.into_iter().chain(std::iter::once(link))
            },
        ))
    }

    /// The toolbar's breadcrumb: the graph's name, then `trail`, each page in it a link.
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
    fn render_child_pages(&self, page: NodeId, cx: &mut Context<Self>) -> impl IntoElement {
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
                .child(Disclosure::new("child-pages", self.child_pages_open, heading).on_click(cx.listener(|this, _, _, cx| {
                    this.child_pages_open = !this.child_pages_open;
                    cx.notify();
                })))
                .when(self.child_pages_open, |section| {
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

    /// Today and earlier journal days, newest first, as one stream.
    fn render_journals(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let journals = self.derived.journals(&self.workspace);
        let days: Vec<(NodeId, String)> = self
            .workspace
            .read(|graph| journals.iter().take(JOURNAL_DAYS).filter_map(|page| Some((*page, graph.node(*page)?.name.clone()))).collect());
        column().pt_10().children(days.into_iter().enumerate().map(|(index, (page, title))| {
            v_stack()
                .id(("journal", key(page)))
                .when(index > 0, |day| day.mt_8().pt_8().border_t_1().border_color(palette.rule))
                .child(
                    div()
                        .id("title")
                        .pb_3()
                        .font_family(SLAB)
                        .text_size(ui(26.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .hover(|title| title.text_color(palette.link))
                        .child(title)
                        .on_click(self.opener(page, cx))
                        .context_menu(self.page_menu(page, cx)),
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
                    .text_size(text_px(cx))
                    .line_height(line_px(cx))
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
        self.render_block_in(id, depth, &[], cx)
    }

    /// One block shown inside `hosts`: the embeds and reference lists it is drawn in, outermost
    /// first. A block shown in two places edits only where it was clicked.
    pub(crate) fn render_block_in(&self, id: NodeId, depth: usize, hosts: &[NodeId], cx: &mut Context<Self>) -> AnyElement {
        let host = hosts.last().copied();
        let editing = self.editing == Some(id) && self.edit_host == host;
        // Markup Is Laid Out Inside the Read, So the Text Is Never Copied Out of the Graph.
        let shown = self.workspace.read(|graph| {
            let node = graph.node(id)?;
            // A Fenced Block Is Drawn as Its Diagram or Code; Any Other as Its Markup, with Formulas
            // Typeset Only While the Block Is Not Being Edited; the Editor Shows Their Source.
            let scale = crate::format::heading_scale(&node.content);
            let rendered = (!editing).then(|| match Fenced::of(&node.content) {
                Some(fenced) => Err(AtRest::Fenced(fenced)),
                None => match kastalia_domain::markup::embed(&node.content) {
                    Some(embed) => Err(AtRest::Embed(embed)),
                    None => Ok((
                        text::body(&node.content, &self.palette, &self.math, &self.snippets, scale, &|target| graph.ref_text(target)),
                        scale,
                        crate::format::is_heading(&node.content),
                    )),
                },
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
            let siblings = node.parent.and_then(|parent| graph.node(parent)).map_or(0, |parent| parent.children.len());
            let spacer = siblings > 1
                && node.content.trim().is_empty()
                && node.children.is_empty()
                && node.files.is_empty()
                && node.properties.is_empty();
            let template = node.properties.get(kastalia_domain::template::TEMPLATE).map(|name| name.value.clone());
            Some((rendered, !node.children.is_empty(), node.collapsed, node.files.clone(), spacer, Task::of(node), template, number, scale))
        });
        let Some((rendered, parent, collapsed, files, spacer, task, template, number, scale)) = shown else {
            return div().into_any_element();
        };
        // While Edited, the Block Takes the Size of the Text Typed, So a New Heading Grows at Once.
        let scale = if editing { crate::format::heading_scale(&self.editor.read(cx).value()) } else { scale };
        // Snippets the Block Was Missing Are Asked for Now, Off the UI Thread.
        self.snippets.start(cx);
        // Find Matches Are Painted on the Rendered Text, and the Current One Is Scrolled To.
        let marks = self.find_marks(id, cx);
        let rendered = rendered.map(|rendered| rendered.map(|(body, scale, heading)| (body.mark(&marks), scale, heading)));
        let reveals = self.find_reveals(id, cx);
        let problems = self.block_problems(&rendered, cx);
        let text = match rendered {
            Some(Ok((rendered, scale, heading))) => self.render_text(id, rendered, scale, heading, cx).into_any_element(),
            Some(Err(AtRest::Fenced(fenced))) => self.render_fenced(id, fenced, cx),
            Some(Err(AtRest::Embed(embed))) => self.render_embed(id, embed, hosts, cx),
            None => {
                // The Slash Palette and the Link List Open Under the Editor, Painted Above the Blocks That Follow.
                let top = line_px(cx) + px(6.);
                let editor = div()
                    .relative()
                    .w_full()
                    .when(self.coding.is_some(), |editor| editor.child(self.render_code_editor(cx)))
                    .when(self.coding.is_none(), |editor| editor.child(self.render_editor(cx)))
                    .when(self.coding.is_none(), |editor| {
                        editor.child(deferred(div().absolute().top(px(-36.)).left_0().child(self.format_bar.clone())).with_priority(1))
                    })
                    .when_some(self.render_slash(cx), |editor, palette| {
                        editor.child(deferred(div().absolute().top(top).left_0().child(palette)).with_priority(1))
                    })
                    .when_some(self.render_completion(cx), |editor, list| {
                        editor.child(deferred(div().absolute().top(top).left_0().child(list)).with_priority(1))
                    })
                    .into_any_element();
                self.render_diagram_editor(editor, cx)
            }
        };
        // A Task Shows Its Status Marker Before the Text, Its Chips and Time Log Under It, and Fades Once Closed.
        let closed = task.as_ref().is_some_and(|task| task.status.closed()) && !editing;
        let text = match &task {
            Some(task) => h_stack()
                .items_start()
                .w_full()
                .child(self.render_task_marker(id, task.status, cx))
                .child(div().flex_1().min_w_0().when(closed, |text| text.opacity(0.55)).child(text))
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
        let referrers = (references > 0 && self.refs_open.contains(&id)).then(|| self.render_referrers(id, hosts, cx));
        let badge = template.map(|name| self.render_template_badge(id, name, cx).into_any_element());
        let chips = task.as_ref().and_then(|task| self.render_task_chips(id, task, cx));
        let logbook = task.as_ref().and_then(|task| self.render_logbook(id, task));
        let body = v_stack()
            .w_full()
            .child(text)
            .when_some(badge, |body, badge| body.child(badge))
            .when_some(chips, |body, chips| body.child(div().pl(px(22.)).child(chips)))
            .when_some(logbook, |body, logbook| body.child(div().pl(px(22.)).child(logbook)))
            .when(!files.is_empty(), |body| body.child(self.render_files(id, host, files, cx)))
            .when(!problems.is_empty(), |body| body.child(self.render_problems(id, problems, cx)))
            .when_some(referrers, |body, referrers| body.child(referrers));
        let palette = self.palette;
        // An Agent's Change Flashes in Its Colour, and Its Cursor Sits on the Block It Last Changed.
        let now = Instant::now();
        let (flash, cursor) = match self.agents.is_empty() {
            true => (None, None),
            false => (self.agents.flash(id, now), self.agents.cursor_at(id, now)),
        };
        let selected = self.selected_now.contains(&id);
        let dragged = self.dragged(id);
        // A Click on the Bullet Zooms Into the Block; a Drag Moves It.
        let zoom = cx.listener(move |this, _: &ClickEvent, window, cx| this.zoom_into(id, window, cx));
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
            .when(reveals, |row| row.child(crate::find::reveal_marker(self.find.reveal.clone(), self.main_scroll.clone())))
            .child(
                BlockRow::new(("block", key(id)), depth, body.into_any_element())
                    .spacer(spacer && !editing)
                    .number(number)
                    .line_scale(scale)
                    .when(parent, |row| row.children(collapsed, cx.listener(move |this, _, _, cx| this.toggle(id, cx))))
                    .bullet(move |bullet| {
                        bullet
                            .cursor_grab()
                            .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                            .on_click(zoom)
                            .context_menu(move |popup, _, _| crate::blockref::bullet_menu(popup, id))
                            .into_any_element()
                    }),
            )
            .when_some(drop, |row, place| row.child(drop_line(place, depth, &palette)))
            .when_some(cursor, |row, (identity, seq)| row.child(agent_cursor(id, depth, &identity, seq)))
            .into_any_element()
    }

    /// What keeps a block at rest from showing as written, each shown as an error card under it.
    /// A block being edited shows none: its editor and preview say what is wrong as it is typed.
    fn block_problems(&self, rendered: &Option<Result<(Body, f32, bool), AtRest>>, cx: &mut Context<Self>) -> Vec<Problem> {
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
            }
            Some(Err(AtRest::Fenced(Fenced::Diagram(source)))) => {
                if let crate::diagram::State::Failed(message) = self.diagrams.state(source, cx) {
                    problems.push(Problem::diagram(message));
                }
            }
            Some(Err(AtRest::Fenced(Fenced::Drawing(body)))) => {
                let inked = self.inks.get(body);
                if !inked.unread.is_empty() {
                    problems.push(Problem::drawing(&inked.unread));
                }
            }
            _ => {}
        }
        problems
    }

    /// A block's attached files as tiles in a masonry that fills across first: an image shows
    /// above its name, any other file as its name alone. A click on the name opens the file with
    /// the system's default app, a right-click offers Open and Download, and the cross detaches it.
    fn render_files(&self, block: NodeId, host: Option<NodeId>, files: Vec<File>, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let scale = zoom(cx);
        let caption = CAPTION_HEIGHT * scale;
        let tiles: Vec<Tile> = files
            .into_iter()
            .map(|file| {
                let path = self.workspace.blobs().local_path(&file.hash).ok();
                let image = file.mime.starts_with("image/") && file.mime != "image/svg+xml";
                let id = file.id;
                let (opened, menu, copied, image_menu) = (file.clone(), file.clone(), file.clone(), file.clone());
                let outliner = cx.entity().downgrade();
                let image_outliner = outliner.clone();
                let name = h_stack()
                    .id(SharedString::from(format!("file-{id}")))
                    .w_full()
                    .gap_2()
                    .px_2p5()
                    .py_1p5()
                    .text_size(ui(13.))
                    .cursor_pointer()
                    .hover(move |name| name.bg(palette.rule.opacity(0.5)))
                    .child(icon(if image { "image" } else { "paperclip" }, palette.muted, 14.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(if path.is_some() { palette.ink } else { palette.faint })
                            .child(file.name.clone()),
                    )
                    .child(div().flex_shrink_0().font_family(MONO).text_size(ui(11.)).text_color(palette.faint).child(size_text(file.size)))
                    .child(
                        div()
                            .id("detach")
                            .flex_shrink_0()
                            .opacity(0.)
                            .group_hover("file", |cross| cross.opacity(1.))
                            .child(icon("x", palette.muted, 12.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.detach(block, id, cx);
                            })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.open_file(&opened, cx)))
                    .context_menu(move |popup, _, _| file_menu(popup, &outliner, block, &menu));
                // An Image Fills Its Column Without Growing Past Its Own Width or a Screen's Height.
                let pixels = path.as_ref().filter(|_| image).map(|path| self.attachments.image_size(&file.hash, path));
                let fitted = move |column: f32| -> (f32, f32) {
                    match pixels.flatten() {
                        Some((width, height)) => {
                            let (width, height) = (width.max(1) as f32, height.max(1) as f32);
                            let shown = column.min(width * scale);
                            let tall = shown * height / width;
                            // A Tall Image Is Narrowed With Its Height, So It Keeps Its Shape.
                            let most = IMAGE_MAX_HEIGHT * scale;
                            if tall > most { (most * width / height, most) } else { (shown, tall) }
                        }
                        None => (column, column * 0.75),
                    }
                };
                let picture = path.filter(|_| image).map(|path| {
                    let copy = cx.listener(move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                        this.copy_file(&copied, cx)
                    });
                    move |column: f32| {
                        let (width, height) = fitted(column);
                        div()
                            .id(SharedString::from(format!("image-{id}")))
                            .flex()
                            .justify_center()
                            .bg(palette.plate)
                            .child(
                                HoverTools::new(
                                    SharedString::from(format!("image-tools-{id}")),
                                    img(path).w(px(width)).h(px(height)).object_fit(ObjectFit::Contain),
                                )
                                .tool(ToolButton::new("copy", "copy").on_click(copy)),
                            )
                            .context_menu(move |popup, _, _| file_menu(popup, &image_outliner, block, &image_menu))
                    }
                });
                let shows_picture = picture.is_some();
                let tile = move |column: f32| {
                    v_stack()
                        .id(SharedString::from(format!("file-tile-{id}")))
                        .group("file")
                        .w_full()
                        .overflow_hidden()
                        .rounded_md()
                        .border_1()
                        .border_color(palette.rule)
                        .bg(if shows_picture { palette.ground } else { palette.plate })
                        .children(picture.map(|picture| picture(column)))
                        .child(name)
                        .into_any_element()
                };
                Tile::sized(tile, move |column| if shows_picture { fitted(column).1 + caption } else { caption })
            })
            .collect();
        div().w_full().pt_2().pb_3().child(
            Masonry::new(
                ("attachments", key(block)),
                self.attachments.width(host, block),
                TILE_MIN_WIDTH * scale,
                TILE_MAX_WIDTH * scale,
                TILE_GAP * scale,
            )
            .tiles(tiles),
        )
    }

    /// The block editor, its text placed exactly where the rendered text sits, at the size and weight
    /// the block renders in once it is a heading.
    fn render_editor(&self, cx: &App) -> impl IntoElement {
        let (scale, heading) = {
            let value = self.editor.read(cx).value();
            (crate::format::heading_scale(&value), crate::format::is_heading(&value))
        };
        div()
            .key_context("BlockEditor")
            .w_full()
            .when(heading, |editor| editor.font_weight(FontWeight::BOLD))
            // The multi-line editor pads its text by the medium input insets
            // (10 horizontal, 8 vertical) inside its own layout, so negative
            // margins put the caret line exactly where the rendered text sits.
            .child(
                div().mx(px(-EDITOR_INSET_X)).my(px(-EDITOR_INSET_Y)).child(
                    Textarea::new(&self.editor).appearance(false).p_0().text_size(text_px(cx) * scale).line_height(line_px(cx) * scale),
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
            Body::Text(rendered) => row.child(self.render_run(id, rendered, cx).w_full()),
            Body::Segments(segments) => {
                // Words and Formulas Share One Baseline: Each Word Is a Line Tall and Bottom-Aligned,
                // So a Formula Sits as Far Above the Row's Bottom as the Text's Baseline Does.
                let (size, line) = (TEXT_SIZE * zoom(cx) * scale, LINE_HEIGHT * zoom(cx) * scale);
                let system = cx.text_system();
                let font_id = system.resolve_font(&font(SANS));
                let (ascent, descent) = (system.ascent(font_id, px(size)), system.descent(font_id, px(size)));
                // Line Layout Centres Ascent Plus Descent in the Line; Some Platforms Report Descent as Negative.
                let below = (line - f32::from(ascent) - f32::from(descent).abs()) / 2. + f32::from(descent).abs();
                row.flex().flex_wrap().items_end().children(segments.into_iter().enumerate().map(|(index, segment)| {
                    match segment {
                        Segment::Text(rendered) => self.render_run(id, rendered, cx).into_any_element(),
                        Segment::Formula { shown, caret } => self.render_formula(id, index, shown, caret, below, cx).into_any_element(),
                        Segment::Failed { source, message } => div()
                            .id(("failed", index))
                            .child(self.render_run(id, source, cx))
                            .tooltip(move |window, cx| Tooltip::new(message.clone()).build(window, cx))
                            .into_any_element(),
                    }
                }))
            }
        }
    }

    /// One styled text run of a block, mapping clicks back to the source.
    fn render_run(&self, id: NodeId, rendered: Rendered, cx: &mut Context<Self>) -> Div {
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
                let over = matches!(hit, Some(Hit::Reference(_) | Hit::Url(_) | Hit::Block(_)));
                // Resting on a Page Link or Tag Previews Its Page.
                let title = match hit {
                    Some(Hit::Reference(title)) => Some(title),
                    _ => None,
                };
                this.hover_link(run, title, event.position, window, cx);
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
                            Hit::Reference(_) | Hit::Url(_) | Hit::Block(_) => {
                                Hit::Caret(this.workspace.read(|graph| graph.node(id).map_or(0, |node| node.content.len())))
                            }
                            caret => caret,
                        },
                    };
                    match hit {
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

    /// Linked references, open by default, and unlinked references, computed only when opened.
    fn render_references(&self, page: NodeId, cx: &mut Context<Self>) -> impl IntoElement {
        let tagging = self.derived.tagging(&self.workspace, page);
        let (tagged_pages, tagged_blocks) = (&tagging.0, &tagging.1);
        let tagged_count = tagged_pages.len() + tagged_blocks.iter().map(|(_, blocks)| blocks.len()).sum::<usize>();
        let palette = self.palette;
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
            // What a Tag Tags Is Listed Apart From What Links to It.
            .when(tagged_count > 0, |sections| {
                let pages = self.workspace.read(|graph| {
                    tagged_pages.iter().filter_map(|id| graph.node(*id).map(|_| (*id, graph.display_title(*id)))).collect::<Vec<_>>()
                });
                sections.child(
                    v_stack()
                        .gap_3()
                        .child(Disclosure::new("tagged", self.tagged_open, format!("{tagged_count} Tagged")).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.tagged_open = !this.tagged_open;
                                cx.notify();
                            },
                        )))
                        .when(self.tagged_open && !pages.is_empty(), |section| {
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
                        })
                        .when(self.tagged_open, |section| {
                            section.children(tagged_blocks.iter().map(|(source, blocks)| self.render_group(*source, blocks, cx)))
                        }),
                )
            })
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
}

/// What a block at rest shows instead of its markup.
enum AtRest {
    Fenced(Fenced),
    Embed(kastalia_domain::markup::Embed),
}

/* === Public Functions === */

/// An agent's badge: its initials on its colour.
/// A page title's type: the slab face, large and semibold.
fn title_style<E: Styled>(element: E) -> E {
    element.font_family(SLAB).text_size(ui(34.)).line_height(ui(44.)).font_weight(FontWeight::SEMIBOLD)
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

/// An agent's cursor on the block it last changed: a caret before the text and its name above the
/// row's end. It slides in when the agent arrives, standing in for typing an agent never does.
fn agent_cursor(id: NodeId, depth: usize, identity: &Identity, seq: i64) -> impl IntoElement {
    let left = depth as f32 * INDENT + TEXT_OFFSET - 5.;
    let caret = div().absolute().top(px(3.)).bottom(px(3.)).left(px(left)).w(px(2.)).rounded_full().bg(identity.color);
    let tag = h_stack()
        .absolute()
        .top(px(-9.))
        .right(px(4.))
        .px_2()
        .h(px(18.))
        .rounded_full()
        .bg(identity.color)
        .text_color(white())
        .text_size(ui(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(identity.name.clone());
    div().absolute().inset_0().child(caret).child(tag).with_animation(
        ElementId::Name(format!("agent-cursor-{}-{seq}", key(id)).into()),
        Animation::new(std::time::Duration::from_millis(280)).with_easing(ease_in_out),
        |cursor, delta| cursor.opacity(delta).top(px(8. * (1. - delta))),
    )
}

/// The centred, width-limited page column.
pub fn column() -> Div {
    div().flex().flex_col().w_full().max_w(px(COLUMN)).mx_auto().px_12().pb_16()
}

/* === Private Functions === */

/// An attached file's right-click menu: Open, Download, Copy for images, and Delete, which detaches
/// it as an undoable edit; its blob is freed the next time the graph opens.
fn file_menu(popup: PopupMenu, outliner: &WeakEntity<Outliner>, block: NodeId, file: &File) -> PopupMenu {
    let (open, download, copy, delete) = (outliner.clone(), outliner.clone(), outliner.clone(), outliner.clone());
    let (to_open, to_download, to_copy, id) = (file.clone(), file.clone(), file.clone(), file.id);
    popup
        .item(PopupMenuItem::new("Open").on_click(move |_, _, cx| {
            open.update(cx, |this, cx| this.open_file(&to_open, cx)).ok();
        }))
        .item(PopupMenuItem::new("Download").on_click(move |_, _, cx| {
            download.update(cx, |this, cx| this.download_file(&to_download, cx)).ok();
        }))
        .when(crate::clipboard::is_image(&file.mime), |popup| {
            popup.item(PopupMenuItem::new("Copy Image").on_click(move |_, _, cx| {
                copy.update(cx, |this, cx| this.copy_file(&to_copy, cx)).ok();
            }))
        })
        .separator()
        .item(PopupMenuItem::new("Delete").on_click(move |_, _, cx| {
            delete.update(cx, |this, cx| this.detach(block, id, cx)).ok();
        }))
}

/// A byte count for people: `512 B`, `14 KB`, `3.2 MB`.
fn size_text(size: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if size < 1024 {
        return format!("{size} B");
    }
    let mut value = size as f64 / 1024.;
    let mut unit = 0;
    while value >= 1024. && unit + 1 < UNITS.len() {
        value /= 1024.;
        unit += 1;
    }
    match value < 10. {
        true => format!("{value:.1} {}", UNITS[unit]),
        false => format!("{value:.0} {}", UNITS[unit]),
    }
}

fn status_text(status: SharedString) -> Div {
    div().flex_1().truncate().child(status)
}

/* === Tests === */
