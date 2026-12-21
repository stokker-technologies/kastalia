/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Fenced raw blocks: a ```` ```d2 ```` block drawn as its diagram, a ```` ```drawing ```` block as its
// canvas (see `drawing`), and any other fence drawn as code
// in the monospace font. Both carry a hover Copy button (the diagram as an image, code as text) and
// a right-click menu. While a D2 block is edited, its diagram follows the text below the editor a
// moment after typing pauses.
//
// A diagram's Expand button shows it over the whole window in full screen, on the same board as a
// drawing's whiteboard: the pointer pans it, the wheel pans and zooms it with the secondary key, Fit
// shows all of it and Escape closes it. Zoomed in, it is drawn again from its SVG at the zoom, so it
// stays sharp.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

// Third Party Imports
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Caret, Outliner, key};
use crate::board::{self, View};
use crate::clipboard::{self, Copy};
use crate::components::{HoverTools, ToolButton, v_stack};
use crate::diagram::{Shown, State};
use crate::figure::figure_menu;
use crate::theme::{line_px, mono_family, text_px, ui, zoom};
use kastalia_domain::NodeId;
use kastalia_domain::edits::DeleteBlock;
use kastalia_domain::markup::fence;

/* === Constants === */

/// The language tag that draws a fence as a D2 diagram.
pub const D2: &str = "d2";

/// How long typing must pause before the preview draws the diagram again.
const PREVIEW_DELAY: Duration = Duration::from_millis(250);

/// How much larger a copied diagram is than on screen, so it stays sharp where it is pasted.
const COPY_SCALE: f32 = 2.;

/// The longest side, in pixels, a diagram in full screen is drawn at when zoomed in.
const SHARP_SIDE: f32 = 4096.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A diagram shown over the whole window: its block, the source it showed last, and the view.
pub struct DiagramBoard {
    pub block: NodeId,
    source: String,
    pub view: Rc<Cell<View>>,
    sharp: Rc<RefCell<Sharp>>,
}

/// The diagram in full screen drawn again for the zoom, so it stays sharp.
#[derive(Default)]
struct Sharp {
    /// The image and the SVG and pixels per logical pixel it was drawn from.
    image: Option<(Arc<RenderImage>, Arc<str>, f32)>,

    /// The pixels per logical pixel of the drawing in progress.
    wanted: f32,
}

/* === Enums === */

/// What a block written as a fence shows.
#[derive(Clone, Debug)]
pub enum Fenced {
    Diagram(String),
    Drawing(String),
    /// A query, shown as its live results.
    Query(String),
    File,
    Code {
        language: String,
        body: String,
    },
}

/* === Traits === */

/* === Implementations === */

impl DiagramBoard {
    /// The pixels per logical pixel of the sharper image, once one is drawn.
    #[cfg(test)]
    pub fn sharp_scale(&self) -> Option<f32> {
        self.sharp.borrow().image.as_ref().map(|(_, _, scale)| *scale)
    }
}

impl Fenced {
    /// How `content` is drawn when it is a fenced raw block.
    pub fn of(content: &str) -> Option<Self> {
        let fence = fence(content)?;
        Some(match fence.language {
            D2 => Self::Diagram(fence.body.to_owned()),
            kastalia_ink::LANGUAGE => Self::Drawing(fence.body.to_owned()),
            kastalia_domain::query::LANGUAGE => Self::Query(fence.body.to_owned()),
            kastalia_domain::file_block::LANGUAGE => Self::File,
            language => Self::Code {
                language: language.to_owned(),
                body: fence.body.to_owned(),
            },
        })
    }
}

impl Outliner {
    /// A fenced block that is not being edited.
    pub(crate) fn render_fenced(&self, id: NodeId, host: Option<NodeId>, fenced: Fenced, cx: &mut Context<Self>) -> AnyElement {
        match fenced {
            Fenced::File => self.render_file_block(id, host, cx),
            Fenced::Diagram(source) => self.render_diagram(id, source, cx),
            Fenced::Drawing(body) => self.render_drawing(id, body, cx),
            Fenced::Query(body) => self.render_query(id, &body, false, cx),
            Fenced::Code { language, body } => self.render_code(id, language, body, cx),
        }
    }

    /// The editor of a D2 block with the diagram of its text below it.
    pub(crate) fn render_diagram_editor(&self, editor: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        // A Query's Results Follow Its Text Under the Code Box as It Is Typed.
        if let (Some(block), Some(coding)) = (self.editing, &self.coding)
            && coding.language == kastalia_domain::query::LANGUAGE
        {
            let body = self.code.read(cx).value().to_string();
            let results = self.render_query(block, &body, true, cx);
            return v_stack().w_full().gap_1().child(editor).child(results).into_any_element();
        }
        let Some(source) = self.preview.clone() else { return editor };
        let preview = self.render_preview(&source, cx);
        v_stack().w_full().gap_2().child(editor).child(preview).into_any_element()
    }

    /// Follows the editor's text: the slash palette filters, a D2 block's preview draws it once
    /// typing pauses.
    pub(crate) fn editor_changed(&mut self, cx: &mut Context<Self>) {
        let (value, cursor) = {
            let editor = self.editor.read(cx);
            (editor.value().to_string(), editor.cursor())
        };
        self.typed_len = value.len();
        self.mark_calls(cx);
        self.close_call_docs(cx);
        let fenced = fence(&value);
        let in_fence = fenced.is_some();
        self.follow_slash(&value, cursor.min(value.len()), in_fence);
        self.follow_completion(&value, cursor.min(value.len()), in_fence);
        let Some(body) = fenced.filter(|fence| fence.language == D2).map(|fence| fence.body.to_owned()) else {
            self.preview = None;
            self.preview_task = None;
            return;
        };
        if self.preview.is_none() {
            self.preview = Some(body);
            cx.notify();
            return;
        }
        self.preview_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PREVIEW_DELAY).await;
            this.update(cx, |this, cx| {
                this.preview = Some(body);
                cx.notify();
            })
            .ok();
        }));
    }

    pub(crate) fn delete_block(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing == Some(block) {
            self.stop_editing();
            window.focus(&self.focus, cx);
        }
        let result = self.workspace.apply(DeleteBlock { block });
        self.report(result);
        cx.notify();
    }

    /// Puts the diagram `source` on the clipboard as an image, drawn larger than on screen.
    pub(crate) fn copy_diagram(&mut self, source: &str, cx: &mut Context<Self>) {
        let copied = match self.diagrams.ready(source) {
            Some(shown) => kastalia_diagram::png(&shown.svg, COPY_SCALE)
                .map_err(|error| error.to_string())
                .and_then(|png| clipboard::copy(Copy::Image { bytes: png, kind: "image/png".into() }, cx)),
            None => Err("The diagram is not drawn yet.".to_owned()),
        };
        match copied {
            Ok(()) => self.inform("Copied the diagram."),
            Err(error) => self.status = Some(error.into()),
        }
        cx.notify();
    }

    pub(crate) fn copy_text(&mut self, text: String, what: &str, cx: &mut Context<Self>) {
        match clipboard::copy(Copy::Text(text), cx) {
            Ok(()) => self.inform(format!("Copied the {what}.")),
            Err(error) => self.status = Some(error.into()),
        }
        cx.notify();
    }

    fn render_diagram(&self, id: NodeId, source: String, cx: &mut Context<Self>) -> AnyElement {
        let shown = match self.diagrams.state(&source, cx) {
            State::Ready(shown) => self.diagram_image(&shown, cx).into_any_element(),
            State::Pending => placeholder("Drawing the diagram…", cx).into_any_element(),
            // The Error Card Under the Block Says What Failed and How to Fix It.
            State::Failed(_) => code_box(source.clone(), String::from(D2), self.highlights.styles(D2, &source), cx).into_any_element(),
        };
        let (copied, expanded, menu_source, outliner) = (source.clone(), source.clone(), source.clone(), cx.entity().downgrade());
        let content = div()
            .id(("diagram", key(id)))
            .w_full()
            .py_1()
            .cursor_pointer()
            .child(shown)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.edit(id, Caret::End, window, cx);
                }),
            )
            .context_menu(move |popup, _, _| {
                let (expand, image, text, delete) = (outliner.clone(), outliner.clone(), outliner.clone(), outliner.clone());
                let (expand_source, image_source, text_source) = (menu_source.clone(), menu_source.clone(), menu_source.clone());
                let popup = popup
                    .item(PopupMenuItem::new("Expand").on_click(move |_, window, cx| {
                        expand.update(cx, |this, cx| this.expand_diagram(id, expand_source.clone(), window, cx)).ok();
                    }))
                    .separator()
                    .item(PopupMenuItem::new("Copy Image").on_click(move |_, _, cx| {
                        image.update(cx, |this, cx| this.copy_diagram(&image_source, cx)).ok();
                    }))
                    .item(PopupMenuItem::new("Copy Source").on_click(move |_, _, cx| {
                        text.update(cx, |this, cx| this.copy_text(text_source.clone(), "diagram source", cx)).ok();
                    }))
                    .separator();
                figure_menu(popup, id, outliner.clone()).separator().item(PopupMenuItem::new("Delete").on_click(move |_, window, cx| {
                    delete.update(cx, |this, cx| this.delete_block(id, window, cx)).ok();
                }))
            });
        HoverTools::new(("diagram-tools", key(id)), content)
            .copy(
                "Copy Image",
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.copy_diagram(&copied, cx);
                }),
            )
            .expand(
                "Expand",
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.expand_diagram(id, expanded.clone(), window, cx);
                }),
            )
            .export(self.figure_export_button(id, cx))
            .edit(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.edit(id, Caret::End, window, cx);
            }))
            .into_any_element()
    }

    /// Shows the diagram of `block`, drawn from `source`, over the whole window in full screen.
    pub(crate) fn expand_diagram(&mut self, block: NodeId, source: String, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        self.stop_editing();
        self.close_diagram(cx);
        self.diagram_board = Some(DiagramBoard {
            block,
            source,
            view: Rc::new(Cell::new(View::new())),
            sharp: Rc::default(),
        });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Closes the diagram shown over the whole window; false when none is.
    pub(crate) fn close_diagram(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(board) = self.diagram_board.take() else { return false };
        if let Some((image, _, _)) = board.sharp.borrow_mut().image.take() {
            self.diagrams.retire_image(image);
        }
        cx.notify();
        true
    }

    /// Zooms the diagram in full screen by `factor` around its middle, or fits it with `None`.
    pub(crate) fn zoom_diagram(&mut self, factor: Option<f32>, cx: &mut Context<Self>) {
        let Some(board) = &self.diagram_board else { return };
        let Some(shown) = self.diagrams.ready(&self.board_source(board)) else { return };
        let mut view = board.view.get();
        view.step(factor, (0., 0., shown.width, shown.height));
        board.view.set(view);
        cx.notify();
    }

    /// The source of the diagram in full screen: its block's text now, so undo and sync show
    /// through, or the last one when the block is gone or no longer a diagram.
    fn board_source(&self, board: &DiagramBoard) -> String {
        self.workspace
            .read(|graph| {
                let node = graph.node(board.block)?;
                fence(&node.content).filter(|fence| fence.language == D2).map(|fence| fence.body.to_owned())
            })
            .unwrap_or_else(|| board.source.clone())
    }

    /// Draws the diagram in full screen again at `scale` pixels per logical pixel, off the UI thread.
    fn sharpen_diagram(&mut self, scale: f32, cx: &mut Context<Self>) {
        let Some(board) = &self.diagram_board else { return };
        let Some(shown) = self.diagrams.ready(&self.board_source(board)) else { return };
        board.sharp.borrow_mut().wanted = scale;
        let (sharp, svg) = (board.sharp.clone(), shown.svg);
        let drawing = cx.background_spawn({
            let svg = svg.clone();
            async move { kastalia_diagram::rasterize(&svg, scale).ok().and_then(crate::diagram::image) }
        });
        cx.spawn(async move |this, cx| {
            let image = drawing.await;
            this.update(cx, |this, cx| {
                let Some(image) = image else { return };
                let open = this.diagram_board.as_ref().is_some_and(|board| Rc::ptr_eq(&board.sharp, &sharp));
                // An Answer for a Closed Board or an Older Zoom Is Let Go.
                if !open || sharp.borrow().wanted != scale {
                    return this.diagrams.retire_image(image);
                }
                if let Some((old, _, _)) = sharp.borrow_mut().image.replace((image, svg, scale)) {
                    this.diagrams.retire_image(old);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The diagram shown over the whole window, when one is: the canvas toolbar's copy, edit and
    /// view tools over a board that pans and zooms.
    pub(crate) fn render_diagram_board(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let board = self.diagram_board.as_ref()?;
        let palette = self.palette;
        let source = self.board_source(board);
        let note = |text: SharedString| div().absolute().inset_0().flex().items_center().justify_center().text_size(ui(13.)).child(text);
        let surface = div().id("diagram-board-surface").relative().flex_1().overflow_hidden();
        let surface = match self.diagrams.state(&source, cx) {
            State::Ready(shown) => surface.child(paint_diagram(
                shown,
                board.view.clone(),
                board.sharp.clone(),
                self.diagrams.scale(),
                palette,
                cx.entity().downgrade(),
            )),
            State::Pending => surface.child(note("Drawing the diagram…".into()).text_color(palette.faint)),
            State::Failed(message) => surface.child(note(message.into()).text_color(palette.danger)),
        };
        let block = board.block;
        let (image_source, text_source) = (source.clone(), source);
        let toolbar = board::toolbar(palette)
            .child(
                ToolButton::new("copy-image", "copy")
                    .tooltip("Copy Image")
                    .on_click(cx.listener(move |this, _, _, cx| this.copy_diagram(&image_source, cx))),
            )
            .child(ToolButton::new("copy-source", "file-code").tooltip("Copy Source").on_click(cx.listener(move |this, _, _, cx| {
                this.copy_text(text_source.clone(), "diagram source", cx);
            })))
            .child(self.figure_export_button(block, cx))
            .child(ToolButton::new("edit-source", "square-pen").tooltip("Edit Source").on_click(cx.listener(move |this, _, window, cx| {
                this.close_diagram(cx);
                this.edit(block, Caret::End, window, cx);
            })))
            .child(board::separator(palette))
            .child(board::view_tools(board.view.get().zoom, palette, cx, Self::zoom_diagram, |this, cx| {
                this.close_diagram(cx);
            }));
        Some(board::overlay("diagram-board", palette, toolbar, surface))
    }

    fn render_preview(&self, source: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        if source.trim().is_empty() {
            return placeholder("Write D2, such as a -> b", cx).into_any_element();
        }
        match self.diagrams.state(source, cx) {
            State::Ready(shown) => {
                self.last_preview.replace(Some(shown.clone()));
                self.diagram_image(&shown, cx).into_any_element()
            }
            // The Last Diagram Stays While the Next One Is Drawn, So the Preview Does Not Flicker.
            State::Pending => match self.last_preview.borrow().clone() {
                Some(shown) => div().opacity(0.6).child(self.diagram_image(&shown, cx)).into_any_element(),
                None => placeholder("Drawing the diagram…", cx).into_any_element(),
            },
            State::Failed(message) => v_stack()
                .gap_1()
                .children(self.last_preview.borrow().clone().map(|shown| div().opacity(0.4).child(self.diagram_image(&shown, cx))))
                .child(div().text_size(ui(13.)).text_color(palette.danger).child(message))
                .into_any_element(),
        }
    }

    /// A drawn diagram at its own size, shrunk to fit the column without changing its shape.
    fn diagram_image(&self, shown: &crate::diagram::Shown, cx: &App) -> impl IntoElement {
        let width = shown.width * zoom(cx);
        div()
            .relative()
            .w_full()
            .max_w(px(width))
            .aspect_ratio(shown.width / shown.height.max(1.))
            .child(img(shown.image.clone()).absolute().size_full())
    }

    fn render_code(&self, id: NodeId, language: String, body: String, cx: &mut Context<Self>) -> AnyElement {
        let (copied, menu_body, outliner) = (body.clone(), body.clone(), cx.entity().downgrade());
        let content = div()
            .id(("code", key(id)))
            .w_full()
            .cursor_text()
            .child(code_box(body.clone(), language.clone(), self.highlights.styles(&language, &body), cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.edit(id, Caret::End, window, cx);
                }),
            )
            .context_menu(move |popup, _, _| {
                let (text, delete) = (outliner.clone(), outliner.clone());
                let text_body = menu_body.clone();
                popup
                    .item(PopupMenuItem::new("Copy Code").on_click(move |_, _, cx| {
                        text.update(cx, |this, cx| this.copy_text(text_body.clone(), "code", cx)).ok();
                    }))
                    .separator()
                    .item(PopupMenuItem::new("Delete").on_click(move |_, window, cx| {
                        delete.update(cx, |this, cx| this.delete_block(id, window, cx)).ok();
                    }))
            });
        HoverTools::new(("code-tools", key(id)), content)
            .copy(
                "Copy Code",
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.copy_text(copied.clone(), "code", cx);
                }),
            )
            .edit(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.edit(id, Caret::End, window, cx);
            }))
            .into_any_element()
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// Code in the monospace font on a plate, its language named above it.
fn code_box(body: String, language: String, styles: crate::syntax::Styles, cx: &App) -> impl IntoElement {
    let palette = crate::theme::Palette::get(cx);
    let text = if body.is_empty() { SharedString::from(" ") } else { SharedString::from(body) };
    v_stack()
        .w_full()
        .my_0p5()
        .px_3()
        .py_2()
        .gap_1()
        .rounded_md()
        .bg(palette.plate)
        .when(!language.is_empty(), |code| {
            code.child(div().font_family(mono_family()).text_size(ui(11.)).text_color(palette.faint).child(language))
        })
        .child(
            div()
                .font_family(mono_family())
                .text_size(text_px(cx) * 0.9)
                .line_height(line_px(cx))
                .text_color(palette.ink)
                .child(StyledText::new(text).with_highlights(styles.iter().cloned())),
        )
}

/// Paints the diagram `shown` on a board's dot grid at `view`, with the sharper image drawn for the
/// zoom when there is one, and asks for a sharper one when the zoom outgrows it. The left or middle
/// button pans, the wheel pans, and zooms with the secondary key.
fn paint_diagram(
    shown: Shown, view: Rc<Cell<View>>, sharp: Rc<RefCell<Sharp>>, window_scale: f32, palette: crate::theme::Palette,
    outliner: WeakEntity<Outliner>,
) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, cx| {
            let mut shown_view = view.get();
            let board_size = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
            if shown_view.follow(board_size, (0., 0., shown.width, shown.height)) {
                // The Toolbar Shows the Zoom the Fit Chose.
                let outliner = outliner.clone();
                cx.defer(move |cx| {
                    outliner.update(cx, |_, cx| cx.notify()).ok();
                });
            }
            view.set(shown_view);
            let (offset, zoom) = (shown_view.offset, shown_view.zoom);
            let origin = bounds.origin;
            // The Sharper Image Counts Only While It Was Drawn From This Diagram.
            let (image, have) = match &sharp.borrow().image {
                Some((image, svg, scale)) if Arc::ptr_eq(svg, &shown.svg) => (image.clone(), *scale),
                _ => (shown.image.clone(), window_scale),
            };
            let want = sharp_scale(zoom, window_scale, (shown.width, shown.height));
            if want > have * 1.01 && sharp.borrow().wanted != want {
                sharp.borrow_mut().wanted = want;
                let outliner = outliner.clone();
                cx.defer(move |cx| {
                    outliner.update(cx, |this, cx| this.sharpen_diagram(want, cx)).ok();
                });
            }
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                board::paint_grid(window, bounds, offset, zoom, palette.rule);
                let corner = point(origin.x + px(offset.0), origin.y + px(offset.1));
                let rect = Bounds::new(corner, size(px(shown.width * zoom), px(shown.height * zoom)));
                window.paint_image(bounds, rect, Corners::default(), image, 0, false).ok();
            });
            let panning = view.get().pan.is_some();
            window.set_cursor_style(if panning { CursorStyle::ClosedHand } else { CursorStyle::OpenHand }, &hitbox);
            let (press_view, pressed) = (view.clone(), hitbox.clone());
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble
                    && pressed.is_hovered(window)
                    && matches!(event.button, MouseButton::Left | MouseButton::Middle)
                {
                    cx.stop_propagation();
                    board::start_pan(&press_view, event.position);
                    window.refresh();
                }
            });
            let drag_view = view.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
                if phase == DispatchPhase::Bubble {
                    board::follow_pan(&drag_view, event.position, window);
                }
            });
            let release_view = view.clone();
            window.on_mouse_event(move |_: &MouseUpEvent, phase, window, _| {
                if phase == DispatchPhase::Bubble && board::end_pan(&release_view) {
                    window.refresh();
                }
            });
            board::on_scroll(window, hitbox, view.clone(), origin, outliner.clone());
        },
    )
    .absolute()
    .size_full()
}

/// The pixels per logical pixel a diagram of `size` is drawn at for `zoom`: the window's scale at
/// the next power of two at or above the zoom, no more than `SHARP_SIDE` on its longest side.
fn sharp_scale(zoom: f32, window_scale: f32, size: (f32, f32)) -> f32 {
    let step = zoom.max(1.).log2().ceil().exp2();
    (window_scale * step).min(SHARP_SIDE / size.0.max(size.1).max(1.))
}

/// A quiet box standing in for a diagram that is not drawn yet.
fn placeholder(text: &'static str, cx: &App) -> impl IntoElement {
    let palette = crate::theme::Palette::get(cx);
    div()
        .w_full()
        .h(px(96.))
        .my_0p5()
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .bg(palette.plate)
        .text_size(ui(13.))
        .text_color(palette.faint)
        .child(text)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn d2_fences_are_diagrams_and_others_are_code() {
        assert!(matches!(Fenced::of("```d2\na -> b\n```"), Some(Fenced::Diagram(source)) if source == "a -> b"));
        assert!(matches!(Fenced::of("```rust\nfn main() {}\n```"), Some(Fenced::Code { language, .. }) if language == "rust"));
        assert!(matches!(Fenced::of("```drawing\nsize 720 240\n```"), Some(Fenced::Drawing(body)) if body == "size 720 240"));
        assert!(Fenced::of("plain text").is_none());
    }

    #[::core::prelude::v1::test]
    fn diagrams_in_full_screen_sharpen_in_steps_up_to_a_limit() {
        assert_eq!(sharp_scale(0.5, 2., (800., 400.)), 2., "zoomed out, the cached image will do");
        assert_eq!(sharp_scale(1., 2., (800., 400.)), 2.);
        assert_eq!(sharp_scale(1.3, 2., (800., 400.)), 4.);
        assert_eq!(sharp_scale(3., 2., (800., 400.)), 5.12, "the longest side stays within SHARP_SIDE");
        assert_eq!(sharp_scale(8., 1., (200., 100.)), 8.);
    }
}
