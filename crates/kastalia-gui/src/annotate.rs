/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Annotating images: drawing over an image file block with the drawing tools (see `drawing`).
//
// The image itself is never changed. What is drawn is stored in the file block's text, after the
// blob it names (see `kastalia_domain::file_block`), so each stroke is one `EditBlock` that undo
// takes back and sync carries, and removing the annotations leaves the image as it was. Annotations
// are measured in the image's own pixels, so they sit in the same place at every size it is shown.
// Notes may lie beside the image: what shows then grows to hold them (see `Drawing::frame`).
//
// Annotate opens the image on the board with the tools. Everywhere the image shows, its annotations
// are painted over it; Copy Image and Export give the annotated image, Open and Download the
// original file.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::Cell;
use std::rc::Rc;

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::board::View;
use crate::clipboard::{self, Copy};
use crate::drawing::{Backdrop, Brush, Inked, Sketch};
use kastalia_domain::edits::EditBlock;
use kastalia_domain::{File, NodeId, file_block};
use kastalia_ink::{Colour, Drawing};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    /// Opens the image `hash` in `block` on the board with the drawing tools; nothing happens
    /// when the graph is read only or the image cannot be shown. An image already on the board
    /// keeps its view.
    pub(crate) fn annotate_image(&mut self, block: NodeId, hash: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only() {
            return;
        }
        // The Text Being Typed Is Kept First, So the Image Is Found Where It Stands Now.
        self.stop_typing(window, cx);
        self.commit_text(window, cx);
        let Some(file) = self.workspace.read(|graph| graph.node(block).and_then(|node| file_block::find(node, hash))) else { return };
        let file = file.file;
        let Ok(path) = self.workspace.blobs().local_path(&file.hash) else { return };
        let Some((width, height)) = self.attachments.image_size(&file.hash, &path).flatten() else { return };
        let image = Backdrop {
            hash: file.hash,
            size: (width.max(1) as f32, height.max(1) as f32),
        };
        self.stop_editing();
        self.close_diagram(cx);
        let view = self.image_board.take().map_or_else(View::new, |board| board.view.get());
        let Some(drawing) = self.annotations_on(block, &image) else { return };
        let mut sketch = Sketch::new(block, drawing, Brush::Pen, Colour::Red, Some(image));
        sketch.board = Some(Rc::new(Cell::new(view)));
        self.sketch = Some(sketch);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// What is drawn on `image`, an image in `block`: an empty canvas of its size when
    /// nothing is, `None` when the block no longer shows that image.
    pub(crate) fn annotations_on(&self, block: NodeId, image: &Backdrop) -> Option<Drawing> {
        self.workspace.read(|graph| {
            let node = graph.node(block)?;
            let stored = file_block::find(node, &image.hash)?.drawing.and_then(|body| Drawing::overlay(&body));
            Some(stored.unwrap_or_else(|| Drawing {
                width: image.size.0,
                height: image.size.1,
                items: Vec::new(),
            }))
        })
    }

    /// The annotations of the image `hash` in `block`, outlined for painting; `None` when it has none.
    pub(crate) fn annotations(&self, block: NodeId, hash: &str) -> Option<Rc<Inked>> {
        let body = self.workspace.read(|graph| graph.node(block).and_then(|node| file_block::find(node, hash)))?.drawing?;
        self.inked(&body)
    }

    /// The annotations `body` writes, outlined for painting; `None` when it draws nothing.
    pub(crate) fn inked(&self, body: &str) -> Option<Rc<Inked>> {
        self.inks.annotations(body).filter(|inked| !inked.drawing.items.is_empty())
    }

    /// The text of `block` with `drawing` as the annotations of its image `hash`, none when it is empty.
    pub(crate) fn annotated_text(&self, block: NodeId, hash: &str, drawing: &Drawing) -> Option<String> {
        let body = if drawing.items.is_empty() { String::new() } else { drawing.body() };
        self.workspace.read(|graph| graph.node(block).and_then(|node| file_block::annotate(node, hash, &body)))
    }

    /// Removes everything drawn on the image `hash` in `block`, as one edit that undo takes back.
    pub(crate) fn remove_annotations(&mut self, block: NodeId, hash: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only() {
            return;
        }
        self.change_files(block, window, cx, |graph| {
            let content = file_block::annotate(graph.node(block)?, hash, "")?;
            Some(EditBlock { block, content })
        });
    }

    /// Copies the image `file` as it shows in `block`: with its annotations when it has any, drawn
    /// in the background, else the file itself.
    pub(crate) fn copy_image(&mut self, block: Option<NodeId>, file: &File, cx: &mut Context<Self>) {
        let Some(inked) = block.and_then(|block| self.annotations(block, &file.hash)) else { return self.copy_file(file, cx) };
        let bytes = match self.workspace.blobs().get(&file.hash) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.status = Some(error.to_string().into());
                return cx.notify();
            }
        };
        let (drawing, paper) = (inked.drawing.over(&file.hash), inked.drawing.paper());
        let drawn = cx.background_spawn(async move { kastalia_ink::png(&drawing, 1., Colour::light, paper, |_| Some(bytes.clone())) });
        let name = file.name.clone();
        cx.spawn(async move |this, cx| {
            let drawn = drawn.await;
            this.update(cx, |this, cx| {
                let copied = drawn
                    .ok_or_else(|| "The annotated image could not be drawn.".to_owned())
                    .and_then(|png| clipboard::copy(Copy::Image { bytes: png, kind: "image/png".into() }, cx));
                match copied {
                    Ok(()) => this.inform(format!("Copied {name} with its annotations.")),
                    Err(error) => this.status = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
