/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Drawing blocks: a ```` ```drawing ```` fence shown as a canvas of handwritten strokes.
//
// A drawing at rest is painted from its strokes as vector paths, so it is sharp at every zoom, and
// carries the hover Copy button and a right-click menu like diagrams. A click opens it for drawing:
// a toolbar with the pen, highlighter, shapes and eraser, the colours and Undo appears above it, and a grip
// under it changes its height. A drag with a shape tool draws a rectangle, ellipse, line or arrow,
// Shift keeping it even. The select tool picks an item to move, colour, delete or restack: Page Up and
// Page Down bring it forward or send it backward, Home and End bring it to the front or send it to the
// back, and its right-click menu offers the same. Whatever is picked has the same frame with a handle on
// each corner and side to resize it from (`kastalia_ink::Item::resized`); a line or an arrow has one on
// each of its points instead. Each finished
// stroke, erase gesture, move, restack or resize is one `EditBlock`,
// so it enters the undo history and reaches SQLite like typing does, and nothing runs on the edit
// path while the pen moves except adding a point to the stroke in progress.
//
// The same tools annotate an image (see `annotate`): the sketch then carries the image it draws over,
// which is always on the board, keeps its own size and is never part of what the tools select, erase
// or store. Its colours are the fixed ones exports use, since the image does not follow the theme;
// beside the image, on the app's own ground, black ink follows the theme so it can be read.
//
// GPUI does not deliver pen pressure yet, so a pen draws as a mouse and the width follows the
// speed: fast strokes thin out, as with a real pen. Points keep a pressure value, so real pressure
// can replace the estimate without changing the stored format.
//
// `drawing/sketch` is the open drawing and its tools, `drawing/text` the text boxes on it, and
// `drawing/look` how a drawing looks and is painted. Here is what ties them to the outline.

/* === Modules === */

mod look;
mod sketch;
mod text;

/* === Re-Exports === */

pub(crate) use self::look::{Inked, Inks, colour_of, paint_annotations_at, rgb};
pub(crate) use self::sketch::{Backdrop, Brush, Sketch};
pub(crate) use self::text::TextField;

/* === Imports === */

// Standard Library Imports
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

// Third Party Imports
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use self::look::{Contours, ink, on_grounds, paint_ink, path_of};
use self::sketch::{HANDLE_SIZE, TEXT_SIZES, extent, frame_of, handles, shown_part};
use crate::app::{Caret, Outliner, key};
use crate::board::{self, View};
use crate::components::{HoverTools, ToolButton, h_stack, icon, v_stack};
use crate::figure::figure_menu;
use crate::theme::{Palette, ui, zoom};
use kastalia_domain::NodeId;
use kastalia_domain::edits::EditBlock;
use kastalia_domain::markup::BlockType;
use kastalia_ink::{Arrange, Colour, Drawing, Handle, Item, Picture, Point as Sample};

/* === Constants === */

/// How much larger a copied drawing is than its canvas, so it stays sharp where it is pasted.
const COPY_SCALE: f32 = 2.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The drawings at rest and the one open for drawing.
pub(crate) struct Drawings {
    pub(crate) inks: Inks,
    pub(crate) sketch: Option<Sketch>,

    /// The field a drawing's text boxes are typed in.
    pub(crate) text_box: TextField,
}

/// The decoded pictures of a drawing, one per item (none for strokes), and the item selected.
#[derive(Default)]
struct Pictures {
    images: Vec<Option<Arc<RenderImage>>>,
    selected: Option<usize>,

    /// The text box being typed in, which `Outliner::typed_layer` paints instead.
    hidden: Option<usize>,

    /// Whether the drawing annotates an image, so it keeps the image's size and fixed colours.
    annotates: bool,

    /// The annotated image, painted under everything; none where it is already on screen.
    backdrop: Option<Arc<RenderImage>>,

    /// Whether the select tool is chosen, so the pointer shows as an arrow.
    selecting: bool,

    /// Whether the text tool is chosen, so the pointer shows as a text cursor.
    typing: bool,
}

/// Where a frame puts a canvas, a canvas point `p` being at `offset + p * scale` from the corner of its
/// element, and what takes the pointer there.
struct Placement {
    offset: (f32, f32),
    scale: f32,
    canvas: Hitbox,
    handles: Vec<(Hitbox, CursorStyle)>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Drawings {
    pub(crate) fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            inks: Inks::default(),
            sketch: None,
            text_box: TextField::new(window, cx),
        }
    }
}

impl Outliner {
    /// Opens the drawing block `block` for drawing, leaving any block being edited.
    pub(crate) fn start_sketch(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_typing(window, cx);
        self.commit_text(window, cx);
        self.stop_editing();
        let Some(body) = self.drawing_body(block) else { return };
        let (brush, colour) = self.drawing.sketch.as_ref().map_or((Brush::Pen, Colour::Ink), |sketch| (sketch.brush, sketch.colour));
        self.drawing.sketch = Some(Sketch::new(block, Drawing::parse(&body), brush, colour, None));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Closes the whiteboard when the open drawing is on one, otherwise the open drawing; false when
    /// none is open. Annotations have no place but the board, so they close with it.
    pub(crate) fn stop_sketch(&mut self, cx: &mut Context<Self>) -> bool {
        self.store_typing(cx);
        if let Some(sketch) = self.drawing.sketch.as_mut().filter(|sketch| sketch.board.is_some() && sketch.image.is_none()) {
            sketch.board = None;
            if sketch.brush == Brush::Hand {
                sketch.brush = Brush::Pen;
            }
            cx.notify();
            return true;
        }
        let open = self.drawing.sketch.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    /// Opens the open drawing as a whiteboard over the whole window.
    pub(crate) fn expand_sketch(&mut self, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.drawing.sketch else { return };
        sketch.board = Some(Rc::new(Cell::new(View::new())));
        cx.notify();
    }

    /// Zooms the whiteboard by `factor` around its middle, or fits the canvas to it with `None`.
    pub(crate) fn zoom_board(&mut self, factor: Option<f32>, cx: &mut Context<Self>) {
        let Some(sketch) = &self.drawing.sketch else { return };
        let Some(board) = &sketch.board else { return };
        let mut view = board.get();
        view.step(factor, sketch.extent());
        board.set(view);
        cx.notify();
    }

    /// Reads the open drawing again from its block, after undo or redo changed it.
    pub(crate) fn reload_sketch(&mut self) {
        let Some(sketch) = &self.drawing.sketch else { return };
        let stored = match &sketch.image {
            Some(image) => self.annotations_on(sketch.block, image),
            None => self.drawing_body(sketch.block).map(|body| Drawing::parse(&body)),
        };
        match stored {
            Some(drawing) => {
                if let Some(sketch) = &mut self.drawing.sketch {
                    sketch.follow(drawing);
                }
            }
            None => self.drawing.sketch = None,
        }
    }

    /// Makes the open drawing `width` wide while nothing is on it, so it can be drawn on across the whole
    /// column. The block keeps its text until something is drawn.
    fn widen_sketch(&mut self, width: f32, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.drawing.sketch else { return };
        if sketch.board.is_none() && sketch.image.is_none() && sketch.widen(width) {
            cx.notify();
        }
    }

    /// The body of `block` when it is a drawing.
    fn drawing_body(&self, block: NodeId) -> Option<String> {
        self.workspace.read(|graph| {
            let node = graph.node(block)?;
            match BlockType::of(&node.content) {
                BlockType::Drawing(body) => Some(body.to_owned()),
                _ => None,
            }
        })
    }

    /// Takes a left press at `at`, the `clicks`th in a row there, with `even` as in `sketch_drag`: it
    /// adds a point to the line or arrow being drawn point by point, or ends it on a double click, and
    /// otherwise types or draws.
    pub(crate) fn canvas_press(&mut self, at: Sample, clicks: usize, even: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.placing() {
            if clicks == 2 {
                self.finish_points(true, cx);
                return;
            }
            self.sketch_drag(at, px(0.), even, cx);
            if let Some(shape) = self.drawing.sketch.as_mut().and_then(Sketch::placed) {
                shape.through.push(shape.to);
            }
        } else if !self.type_at(at, clicks, window, cx) {
            self.sketch_press(at, cx);
        }
    }

    /// Whether a line or arrow is being drawn point by point.
    pub(crate) fn placing(&self) -> bool {
        self.drawing.sketch.as_ref().is_some_and(|sketch| sketch.placing)
    }

    /// Ends the line or arrow being drawn point by point and stores it as one edit: as it is shown, up
    /// to the pointer, or with `shown` false only up to the last point clicked, for a pointer that left
    /// to press a button. One left without a second point is dropped. False when none is being drawn.
    pub(crate) fn finish_points(&mut self, shown: bool, cx: &mut Context<Self>) -> bool {
        let Some(sketch) = self.drawing.sketch.as_mut().filter(|sketch| sketch.placing) else { return false };
        let changed = sketch.finish_points(shown);
        self.sketch_changed(changed, cx);
        true
    }

    /// Takes back the last point of the line or arrow being drawn point by point, and drops it with
    /// its first point.
    pub(crate) fn remove_point(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(shape) = self.drawing.sketch.as_mut().and_then(Sketch::placed) else { return false };
        if shape.through.pop().is_none() {
            return self.drop_points(cx);
        }
        cx.notify();
        true
    }

    /// Drops the line or arrow being drawn point by point; false when none is.
    pub(crate) fn drop_points(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(sketch) = self.drawing.sketch.as_mut().filter(|sketch| sketch.placing) else { return false };
        sketch.drop_points();
        cx.notify();
        true
    }

    pub(crate) fn sketch_press(&mut self, at: Sample, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.drawing.sketch else { return };
        sketch.press(at);
        cx.notify();
    }

    /// Follows the pointer to `at`, `y` down the window; `even` as in `Sketch::drag`.
    pub(crate) fn sketch_drag(&mut self, at: Sample, y: Pixels, even: bool, cx: &mut Context<Self>) {
        if self.drawing.sketch.as_mut().is_some_and(|sketch| sketch.drag(at, y, even)) {
            cx.notify();
        }
    }

    /// Ends the gesture in progress and stores what it changed as one edit.
    pub(crate) fn sketch_release(&mut self, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.drawing.sketch else { return };
        let changed = sketch.release();
        self.sketch_changed(changed, cx);
    }

    /// Draws the open drawing again, and stores it when it `changed`.
    fn sketch_changed(&mut self, changed: bool, cx: &mut Context<Self>) {
        if changed {
            self.store_sketch(cx);
        }
        cx.notify();
    }

    /// Stores the open drawing in its block, as one edit.
    fn store_sketch(&mut self, cx: &mut Context<Self>) {
        let Some(sketch) = &self.drawing.sketch else { return };
        let (block, drawing) = (sketch.block, &sketch.inked.drawing);
        let content = match &sketch.image {
            Some(image) => self.annotated_text(block, &image.hash, drawing),
            None => Some(drawing.fence()),
        };
        let Some(content) = content else { return };
        let result = self.workspace.apply(EditBlock { block, content });
        self.report(result);
        cx.notify();
    }

    /// Places the pictures `read` returns on the open drawing, each in the middle of what is shown, no
    /// larger than its own size or most of the view, and selects the last. A worker puts their bytes in
    /// the blob store first, so the edit that places a picture only names them.
    fn place_pictures<I: IntoIterator<Item = Result<Vec<u8>, String>>>(
        &mut self, read: impl FnOnce() -> I + Send + 'static, cx: &mut Context<Self>,
    ) {
        let Some(block) = self.drawing.sketch.as_ref().map(|sketch| sketch.block) else { return };
        let (session, blobs) = (self.workspace.session(), self.workspace.blob_store());
        let storing =
            cx.background_spawn(async move { read().into_iter().map(|bytes| store_picture(blobs.as_ref(), &bytes?)).collect::<Vec<_>>() });
        cx.spawn(async move |this, cx| {
            let stored = storing.await;
            this.update(cx, |this, cx| {
                if session.belongs_to(&this.workspace) && this.drawing.sketch.as_ref().is_some_and(|sketch| sketch.block == block) {
                    stored.into_iter().for_each(|picture| this.place_stored_picture(picture, cx));
                }
            })
            .ok();
        })
        .detach();
    }

    fn place_stored_picture(&mut self, stored: Result<(String, (f32, f32)), String>, cx: &mut Context<Self>) {
        self.finish_points(false, cx);
        let Some(sketch) = &mut self.drawing.sketch else { return };
        match stored {
            Ok((hash, size)) => {
                sketch.place_picture(hash, size);
                self.store_sketch(cx);
            }
            Err(error) => {
                self.status = Some(error.into());
                cx.notify();
            }
        }
    }

    /// Places the image on the clipboard on the open drawing; false when the clipboard holds none.
    pub(crate) fn paste_picture(&mut self, cx: &mut Context<Self>) -> bool {
        // Annotations Hold What Is Drawn on the Image, Not More Images.
        if self.drawing.sketch.as_ref().is_some_and(|sketch| sketch.image.is_some()) {
            return false;
        }
        let image = cx.read_from_clipboard().and_then(|item| {
            item.entries().iter().find_map(|entry| match entry {
                ClipboardEntry::Image(image) => Some(image.bytes.clone()),
                _ => None,
            })
        });
        let Some(bytes) = image else { return false };
        self.place_pictures(|| [Ok(bytes)], cx);
        true
    }

    /// Asks for image files and places each on the open drawing.
    pub(crate) fn insert_pictures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Insert Images".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let read = |path: PathBuf| std::fs::read(&path).map_err(|error| format!("Cannot read {}: {error}", path.display()));
            this.update(cx, |this, cx| this.place_pictures(move || paths.into_iter().map(read), cx)).ok();
        })
        .detach();
    }

    /// Removes the selected picture or stroke from the open drawing; false when none is selected.
    pub(crate) fn delete_selected(&mut self, cx: &mut Context<Self>) -> bool {
        let deleted = self.drawing.sketch.as_mut().is_some_and(Sketch::delete_selected);
        if deleted {
            self.store_sketch(cx);
        }
        deleted
    }

    /// Moves the selected picture or stroke along the open drawing's stacking order, as one edit
    /// when it moves; false when none is selected.
    pub(crate) fn arrange_selected(&mut self, arrange: Arrange, cx: &mut Context<Self>) -> bool {
        let Some(changed) = self.drawing.sketch.as_mut().and_then(|sketch| sketch.arrange_selected(arrange)) else { return false };
        self.sketch_changed(changed, cx);
        true
    }

    /// Chooses `colour` for what is drawn next or for what is selected, which is one edit; see
    /// `Sketch::choose_colour`.
    pub(crate) fn choose_colour(&mut self, colour: Colour, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.drawing.sketch else { return };
        let changed = sketch.choose_colour(colour);
        self.sketch_changed(changed, cx);
    }

    /// Sets the size of new text to `size`, in a tool's logical pixels, and of the selected text box,
    /// as one edit.
    pub(crate) fn choose_text_size(&mut self, size: f32, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.drawing.sketch else { return };
        let changed = sketch.choose_text_size(size);
        self.sketch_changed(changed, cx);
    }

    /// Selects the picture or stroke under `at` in the open drawing, or nothing, as a right-click
    /// does before its menu opens.
    pub(crate) fn sketch_select_at(&mut self, at: Sample, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.drawing.sketch else { return };
        sketch.select_at(at);
        cx.notify();
    }

    /// Keys for the open drawing: the secondary key with V pastes an image, Delete or Backspace
    /// removes the selected item, Page Up, Page Down, Home and End restack it, and Enter closes the
    /// drawing and starts a new block below it. While a line or arrow is drawn point by point, Enter
    /// ends it and Delete or Backspace takes back its last point.
    pub(crate) fn sketch_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The Text Box's Field Takes Its Own Keys.
        if self.drawing.sketch.as_ref().is_none_or(|sketch| sketch.typing.is_some()) || self.editing.is_some() {
            return;
        }
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        let handled = if keystroke.key == "v" && modifiers.secondary(cx) && !modifiers.alt && !modifiers.shift {
            self.paste_picture(cx)
        } else if self.placing() && keystroke.key == "enter" && !modifiers.modified() {
            self.finish_points(true, cx)
        } else if self.placing() && matches!(keystroke.key.as_str(), "delete" | "backspace") && !modifiers.modified() {
            self.remove_point(cx)
        } else if matches!(keystroke.key.as_str(), "delete" | "backspace") && !modifiers.modified() {
            self.delete_selected(cx)
        } else if let Some(arrange) =
            Arrange::ALL.into_iter().find(|arrange| arrange.key() == keystroke.key).filter(|_| !modifiers.modified())
        {
            self.arrange_selected(arrange, cx)
        } else if keystroke.key == "enter"
            && !modifiers.modified()
            && self.drawing.sketch.as_ref().is_some_and(|sketch| sketch.image.is_some())
        {
            self.stop_sketch(cx)
        } else if keystroke.key == "enter" && !modifiers.modified() {
            let block = self.drawing.sketch.take().map(|sketch| sketch.block);
            block.inspect(|&block| self.insert_after(block, window, cx)).is_some()
        } else {
            false
        };
        if handled {
            cx.stop_propagation();
        }
    }

    /// The decoded pictures of `drawing` and the selected one, for painting.
    fn pictures(&self, drawing: &Drawing, sketch: Option<&Sketch>, cx: &mut Context<Self>) -> Rc<Pictures> {
        let pictures = Pictures {
            images: drawing
                .items
                .iter()
                .map(|item| match item {
                    Item::Picture(picture) => self.drawing.inks.picture(&picture.hash).flatten(),
                    Item::Stroke(_) | Item::Shape(_) | Item::Text(_) => None,
                })
                .collect(),
            selected: sketch.and_then(|sketch| sketch.selected),
            hidden: sketch.and_then(|sketch| sketch.typing.as_ref()?.index),
            selecting: sketch.is_some_and(|sketch| sketch.brush == Brush::Select),
            typing: sketch.is_some_and(|sketch| sketch.brush == Brush::Text),
            annotates: sketch.is_some_and(|sketch| sketch.image.is_some()),
            backdrop: sketch.and_then(|sketch| sketch.image.as_ref()).and_then(|image| self.drawing.inks.picture(&image.hash).flatten()),
        };
        self.drawing.inks.start(self.workspace.blob_store(), cx);
        Rc::new(pictures)
    }

    pub(crate) fn start_resize(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.drawing.sketch else { return };
        sketch.start_resize(y);
        cx.notify();
    }

    /// Puts the drawing written as `body` on the clipboard as an image on the page's background.
    pub(crate) fn copy_drawing(&mut self, body: &str, cx: &mut Context<Self>) {
        let (palette, blobs, body) = (self.palette, self.workspace.blob_store(), body.to_owned());
        let draw = move || {
            let colour = |colour| rgb(colour_of(colour, &palette));
            kastalia_ink::png(&Drawing::parse(&body), COPY_SCALE, colour, Some(rgb(palette.ground)), |hash| blobs.get(hash).ok())
                .map(|png| (png, "png".to_owned()))
                .ok_or_else(|| "The drawing could not be drawn.".to_owned())
        };
        self.copy_picture("Copied the drawing.", draw, cx);
    }

    /// A drawing block that is not being edited as text: at rest, or open for drawing. A drawing
    /// open on the whiteboard shows at rest in its block.
    pub(crate) fn render_drawing(&self, id: NodeId, body: String, cx: &mut Context<Self>) -> AnyElement {
        match &self.drawing.sketch {
            Some(sketch) if sketch.block == id && sketch.board.is_none() => self.render_sketch(id, sketch, cx),
            _ => self.render_drawing_at_rest(id, body, cx),
        }
    }

    fn render_drawing_at_rest(&self, id: NodeId, body: String, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let inked = self.drawing.inks.get(&body);
        let empty = inked.drawing.items.is_empty();
        let (copied, menu_body, outliner) = (body.clone(), body, cx.entity().downgrade());
        let content = div()
            .id(("drawing", key(id)))
            .test_support()
            .w_full()
            .py_1()
            .cursor_pointer()
            .child(
                frame(&inked.drawing, cx)
                    .rounded_md()
                    .when(empty, |frame| frame.bg(palette.plate))
                    .child(paint(self.pictures(&inked.drawing, None, cx), inked, None, Vec::new(), palette, None, None))
                    .when(empty, |frame| {
                        frame.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(ui(13.))
                                .text_color(palette.faint)
                                .child("Click to Draw"),
                        )
                    }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.start_sketch(id, window, cx);
                }),
            )
            .context_menu(move |popup, _, _| {
                let (image, source, delete) = (outliner.clone(), outliner.clone(), outliner.clone());
                let image_body = menu_body.clone();
                let popup = popup
                    .item(PopupMenuItem::new("Copy Image").on_click(move |_, _, cx| {
                        image.update(cx, |this, cx| this.copy_drawing(&image_body, cx)).ok();
                    }))
                    .item(PopupMenuItem::new("Edit Source").on_click(move |_, window, cx| {
                        source.update(cx, |this, cx| this.edit(id, Caret::End, window, cx)).ok();
                    }))
                    .separator();
                figure_menu(popup, id, None, outliner.clone()).separator().item(PopupMenuItem::new("Delete").on_click(
                    move |_, window, cx| {
                        delete.update(cx, |this, cx| this.delete_block(id, window, cx)).ok();
                    },
                ))
            });
        HoverTools::new(("drawing-tools", key(id)), content)
            .copy(
                "Copy Image",
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.copy_drawing(&copied, cx);
                }),
            )
            .expand(
                "Expand",
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.start_sketch(id, window, cx);
                    this.expand_sketch(cx);
                }),
            )
            .export(self.figure_export_button(id, cx))
            .edit(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.edit(id, Caret::End, window, cx);
            }))
            .into_any_element()
    }

    /// The open drawing as a whiteboard over the whole window, when it is on one.
    pub(crate) fn render_whiteboard(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sketch = self.drawing.sketch.as_ref()?;
        let board = sketch.board.clone()?;
        let palette = self.palette;
        let current = sketch.pending.iter().filter_map(Item::contours).collect();
        let hand = sketch.brush == Brush::Hand;
        let surface = div().id("whiteboard-surface").test_support().relative().flex_1().overflow_hidden().child(paint(
            self.pictures(&sketch.inked.drawing, Some(sketch), cx),
            sketch.inked.clone(),
            Some(cx.entity().downgrade()),
            current,
            palette,
            Some(sketch.scale.clone()),
            Some((board.clone(), hand)),
        ));
        let view = board.get();
        let surface = surface.children(self.render_typing(sketch, view.offset, view.zoom, cx)).children(self.render_text_bar(
            sketch,
            view.offset,
            view.zoom,
            view.size,
            cx,
        ));
        let surface = arrange_menu(surface, cx.entity().downgrade());
        Some(board::overlay("whiteboard", palette, self.sketch_toolbar(sketch, cx), surface))
    }

    /// The tools of the open drawing: brushes, colours, undo and the view, then Done.
    fn sketch_toolbar(&self, sketch: &Sketch, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let palette = self.palette;
        let on_board = sketch.board.as_ref().map(|board| board.get());
        let annotates = sketch.image.is_some();
        let pan = on_board.is_some().then_some(Brush::Hand);
        let brushes = Brush::DRAWING.into_iter().chain(Brush::CHANGING).chain(pan).map(|brush| {
            ToolButton::new(brush.icon(), brush.icon()).tooltip(brush.tooltip()).active(sketch.brush == brush).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.stop_typing(window, cx);
                    if let Some(sketch) = &mut this.drawing.sketch {
                        sketch.brush = brush;
                    }
                    cx.notify();
                },
            ))
        });
        let colours = Colour::ALL.map(|colour| {
            let chosen = sketch.colour == colour && sketch.brush.draws();
            div()
                .id(colour.name())
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .when(chosen, |swatch| swatch.border_2().border_color(palette.accent))
                .child(
                    div()
                        .size(px(14.))
                        .rounded_full()
                        .bg(ink(colour, annotates, &palette))
                        // An Image's Ink Stays Dark, Which a Dark Toolbar Would Hide.
                        .when(annotates && palette.dark && colour == Colour::Ink, |dot| dot.border_1().border_color(palette.muted)),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.choose_colour(colour, cx)))
        });
        // The Tools Are Made Before the View Tools, Which Borrow the Context Mutably.
        let (brushes, colours): (Vec<_>, Vec<_>) = (brushes.collect(), colours.into_iter().collect());
        let separator = || board::separator(palette);
        // The Text Size Menu Sizes the Selected Text Box and What Is Typed Next.
        let selected_text = sketch.selected.and_then(|index| match sketch.inked.drawing.items.get(index) {
            Some(Item::Text(text)) => Some(text.size / sketch.unit()),
            _ => None,
        });
        let current = selected_text.unwrap_or(sketch.text_size);
        let text_size = {
            let outliner = cx.entity().downgrade();
            crate::components::menu_tool(
                "text-size",
                "a-large-small",
                "Text Size",
                move |menu, _, _| {
                    TEXT_SIZES.into_iter().fold(menu, |menu, (title, size)| {
                        let outliner = outliner.clone();
                        menu.item(PopupMenuItem::new(title).checked((current - size).abs() < 0.5).on_click(move |_, _, cx| {
                            outliner.update(cx, |this, cx| this.choose_text_size(size, cx)).ok();
                        }))
                    })
                },
                cx,
            )
        };
        let view = match on_board {
            None => h_stack().child(
                ToolButton::new("expand", "maximize-2").tooltip("Expand").on_click(cx.listener(|this, _, _, cx| this.expand_sketch(cx))),
            ),
            Some(view) => board::view_tools(view.zoom, palette, cx, Self::zoom_board, |this, window, cx| {
                this.stop_typing(window, cx);
                this.stop_sketch(cx);
            }),
        };
        board::toolbar(palette)
            .id("sketch-bar")
            .test_support()
            // A Narrow Column Takes the Tools in Two Rows.
            .flex_wrap()
            .max_w_full()
            .children(brushes)
            .child(separator())
            .children(colours)
            .child(text_size)
            .child(separator())
            .when(!annotates, |toolbar| {
                toolbar.child(
                    ToolButton::new("image", "image-plus")
                        .tooltip("Insert Image")
                        .on_click(cx.listener(|this, _, window, cx| this.insert_pictures(window, cx))),
                )
            })
            // Tools With Nothing to Act On Are Dimmed, Not Left Out, So the Others Stay Under the Pointer.
            .child(ToolButton::new("delete-selected", "trash").tooltip("Delete Selection").enabled(sketch.selected.is_some()).on_click(
                cx.listener(|this, _, _, cx| {
                    this.delete_selected(cx);
                }),
            ))
            // An Image With Nothing Drawn on It Has Nothing of Its Own to Export.
            .child(if annotates && sketch.inked.drawing.items.is_empty() {
                ToolButton::new("export-figure", "download").tooltip("Export").enabled(false).into_any_element()
            } else {
                self.figure_export_button(sketch.block, cx).into_any_element()
            })
            .child(
                ToolButton::new("undo", "undo-2")
                    .tooltip("Undo")
                    .on_click(cx.listener(|this, _, window, cx| this.history(true, window, cx))),
            )
            .child(separator())
            .child(view)
            .child(separator())
            .child(board::done(
                palette,
                cx.listener(|this, _, window, cx| {
                    this.stop_typing(window, cx);
                    this.drawing.sketch = None;
                    cx.notify();
                }),
            ))
    }

    fn render_sketch(&self, id: NodeId, sketch: &Sketch, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let toolbar = div().flex().justify_center().child(self.sketch_toolbar(sketch, cx));
        let (scale, width, height) = (sketch.scale.get(), sketch.inked.drawing.width, sketch.inked.drawing.height);
        let current = sketch.pending.iter().filter_map(Item::contours).collect();
        let grip = div()
            .id(("drawing-grip", key(id)))
            .w_full()
            .h(px(12.))
            .flex()
            .justify_center()
            .cursor(CursorStyle::ResizeUpDown)
            .child(icon("grip-horizontal", palette.faint, 14.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.start_resize(event.position.y, cx);
                }),
            );
        v_stack()
            .w_full()
            .py_1()
            .gap_1()
            // Centred Over the Drawing, Where the Hover Tools Were, as the Code Box Has Its Tools.
            .child(toolbar.w_full())
            .child(arrange_menu(
                div().id(("drawing-canvas", key(id))).test_support().w_full().child(
                    frame(&sketch.inked.drawing, cx)
                        .rounded_md()
                        .bg(palette.plate.opacity(0.35))
                        .child(paint(
                            self.pictures(&sketch.inked.drawing, Some(sketch), cx),
                            sketch.inked.clone(),
                            Some(cx.entity().downgrade()),
                            current,
                            palette,
                            Some(sketch.scale.clone()),
                            None,
                        ))
                        // Over the Canvas, Not Around It, So the Canvas Keeps Its Height When the First Stroke Ends.
                        .child(div().absolute().inset_0().rounded_md().border_1().border_color(palette.rule))
                        .children(self.render_typing(sketch, (0., 0.), scale, cx))
                        .children(self.render_text_bar(sketch, (0., 0.), scale, (width * scale, height * scale), cx)),
                ),
                cx.entity().downgrade(),
            ))
            .child(grip)
            .into_any_element()
    }
}

/* === Public Functions === */

/// Annotations painted over the image they annotate, in a box that shows their `Drawing::frame`.
pub(crate) fn paint_annotations(inked: Rc<Inked>, palette: Palette) -> impl IntoElement {
    let pictures = Pictures { annotates: true, ..Pictures::default() };
    paint(Rc::new(pictures), inked, None, Vec::new(), palette, None, None)
}

/* === Private Functions === */

/// The pointer over a handle, which shows the ways it can be dragged.
fn handle_cursor(handle: Handle) -> CursorStyle {
    match handle {
        Handle::TopLeft | Handle::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        Handle::TopRight | Handle::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
        Handle::Top | Handle::Bottom => CursorStyle::ResizeUpDown,
        Handle::Left | Handle::Right => CursorStyle::ResizeLeftRight,
        Handle::Point(_) => CursorStyle::Crosshair,
    }
}

/// Gives the open drawing's canvas a right-click menu for the item the click selects: the four
/// stacking moves and Delete. With nothing under the pointer there is no menu.
fn arrange_menu(canvas: impl ContextMenuExt + IntoElement + 'static, outliner: WeakEntity<Outliner>) -> impl IntoElement {
    canvas.context_menu(move |popup, _, cx| {
        let selected = outliner
            .upgrade()
            .is_some_and(|outliner| outliner.read(cx).drawing.sketch.as_ref().is_some_and(|sketch| sketch.selected.is_some()));
        if !selected {
            return popup;
        }
        let popup = Arrange::ALL.into_iter().fold(popup, |popup, arrange| {
            let outliner = outliner.clone();
            popup.item(PopupMenuItem::new(arrange.title()).on_click(move |_, _, cx| {
                outliner.update(cx, |this, cx| this.arrange_selected(arrange, cx)).ok();
            }))
        });
        let outliner = outliner.clone();
        popup.separator().item(PopupMenuItem::new("Delete").on_click(move |_, _, cx| {
            outliner.update(cx, |this, cx| this.delete_selected(cx)).ok();
        }))
    })
}

/// The box a drawing is shown in: as wide as the column, in the drawing's shape. An empty one keeps the
/// height it has at its own size and leaves the rest of the column to draw in, which `paint` makes
/// part of the canvas when it is open, so the tools draw at their own size there.
fn frame(drawing: &Drawing, cx: &App) -> Div {
    let height = drawing.height.max(1.);
    if drawing.items.is_empty() {
        let own = div().w_full().max_w(px(kastalia_ink::WIDTH * zoom(cx))).aspect_ratio(kastalia_ink::WIDTH / height);
        return div().relative().w_full().child(own);
    }
    div().relative().w_full().aspect_ratio(drawing.width / height)
}

/// Paints the pictures and strokes of `inked` and the stroke in progress, with a frame and handles on the
/// selected item; with an `outliner`, also takes the
/// pointer: presses, drags and releases on the canvas draw, and a resize follows the pointer
/// anywhere in the window until the button is released.
///
/// On a whiteboard (`board`, with whether the hand is chosen) the canvas follows the board's view
/// over a dot grid that fills the board, so all of it is drawable; the canvas grows on release to
/// hold what was drawn. Annotations are drawn on the image and around it, and shown elsewhere in a
/// box that holds both. The middle
/// button, or the left one with the hand, pans; the wheel zooms around the pointer, and pans with Shift or the secondary key.
fn paint(
    pictures: Rc<Pictures>, inked: Rc<Inked>, outliner: Option<WeakEntity<Outliner>>, current: Vec<Contours>, palette: Palette,
    scale_out: Option<Rc<Cell<f32>>>, board: Option<(Rc<Cell<View>>, bool)>,
) -> impl IntoElement {
    let (width, height) = (inked.drawing.width, inked.drawing.height);
    let (placed, placed_board, placed_pictures) = (inked.clone(), board.clone(), pictures.clone());
    let refresh = outliner.clone();
    let room = board.is_none().then(|| shown_part(&inked, pictures.annotates));
    canvas(
        move |bounds, window, cx| {
            // A Canvas Point p Is Painted at origin + offset + p * scale.
            let (offset, scale) = match &placed_board {
                Some((view, _)) => {
                    let mut shown = view.get();
                    let size = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
                    if shown.follow(size, extent(&placed, placed_pictures.annotates)) {
                        // The Toolbar Shows the Zoom the Fit Chose.
                        if let Some(outliner) = refresh {
                            cx.defer(move |cx| {
                                outliner.update(cx, |_, cx| cx.notify()).ok();
                            });
                        }
                    }
                    view.set(shown);
                    (shown.offset, shown.zoom)
                }
                // In the Page a Box Holds the Image and the Notes Beside It.
                None if placed_pictures.annotates => {
                    let (left, top, right, _) = placed.drawing.frame();
                    let scale = bounds.size.width.as_f32() / (right - left).max(1.);
                    ((-left * scale, -top * scale), scale)
                }
                // An Empty Canvas Takes the Room Its Box Leaves Beside It.
                None if placed.drawing.items.is_empty() => {
                    let scale = bounds.size.height.as_f32() / height.max(1.);
                    let room = (bounds.size.width.as_f32() / scale.max(0.01)).round();
                    if let Some(outliner) = refresh.filter(|_| room > width) {
                        cx.defer(move |cx| {
                            outliner.update(cx, |this, cx| this.widen_sketch(room, cx)).ok();
                        });
                    }
                    ((0., 0.), scale)
                }
                None => ((0., 0.), bounds.size.width.as_f32() / width.max(1.)),
            };
            if let Some(out) = &scale_out {
                out.set(scale);
            }
            let canvas = window.insert_hitbox(bounds, HitboxBehavior::Normal);
            // The Pointer Shows Over Each Handle How It Is Dragged.
            let chosen = placed_pictures.selected.filter(|_| placed_pictures.selecting && placed_pictures.hidden.is_none());
            let handles =
                chosen.and_then(|index| placed.drawing.items.get(index)).map(|item| handles(item, scale, room)).unwrap_or_default();
            let handles = handles.into_iter().map(|(handle, (x, y))| {
                let middle = point(bounds.origin.x + px(offset.0 + x * scale), bounds.origin.y + px(offset.1 + y * scale));
                let grip = Bounds::centered_at(middle, size(px(HANDLE_SIZE * 1.5), px(HANDLE_SIZE * 1.5))).intersect(&bounds);
                (window.insert_hitbox(grip, HitboxBehavior::Normal), handle_cursor(handle))
            });
            let handles = handles.collect();
            Placement { offset, scale, canvas, handles }
        },
        move |bounds, placement, window, cx| {
            let Placement {
                offset,
                scale,
                canvas: hitbox,
                handles: grips,
            } = placement;
            let origin = bounds.origin;
            let to_window = move |x: f32, y: f32| point(origin.x + px(offset.0 + x * scale), origin.y + px(offset.1 + y * scale));
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                if board.is_some() {
                    board::paint_grid(window, bounds, offset, scale, palette.rule);
                }
                let rect = |picture: &Picture| {
                    Bounds::from_corners(to_window(picture.x, picture.y), to_window(picture.x + picture.width, picture.y + picture.height))
                };
                let whole = Bounds::from_corners(to_window(0., 0.), to_window(width, height));
                let annotated = pictures.annotates.then_some(whole);
                if let Some(image) = pictures.backdrop.clone() {
                    window.paint_image(bounds, whole, Corners::default(), image, 0, false).ok();
                }
                // Items Paint Bottom First, So Each Covers the Ones Below It.
                for (index, (item, look)) in inked.drawing.items.iter().zip(&inked.looks).enumerate() {
                    if pictures.hidden == Some(index) {
                        continue;
                    }
                    match (item, look) {
                        (Item::Picture(picture), _) => match pictures.images.get(index).cloned().flatten() {
                            Some(image) => {
                                window.paint_image(bounds, rect(picture), Corners::default(), image, 0, false).ok();
                            }
                            None => window.paint_quad(fill(rect(picture), palette.plate)),
                        },
                        _ => paint_ink(window, item, look, bounds, annotated, scale, &palette, to_window, cx),
                    }
                }
                for (polygons, colour, alpha) in &current {
                    let Some(path) = path_of(polygons, to_window) else { continue };
                    on_grounds(window, bounds, annotated, bounds, *colour, &palette, |window, annotates| {
                        window.paint_path(path.clone(), ink(*colour, annotates, &palette).opacity(*alpha));
                    });
                }
                if let Some(item) = pictures.selected.filter(|_| pictures.hidden.is_none()).and_then(|index| inked.drawing.items.get(index))
                {
                    if let Some((left, top, right, bottom)) = frame_of(item, scale, room) {
                        let frame = Bounds::from_corners(to_window(left, top), to_window(right, bottom));
                        window.paint_quad(gpui_kit::outline(frame, palette.accent, BorderStyle::Solid));
                    }
                    for (_, (x, y)) in handles(item, scale, room) {
                        let grip = Bounds::centered_at(to_window(x, y), size(px(HANDLE_SIZE), px(HANDLE_SIZE)));
                        window.paint_quad(fill(grip, palette.accent).corner_radii(px(2.)));
                    }
                }
            });
            let Some(outliner) = outliner else { return };
            let hand = board.as_ref().is_some_and(|(_, hand)| *hand);
            let cursor = match (hand, pictures.selecting, pictures.typing) {
                (true, _, _) => CursorStyle::OpenHand,
                (_, true, _) => CursorStyle::Arrow,
                (_, _, true) => CursorStyle::IBeam,
                _ => CursorStyle::Crosshair,
            };
            window.set_cursor_style(cursor, &hitbox);
            for (grip, cursor) in &grips {
                window.set_cursor_style(*cursor, grip);
            }
            // Window Positions Become Canvas Pixels, Kept Inside the Canvas Unless on a Board, Where a
            // Drawing Grows and an Image Has Room Around It.
            let on_board = board.is_some();
            let at = move |position: Point<Pixels>| {
                let (x, y) = ((position.x - origin.x).as_f32() - offset.0, (position.y - origin.y).as_f32() - offset.1);
                let (x, y) = (x / scale, y / scale);
                Sample {
                    x: if on_board { x } else { x.clamp(0., width) },
                    y: if on_board { y } else { y.clamp(0., height) },
                    pressure: 0.5,
                }
            };
            let view = board.map(|(view, _)| view);
            let press = outliner.clone();
            let press_view = view.clone();
            let pressed = hitbox.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || !pressed.is_hovered(window) {
                    return;
                }
                if let Some(view) = &press_view {
                    let mut touched = view.get();
                    touched.touched = true;
                    view.set(touched);
                }
                if let Some(view) = &press_view
                    && (event.button == MouseButton::Middle || (event.button == MouseButton::Left && hand))
                {
                    cx.stop_propagation();
                    board::start_pan(view, event.position);
                } else if event.button == MouseButton::Left {
                    cx.stop_propagation();
                    press
                        .update(cx, |this, cx| {
                            this.canvas_press(at(event.position), event.click_count, event.modifiers.shift, window, cx);
                        })
                        .ok();
                } else if event.button == MouseButton::Right {
                    // The Click Selects What It Is On, Then Bubbles On to Open Its Menu.
                    press
                        .update(cx, |this, cx| {
                            // Typing Ends First, or the Menu Would Act on the Text Stored as It Opens.
                            this.stop_typing(window, cx);
                            this.sketch_select_at(at(event.position), cx);
                        })
                        .ok();
                }
            });
            let drag = outliner.clone();
            let drag_view = view.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let panned = drag_view.as_ref().is_some_and(|view| board::follow_pan(view, event.position, window));
                if !panned {
                    drag.update(cx, |this, cx| {
                        // A Line or Arrow Drawn Point by Point Follows the Pointer Between Clicks Too.
                        if event.pressed_button == Some(MouseButton::Left) || this.placing() {
                            this.sketch_drag(at(event.position), event.position.y, event.modifiers.shift, cx);
                        }
                    })
                    .ok();
                }
            });
            let release = outliner.clone();
            let release_view = view.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let panned = release_view.as_ref().is_some_and(|view| board::end_pan(view));
                if !panned && event.button == MouseButton::Left {
                    release.update(cx, |this, cx| this.sketch_release(cx)).ok();
                }
            });
            let Some(view) = view else { return };
            board::on_scroll(window, hitbox, view, origin, outliner);
        },
    )
    // Placed at the Corner of Its Box; Left Alone, It Would Come After What Gives an Empty One Its Height.
    .absolute()
    .inset_0()
    .size_full()
}

/// Puts a picture in the file store, once it reads as one, and returns its hash and its size in pixels.
fn store_picture(blobs: &dyn kastalia_runtime::BlobStore, bytes: &[u8]) -> Result<(String, (f32, f32)), String> {
    let size = picture_size(bytes).ok_or("That image could not be read.")?;
    let hash = blobs.put(bytes).map_err(|error| format!("Cannot store the image: {error}"))?;
    Ok((hash, size))
}

/// A picture's size in pixels, read from its header without decoding it.
fn picture_size(bytes: &[u8]) -> Option<(f32, f32)> {
    let (width, height) = kastalia_ink::picture_size(std::io::Cursor::new(bytes))?;
    (width > 0 && height > 0).then_some((width as f32, height as f32))
}

/* === Tests === */
