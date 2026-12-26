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
// drawing's whiteboard: the pointer pans it, the wheel zooms it, Fit shows all of it and Escape
// closes it. Zoomed in, it is drawn again from its SVG at the zoom, so it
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
use crate::clipboard;
use crate::components::{HoverTools, ToolButton, v_stack};
use crate::diagram::{Shown, State};
use crate::figure::{align_menu, figure_menu, justify};
use crate::theme::{line_px, mono_family, text_px, ui, zoom};
use kastalia_domain::NodeId;
use kastalia_domain::edits::DeleteBlock;
use kastalia_domain::markup::{BlockType, DIAGRAM};

/* === Constants === */

/// How long typing must pause before the preview draws the diagram again.
const PREVIEW_DELAY: Duration = Duration::from_millis(250);

/// How much larger a copied diagram is than on screen, so it stays sharp where it is pasted.
const COPY_SCALE: f32 = 2.;

/// The longest side, in pixels, a diagram in full screen is drawn at when zoomed in.
const SHARP_SIDE: f32 = 4096.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The preview under a D2 block being edited.
#[derive(Default)]
pub struct DiagramPreview {
    /// The source it shows, which follows the editor once typing pauses.
    pub(crate) source: Option<String>,
    redraw: Option<Task<()>>,

    /// The diagram drawn last, shown while the next one is drawn.
    last: RefCell<Option<Shown>>,
}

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
    /// What a block of type `kind` shows when it is a fence.
    pub fn of(kind: BlockType) -> Option<Self> {
        Some(match kind {
            BlockType::Diagram(source) => Self::Diagram(source.to_owned()),
            BlockType::Drawing(body) => Self::Drawing(body.to_owned()),
            BlockType::Query(body) => Self::Query(body.to_owned()),
            BlockType::Code(fence) => Self::Code {
                language: fence.language.to_owned(),
                body: fence.body.to_owned(),
            },
            BlockType::Embed(_) | BlockType::Layout(_) | BlockType::Text => return None,
        })
    }
}

impl Outliner {
    /// A fenced block that is not being edited.
    pub(crate) fn render_fenced(&self, id: NodeId, fenced: Fenced, cx: &mut Context<Self>) -> AnyElement {
        match fenced {
            Fenced::Diagram(source) => self.render_diagram(id, source, cx),
            Fenced::Drawing(body) => self.render_drawing(id, body, cx),
            Fenced::Query(body) => self.render_query(id, &body, false, cx),
            Fenced::Code { language, body } => self.render_code(id, language, body, cx),
        }
    }

    /// The editor of a D2 block with the diagram of its text below it.
    pub(crate) fn render_diagram_editor(&self, editor: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        // A Query's Results Follow Its Text Under the Code Box as It Is Typed.
        if let (Some(block), Some(coding)) = (self.editing, &self.code_box.open)
            && coding.language == kastalia_domain::query::LANGUAGE
        {
            let body = self.code_box.editor.read(cx).value().to_string();
            let results = self.render_query(block, &body, true, cx);
            return v_stack().w_full().gap_1().child(editor).child(results).into_any_element();
        }
        let Some(source) = self.diagram_preview.source.clone() else { return editor };
        let align = self.editing.map(|block| self.figure_align(block)).unwrap_or_default();
        let preview = justify(div().flex().w_full(), align).child(self.render_preview(&source, cx));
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
        let kind = BlockType::of(&value);
        let in_fence = kind.is_fence();
        self.follow_slash(&value, cursor.min(value.len()), in_fence);
        self.follow_completion(&value, cursor.min(value.len()), in_fence);
        let BlockType::Diagram(source) = kind else {
            self.diagram_preview.source = None;
            self.diagram_preview.redraw = None;
            return;
        };
        let source = source.to_owned();
        if self.diagram_preview.source.is_none() {
            self.diagram_preview.source = Some(source);
            cx.notify();
            return;
        }
        self.diagram_preview.redraw = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PREVIEW_DELAY).await;
            this.update(cx, |this, cx| {
                this.diagram_preview.source = Some(source);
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
        let svg = self.diagrams.ready(source).map(|shown| shown.svg);
        let draw = move || {
            let svg = svg.ok_or("The diagram is not drawn yet.")?;
            kastalia_diagram::png(&svg, COPY_SCALE).map(|png| (png, "png".to_owned())).map_err(|error| error.to_string())
        };
        self.copy_picture("Copied the diagram.", draw, cx);
    }

    /// Copies the image `draw` makes on a worker, then says `told`.
    pub(crate) fn copy_picture(
        &mut self, told: impl Into<SharedString>, draw: impl FnOnce() -> Result<(Vec<u8>, String), String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let (copying, told) = (clipboard::copy_image(draw, cx), told.into());
        cx.spawn(async move |this, cx| {
            let copied = copying.await;
            this.update(cx, |this, cx| {
                match copied {
                    Ok(()) => this.inform(told),
                    Err(error) => this.status = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn copy_text(&mut self, text: String, what: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.inform(format!("Copied the {what}."));
        cx.notify();
    }

    fn render_diagram(&self, id: NodeId, source: String, cx: &mut Context<Self>) -> AnyElement {
        let (shown, width) = match self.diagrams.state(&source, cx) {
            State::Ready(shown) => (self.diagram_image(&shown, cx).into_any_element(), Some(shown.width * zoom(cx))),
            State::Pending => (placeholder("Drawing the diagram…", cx).into_any_element(), None),
            // The Error Card Under the Block Says What Failed and How to Fix It.
            State::Failed(_) => {
                (code_box(source.clone(), String::from(DIAGRAM), self.highlights.styles(DIAGRAM, &source), cx).into_any_element(), None)
            }
        };
        let (copied, expanded, menu_source, outliner) = (source.clone(), source.clone(), source.clone(), cx.entity().downgrade());
        let align = self.figure_align(id);
        let content = justify(div().id(("diagram", key(id))).test_support().flex().w_full().py_1().cursor_pointer(), align)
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
                let placed = outliner.clone();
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
                let popup = align_menu(popup, id, align, placed).separator();
                figure_menu(popup, id, None, outliner.clone()).separator().item(PopupMenuItem::new("Delete").on_click(
                    move |_, window, cx| {
                        delete.update(cx, |this, cx| this.delete_block(id, window, cx)).ok();
                    },
                ))
            });
        HoverTools::new(("diagram-tools", key(id)), content)
            .when_some(width, |tools, width| tools.over(width, align))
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
            .align(self.figure_align_button(id, cx))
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
                match BlockType::of(&node.content) {
                    BlockType::Diagram(source) => Some(source.to_owned()),
                    _ => None,
                }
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
            .child(board::view_tools(board.view.get().zoom, palette, cx, Self::zoom_diagram, |this, _, cx| {
                this.close_diagram(cx);
            }))
            .child(board::separator(palette))
            .child(board::done(
                palette,
                cx.listener(|this, _, _, cx| {
                    this.close_diagram(cx);
                }),
            ));
        Some(board::overlay("diagram-board", palette, toolbar, surface))
    }

    fn render_preview(&self, source: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        if source.trim().is_empty() {
            return placeholder("Write D2, such as a -> b", cx).into_any_element();
        }
        match self.diagrams.state(source, cx) {
            State::Ready(shown) => {
                self.diagram_preview.last.replace(Some(shown.clone()));
                self.diagram_image(&shown, cx).into_any_element()
            }
            // The Last Diagram Stays While the Next One Is Drawn, So the Preview Does Not Flicker.
            State::Pending => match self.diagram_preview.last.borrow().clone() {
                Some(shown) => self.diagram_image(&shown, cx).opacity(0.6).into_any_element(),
                None => placeholder("Drawing the diagram…", cx).into_any_element(),
            },
            State::Failed(message) => v_stack()
                .w_full()
                .gap_1()
                .children(self.diagram_preview.last.borrow().clone().map(|shown| self.diagram_image(&shown, cx).opacity(0.4)))
                .child(div().text_size(ui(13.)).text_color(palette.danger).child(message))
                .into_any_element(),
        }
    }

    /// A drawn diagram at its own size, shrunk to fit the column without changing its shape.
    fn diagram_image(&self, shown: &crate::diagram::Shown, cx: &App) -> Div {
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
        .rounded_lg()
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
/// button pans and the wheel zooms, as on every board.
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
            board::pointer_pans(window, &hitbox, &view, true);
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
    fn diagrams_in_full_screen_sharpen_in_steps_up_to_a_limit() {
        assert_eq!(sharp_scale(0.5, 2., (800., 400.)), 2., "zoomed out, the cached image will do");
        assert_eq!(sharp_scale(1., 2., (800., 400.)), 2.);
        assert_eq!(sharp_scale(1.3, 2., (800., 400.)), 4.);
        assert_eq!(sharp_scale(3., 2., (800., 400.)), 5.12, "the longest side stays within SHARP_SIDE");
        assert_eq!(sharp_scale(8., 1., (200., 100.)), 8.);
    }
}
