/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Hover previews: resting the pointer on a page link or tag for a moment shows a card beside it
// with the page's title and its first blocks, so a reference can be read without leaving the page.
// The card follows the link it was opened from and closes as soon as the pointer leaves the link's
// text run, wherever it goes next: another run, the gaps between blocks, the card or the sidebar.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::time::Duration;

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::components::{h_stack, icon, v_stack};
use crate::text;
use crate::theme::{serif_family, ui};
use kastalia_domain::NodeId;

/* === Constants === */

/// How long the pointer rests on a link before its preview shows.
const DELAY: Duration = Duration::from_millis(450);

/// The most blocks a preview shows.
const BLOCKS: usize = 12;

/// The card's width.
const WIDTH: f32 = 380.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The link under the pointer and whether its preview shows yet.
pub struct Preview {
    /// The text run the link is in, by block and run, so leaving that run closes the preview.
    pub run: (NodeId, u64),
    /// Where that run is drawn in the window; the pointer moving outside it closes the preview.
    pub bounds: Bounds<Pixels>,
    pub title: String,
    pub position: Point<Pixels>,
    pub shown: bool,
    _wait: Task<()>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    /// Follows the pointer over a run: a link starts its preview's wait; anything else closes it.
    pub(crate) fn hover_link(
        &mut self, run: (NodeId, u64), bounds: Bounds<Pixels>, title: Option<String>, position: Point<Pixels>, window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match title {
            Some(title) => {
                if self.link_preview.as_ref().is_some_and(|preview| preview.run == run && preview.title == title) {
                    return;
                }
                let wait = cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(DELAY).await;
                    this.update(cx, |this, cx| {
                        if let Some(preview) = this.link_preview.as_mut() {
                            preview.shown = true;
                            cx.notify();
                        }
                    })
                    .ok();
                });
                let was_shown = self.link_preview.as_ref().is_some_and(|preview| preview.shown);
                self.link_preview = Some(Preview {
                    run,
                    bounds,
                    title,
                    position,
                    shown: false,
                    _wait: wait,
                });
                if was_shown {
                    cx.notify();
                }
            }
            None => {
                if self.link_preview.as_ref().is_some_and(|preview| preview.run == run) {
                    let was_shown = self.link_preview.take().is_some_and(|preview| preview.shown);
                    if was_shown {
                        cx.notify();
                    }
                }
            }
        }
    }

    /// Closes the preview, as a click or leaving the window does.
    pub(crate) fn close_preview(&mut self, cx: &mut Context<Self>) {
        if self.link_preview.take().is_some_and(|preview| preview.shown) {
            cx.notify();
        }
    }

    /// Closes the preview once the pointer is outside the run its link is in. A run only hears the
    /// pointer while it is over it, so leaving it is caught here, for every move in the window.
    pub(crate) fn pointer_moved(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.link_preview.as_ref().is_some_and(|preview| !preview.bounds.contains(&position)) {
            self.close_preview(cx);
        }
    }

    /// While a link is hovered, a watcher that closes its preview when the pointer leaves the link's
    /// run or the page scrolls, and once the pointer has rested, the card itself.
    pub(crate) fn render_link_preview(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.link_preview.as_ref()?;
        let watcher = cx.entity().downgrade();
        let watch = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let moved = watcher.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        moved.update(cx, |this, cx| this.pointer_moved(event.position, cx)).ok();
                    }
                });
                let scrolled = watcher.clone();
                window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        scrolled.update(cx, |this, cx| this.close_preview(cx)).ok();
                    }
                });
            },
        )
        .absolute()
        .size_0();
        Some(div().absolute().size_0().child(watch).children(self.render_link_card(cx)).into_any_element())
    }

    /// The card of the link under the pointer, once it has rested there.
    pub(crate) fn render_link_card(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let preview = self.link_preview.as_ref().filter(|preview| preview.shown)?;
        let palette = self.palette;
        let index = self.workspace.index();
        let page = index.find_page(&preview.title);
        let (title, blocks) = match page {
            Some(page) => self.workspace.read(|graph| {
                let title = graph.node(page).map(|_| graph.display_title(page)).unwrap_or_else(|| preview.title.clone());
                let blocks: Vec<(NodeId, usize, text::Rendered)> = graph
                    .visible(page)
                    .into_iter()
                    .filter_map(|(id, depth)| Some((id, depth, &graph.node(id)?.content)))
                    .filter(|(_, _, content)| !content.trim().is_empty())
                    .take(BLOCKS)
                    .map(|(id, depth, content)| {
                        (id, depth, text::Rendered::new(content, &palette, &text::resolver(graph, index, &self.typst.project)))
                    })
                    .collect();
                (title, blocks)
            }),
            None => (preview.title.clone(), Vec::new()),
        };
        let empty = blocks.is_empty();
        let note = if page.is_some() { "Empty Page" } else { "No Page Yet: Click the Link to Create It" };
        let below = preview.position + point(px(0.), px(18.));
        Some(
            deferred(
                anchored().position(below).snap_to_window_with_margin(px(8.)).child(
                    v_stack()
                        .id("link-preview")
                        .occlude()
                        .w(ui(WIDTH))
                        .max_h(px(360.))
                        .overflow_hidden()
                        .gap_1()
                        .p_3()
                        .rounded_md()
                        .bg(palette.ground)
                        .border_1()
                        .border_color(palette.rule)
                        .shadow_lg()
                        .child(
                            h_stack()
                                .gap_2()
                                .pb_1()
                                .child(icon("file-text", palette.muted, 14.))
                                .child(div().font_family(serif_family()).text_size(ui(16.)).font_weight(FontWeight::SEMIBOLD).child(title)),
                        )
                        .children(blocks.into_iter().map(|(id, depth, content)| {
                            h_stack()
                                .items_start()
                                .gap_1p5()
                                .pl(px(depth as f32 * 14.))
                                .text_size(ui(13.))
                                .child(div().mt(px(7.)).size(px(4.)).flex_none().rounded_full().bg(palette.faint))
                                .child(div().flex_1().min_w_0().child(self.render_run(id, content, true, cx)))
                        }))
                        .children(empty.then(|| div().text_size(ui(13.)).text_color(palette.faint).child(note))),
                ),
            )
            .with_priority(2),
        )
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
