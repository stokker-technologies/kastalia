/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// An image file shown over the whole window, on the same board as a diagram in full screen and a
// drawing's whiteboard (see `board`): the wheel zooms around the pointer, the middle or left button
// pans, Fit fills the board with it and Escape or the shrink button closes it. Its toolbar has the image's
// own tools, Copy Image, Open, Download and Annotate, before the view tools. What is drawn on the
// image (see `annotate`) shows over it and around it.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

// Third Party Imports
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::board::{self, View};
use crate::components::ToolButton;
use crate::drawing::{Inked, paint_annotations_at};
use crate::theme::{Palette, ui};
use kastalia_domain::{File, NodeId};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// An image shown over the whole window: its file, the file block that shows it, if one does, its
/// size in pixels and the view.
pub struct ImageBoard {
    block: Option<NodeId>,
    file: File,
    size: (f32, f32),
    pub view: Rc<Cell<View>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    /// Shows the image `file` in `block` over the whole window in full screen; nothing happens when its bytes
    /// are not on this device or do not read as an image.
    pub(crate) fn expand_image(&mut self, block: Option<NodeId>, file: File, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(path) = self.workspace.blobs().local_path(&file.hash) else { return };
        let Some((width, height)) = self.attachments.image_size(&file.hash, &path).flatten() else { return };
        self.commit_text(window, cx);
        self.stop_editing();
        self.close_diagram(cx);
        self.image_board = Some(ImageBoard {
            block,
            file,
            size: (width.max(1) as f32, height.max(1) as f32),
            view: Rc::new(Cell::new(View::new())),
        });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Closes the image shown over the whole window; false when none is.
    pub(crate) fn close_image(&mut self, cx: &mut Context<Self>) -> bool {
        if self.image_board.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }

    /// Zooms the image in full screen by `factor` around its middle, or fits it with `None`.
    pub(crate) fn zoom_image(&mut self, factor: Option<f32>, cx: &mut Context<Self>) {
        let Some(board) = &self.image_board else { return };
        let inked = board.block.and_then(|block| self.annotations(block, &board.file.hash));
        let mut view = board.view.get();
        view.step(factor, extent(inked.as_deref(), board.size));
        board.view.set(view);
        cx.notify();
    }

    /// The image shown over the whole window, when one is: its tools and the view tools over a
    /// board that pans and zooms.
    pub(crate) fn render_image_board(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let board = self.image_board.as_ref()?;
        let palette = self.palette;
        let picture = self.drawing.inks.picture(&board.file.hash);
        self.drawing.inks.start(self.workspace.blob_store(), cx);
        let surface = div().id("image-board-surface").relative().flex_1().overflow_hidden();
        let block = board.block;
        let inked = block.and_then(|block| self.annotations(block, &board.file.hash));
        let surface = match picture {
            None => surface,
            Some(Some(image)) => surface.child(paint_image(image, inked, board.size, board.view.clone(), palette, cx.entity().downgrade())),
            Some(None) => surface.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(ui(13.))
                    .text_color(palette.danger)
                    .child("This image cannot be shown."),
            ),
        };
        let (copied, opened, downloaded) = (board.file.clone(), board.file.clone(), board.file.clone());
        let annotated = board.file.hash.clone();
        let toolbar = board::toolbar(palette)
            .child(
                ToolButton::new("copy-image", "copy")
                    .tooltip("Copy Image")
                    .on_click(cx.listener(move |this, _, _, cx| this.copy_image(block, &copied, cx))),
            )
            .child(
                ToolButton::new("open-image", "external-link")
                    .tooltip("Open")
                    .on_click(cx.listener(move |this, _, _, cx| this.open_file(&opened, cx))),
            )
            .child(
                ToolButton::new("download-image", "download")
                    .tooltip("Download")
                    .on_click(cx.listener(move |this, _, _, cx| this.download_file(&downloaded, cx))),
            )
            .when_some(block.filter(|_| !self.read_only()), |toolbar, block| {
                toolbar.child(
                    ToolButton::new("annotate-image", "pen")
                        .tooltip("Annotate")
                        .on_click(cx.listener(move |this, _, window, cx| this.annotate_image(block, &annotated, window, cx))),
                )
            })
            .child(board::separator(palette))
            .child(board::view_tools(board.view.get().zoom, palette, cx, Self::zoom_image, |this, _, cx| {
                this.close_image(cx);
            }));
        Some(board::overlay("image-board", palette, toolbar, surface))
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// The canvas rectangle Fit shows: the image, `size` pixels large, with what is drawn around it.
fn extent(inked: Option<&Inked>, size: (f32, f32)) -> (f32, f32, f32, f32) {
    inked.map_or((0., 0., size.0, size.1), |inked| inked.drawing.frame())
}

/// Paints `image`, `size` pixels large, and the annotations `inked` over it on a board's dot grid at `view`. The left or middle button
/// pans and the wheel zooms around the pointer, as on every board.
fn paint_image(
    image: Arc<RenderImage>, inked: Option<Rc<Inked>>, size: (f32, f32), view: Rc<Cell<View>>, palette: Palette,
    outliner: WeakEntity<Outliner>,
) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, cx| {
            let mut shown = view.get();
            if shown.follow((bounds.size.width.as_f32(), bounds.size.height.as_f32()), extent(inked.as_deref(), size)) {
                // The Toolbar Shows the Zoom the Fit Chose.
                let outliner = outliner.clone();
                cx.defer(move |cx| {
                    outliner.update(cx, |_, cx| cx.notify()).ok();
                });
            }
            view.set(shown);
            let (offset, zoom) = (shown.offset, shown.zoom);
            let origin = bounds.origin;
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                board::paint_grid(window, bounds, offset, zoom, palette.rule);
                let corner = point(origin.x + px(offset.0), origin.y + px(offset.1));
                let rect = Bounds::new(corner, gpui_kit::size(px(size.0 * zoom), px(size.1 * zoom)));
                window.paint_image(bounds, rect, Corners::default(), image.clone(), 0, false).ok();
                if let Some(inked) = &inked {
                    paint_annotations_at(window, inked, bounds, corner, zoom, &palette, cx);
                }
            });
            board::pointer_pans(window, &hitbox, &view, true);
            board::on_scroll(window, hitbox, view.clone(), origin, outliner.clone());
        },
    )
    .absolute()
    .size_full()
}

/* === Tests === */
