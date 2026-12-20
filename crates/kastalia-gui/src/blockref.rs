/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Block references and embeds in the outline. A `((id))` shows the referenced block's text, and a
// click on it jumps to that block. A referenced block shows a count of the blocks referencing it,
// which opens them under it, editable in place. A block written as one `{{embed …}}` shows the
// embedded block with its children, or a page's blocks, in a frame where they edit in place.
//
// The same block can be on screen twice, on its page and in an embed or a reference list, so a
// block is drawn inside the hosts it is shown in, and the editor opens only in the copy that was
// pressed: each block row notes its innermost host as a press goes down through it.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Caret, Outliner, key};
use crate::components::{Card, h_stack, icon, v_stack};
use crate::theme::{MONO, line_px, text_px, ui};
use kastalia_domain::markup::{self, Embed};
use kastalia_domain::{Kind, NodeId};

/* === Constants === */

/// How many embeds and reference lists deep a block is still drawn.
const MAX_HOSTS: usize = 6;

/* === Implementations === */

impl Outliner {
    /// A block written as an embed: the embedded block and its children, or a page's blocks, in a
    /// frame headed by where they come from. A press on the frame's head edits the embed itself.
    pub(crate) fn render_embed(&self, host: NodeId, embed: Embed, hosts: &[NodeId], cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let looped = hosts.contains(&host) || hosts.len() >= MAX_HOSTS;
        let (source, title, rows) = self.workspace.read(|graph| match &embed {
            Embed::Block(target) => match graph.node(*target).filter(|node| node.kind == Kind::Block) {
                Some(node) => {
                    let page = graph.page_of(*target);
                    let title = page.map(|page| graph.display_title(page)).unwrap_or_default();
                    let mut rows = vec![(*target, 0)];
                    if !node.collapsed {
                        rows.extend(graph.visible(*target).into_iter().map(|(child, depth)| (child, depth + 1)));
                    }
                    (Some(*target), title, rows)
                }
                None => (None, String::new(), Vec::new()),
            },
            Embed::Page(name) => match graph.find_page(name).and_then(|page| Some((page, graph.node(page)?))) {
                Some((page, _)) => (Some(page), graph.display_title(page), graph.visible(page)),
                None => (None, name.clone(), Vec::new()),
            },
        });
        let page_embed = matches!(embed, Embed::Page(_));
        let missing = match (&source, page_embed) {
            (None, true) => Some(format!("No Page Named {title}")),
            (None, false) => Some("Missing Block".to_owned()),
            _ if looped => Some("This Embed Shows Itself".to_owned()),
            _ => None,
        };
        let head = h_stack()
            .id(("embed-head", key(host)))
            .gap_1p5()
            .pb_1()
            .text_size(ui(12.))
            .text_color(palette.faint)
            .cursor_text()
            .child(icon(if page_embed { "file-text" } else { "quote" }, palette.faint, 12.))
            .child(if page_embed { "Page Embed" } else { "Block Embed" })
            .when(!title.is_empty() && source.is_some(), |head| {
                head.child("·").child(
                    div()
                        .id(("embed-source", key(host)))
                        .text_color(palette.muted)
                        .cursor_pointer()
                        .hover(move |link| link.text_color(palette.link))
                        .child(title.clone())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                match (source, page_embed) {
                                    (Some(page), true) if event.modifiers.shift => this.open_aside(page, cx),
                                    (Some(page), true) => this.open(page, window, cx),
                                    (Some(block), false) => this.jump_to_block(block, event.modifiers.shift, window, cx),
                                    _ => {}
                                }
                            }),
                        ),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.edit(host, Caret::End, window, cx);
                }),
            );
        let mut inner = hosts.to_vec();
        inner.push(host);
        let body = match missing {
            Some(text) => div().text_size(text_px(cx)).line_height(line_px(cx)).text_color(palette.faint).child(text).into_any_element(),
            None if rows.is_empty() => {
                div().text_size(text_px(cx)).line_height(line_px(cx)).text_color(palette.faint).child("Empty Page").into_any_element()
            }
            None => v_stack().children(self.render_rows(rows, &inner, cx)).into_any_element(),
        };
        v_stack()
            .id(("embed", key(host)))
            .w_full()
            .my_0p5()
            .px_2()
            .py_1p5()
            .rounded_md()
            .border_1()
            .border_color(palette.rule)
            .bg(palette.plate.opacity(0.35))
            .child(head)
            .child(body)
            .into_any_element()
    }

    /// The count beside a referenced block; a press opens or closes the referencing blocks under it.
    pub(crate) fn render_ref_count(&self, block: NodeId, count: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let open = self.refs_open.contains(&block);
        div()
            .id(("refs", key(block)))
            .flex_none()
            .ml_2()
            .mt(px(3.))
            .px_1p5()
            .rounded(px(8.))
            .bg(if open { palette.accent.opacity(0.18) } else { palette.plate })
            .font_family(MONO)
            .text_size(ui(11.))
            .text_color(if open { palette.ink } else { palette.muted })
            .cursor_pointer()
            .hover(move |pill| pill.text_color(palette.ink))
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(if count == 1 {
                    "1 Reference".to_owned()
                } else {
                    format!("{count} References")
                })
                .build(window, cx)
            })
            .child(count.to_string())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if !this.refs_open.remove(&block) {
                        this.refs_open.insert(block);
                    }
                    cx.notify();
                }),
            )
    }

    /// The blocks referencing `block`, grouped by page, each with its open children.
    pub(crate) fn render_referrers(&self, block: NodeId, hosts: &[NodeId], cx: &mut Context<Self>) -> AnyElement {
        if hosts.contains(&block) || hosts.len() >= MAX_HOSTS {
            return div().into_any_element();
        }
        let mut inner = hosts.to_vec();
        inner.push(block);
        let groups = self.workspace.read(|graph| {
            self.workspace
                .index()
                .block_referrers(graph, block)
                .into_iter()
                .map(|(page, blocks)| {
                    let title = graph.display_title(page);
                    let mut rows = Vec::new();
                    for referrer in blocks {
                        rows.push((referrer, 0));
                        if !graph.node(referrer).is_some_and(|node| node.collapsed) {
                            rows.extend(graph.visible(referrer).into_iter().map(|(child, depth)| (child, depth + 1)));
                        }
                    }
                    (page, title, rows)
                })
                .collect::<Vec<_>>()
        });
        v_stack()
            .pt_1()
            .pb_1()
            .gap_2()
            .children(groups.into_iter().map(|(page, title, rows)| {
                let rows: Vec<AnyElement> = self.render_rows(rows, &inner, cx);
                Card::new(SharedString::from(format!("referrers-{block}-{page}")), title).on_title(self.opener(page, cx)).children(rows)
            }))
            .into_any_element()
    }

    /// Goes to `block` on its page and edits it there, or opens its page beside the main column.
    pub(crate) fn jump_to_block(&mut self, block: NodeId, aside: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.workspace.read(|graph| graph.page_of(block)) else {
            self.notice = Some("That block was deleted.".into());
            return cx.notify();
        };
        if aside {
            return self.open_aside(page, cx);
        }
        self.commit_text(window, cx);
        self.open(page, window, cx);
        self.reveal(block, cx);
        self.edit_host = None;
        self.edit(block, Caret::End, window, cx);
    }

    /// Whether the embed or reference list of `host` shows `block`, so the editor can open there.
    pub(crate) fn host_shows(&self, host: NodeId, block: NodeId) -> bool {
        self.workspace.read(|graph| {
            let Some(node) = graph.node(host) else { return false };
            if markup::fence(&node.content).is_some_and(|fence| fence.language == kastalia_domain::query::LANGUAGE) {
                return self.query_shows(host, block);
            }
            match markup::embed(&node.content) {
                Some(Embed::Block(target)) => graph.is_within(block, target),
                Some(Embed::Page(title)) => graph.find_page(&title).is_some_and(|page| graph.is_within(block, page)),
                None => self
                    .workspace
                    .index()
                    .block_referrers(graph, host)
                    .iter()
                    .flat_map(|(_, blocks)| blocks)
                    .any(|referrer| graph.is_within(block, *referrer)),
            }
        })
    }
}

/* === Public Functions === */

/// The menu on a block's bullet: copying a reference to the block or an embed of it, and turning
/// the block into a page.
pub fn bullet_menu(popup: PopupMenu, block: NodeId, outliner: WeakEntity<crate::app::Outliner>) -> PopupMenu {
    popup
        .item(PopupMenuItem::new("Copy Block Ref").on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(markup::block_ref(block)));
        }))
        .item(PopupMenuItem::new("Copy Block Embed").on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(markup::block_embed(block)));
        }))
        .separator()
        .item(PopupMenuItem::new("Turn Into Page").on_click(move |_, window, cx| {
            outliner.update(cx, |this, cx| this.turn_into_page(block, window, cx)).ok();
        }))
}
