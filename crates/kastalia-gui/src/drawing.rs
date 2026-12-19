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
// a toolbar with the pen, highlighter and eraser, the colours and Undo appears above it, and a grip
// under it changes its height. The select tool picks a picture or a stroke to move, delete or
// restack: Page Up and Page Down bring it forward or send it backward, Home and End bring it to
// the front or send it to the back, and its right-click menu offers the same. Each finished
// stroke, erase gesture, move, restack or resize is one `EditBlock`,
// so it enters the undo history and reaches SQLite like typing does, and nothing runs on the edit
// path while the pen moves except adding a point to the stroke in progress.
//
// GPUI does not deliver pen pressure yet, so a pen draws as a mouse and the width follows the
// speed: fast strokes thin out, as with a real pen. Points keep a pressure value, so real pressure
// can replace the estimate without changing the stored format.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

// Third Party Imports
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Caret, Outliner, key};
use crate::clipboard::{self, Copy};
use crate::components::{HoverTools, ToolButton, h_stack, icon, v_stack};
use crate::theme::{Palette, ui, zoom};
use kastalia_domain::NodeId;
use kastalia_domain::edits::EditBlock;
use kastalia_domain::markup::fence;
use kastalia_ink::{Arrange, Colour, Drawing, Item, LANGUAGE, Picture, Point as Sample, Stroke, Tool, outline};
use kastalia_runtime::BlobStore;

/* === Constants === */

/// Stroke widths at middle pressure, in logical pixels.
const PEN_WIDTH: f32 = 2.5;
const HIGHLIGHTER_WIDTH: f32 = 14.;

/// How far the eraser reaches around the pointer, in logical pixels.
const ERASER_RADIUS: f32 = 6.;

/// How far the pointer must move before a stroke takes another point, in logical pixels.
const MIN_STEP: f32 = 0.75;

/// The pointer travel per event at which a stroke is thinnest, standing in for pen pressure.
const FAST_STEP: f32 = 24.;

/// How much larger a copied drawing is than its canvas, so it stays sharp where it is pasted.
const COPY_SCALE: f32 = 2.;

/// How many drawings at rest keep their outlines between frames.
const CACHE_LIMIT: usize = 64;

/// The space kept around the strokes when a whiteboard canvas grows, in canvas pixels.
const BOARD_MARGIN: f32 = 40.;

/// The space around a whiteboard's strokes when they are fitted to the window, in logical pixels.
const BOARD_PADDING: f32 = 60.;

/// The spacing of the whiteboard's dot grid in canvas pixels, and the closest the dots may be on
/// screen before every other one is left out, in logical pixels.
const GRID_STEP: f32 = 32.;
const GRID_MIN_GAP: f32 = 24.;

/// How far a whiteboard zooms out and in.
const BOARD_ZOOM: (f32, f32) = (0.1, 8.);

/// The zoom of one toolbar step.
const ZOOM_STEP: f32 = 1.25;

/// How many pictures stay decoded for painting.
const PICTURE_LIMIT: usize = 64;

/// The longest side a picture is decoded at; larger ones are scaled down for the screen.
const PICTURE_SIDE: u32 = 2048;

/// How much of the board or canvas a pasted picture may take, and the smallest a resize leaves it.
const PICTURE_ROOM: f32 = 0.6;
const PICTURE_MIN: f32 = 16.;

/// How close to a selected picture's corner a press resizes it, in logical pixels.
const HANDLE_REACH: f32 = 12.;

/// How close to a stroke a press of the select tool picks it, in logical pixels.
const STROKE_REACH: f32 = 6.;

/// How far a selected stroke's frame stands off it, in logical pixels.
const STROKE_FRAME: f32 = 4.;

/* === Macros === */

/* === Type Aliases === */

/// A filled outline in canvas pixels, with its colour and opacity.
type Shape = (Vec<(f32, f32)>, Colour, f32);

/* === Structs === */

/// A drawing with its strokes outlined, ready to paint: one shape per item, none for pictures.
#[derive(Debug)]
pub struct Inked {
    pub drawing: Drawing,
    shapes: Vec<Option<Shape>>,

    /// The lines of the fence body that did not read, counted from 1, so the block can say so.
    pub unread: Vec<usize>,
}

/// Drawings at rest, outlined once per text and kept while they are shown, and the pictures on
/// them, decoded once per blob.
#[derive(Default)]
pub struct Inks {
    inked: RefCell<HashMap<String, Rc<Inked>>>,
    pictures: RefCell<HashMap<String, Option<Arc<RenderImage>>>>,
    retired: RefCell<Vec<Arc<RenderImage>>>,
}

/// The decoded pictures of a drawing, one per item (none for strokes), and the item selected.
#[derive(Default)]
struct Pictures {
    images: Vec<Option<Arc<RenderImage>>>,
    selected: Option<usize>,

    /// Whether the select tool is chosen, so the pointer shows as an arrow.
    selecting: bool,
}

/// An item being moved, or a picture being resized: where the press was and the item then.
struct Moving {
    index: usize,
    start: Sample,
    original: Item,
    resize: bool,
    moved: bool,
}

/// The drawing open for drawing, its tools and the gesture in progress.
pub struct Sketch {
    pub block: NodeId,
    pub brush: Brush,
    pub colour: Colour,
    inked: Rc<Inked>,
    stroke: Option<Stroke>,
    erased: bool,

    /// The item chosen with the select tool, as an index into the drawing's items.
    pub selected: Option<usize>,
    moving: Option<Moving>,

    /// Where a resize started, in window pixels, and the height then.
    resize: Option<(Pixels, f32)>,

    /// Window pixels per canvas pixel, as last painted.
    scale: Rc<Cell<f32>>,

    /// The view of the drawing when it is open as a whiteboard over the whole window.
    pub board: Option<Rc<Cell<View>>>,
}

/// How a whiteboard shows its canvas: a canvas point `p` is painted at `offset + p * zoom` from the
/// board's corner. The canvas paints it, so panning and zooming with the pointer need no render.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub offset: (f32, f32),
    pub zoom: f32,

    /// False until the first paint fits the strokes to the board.
    pub fitted: bool,

    /// True once the pointer pans, zooms or draws; until then the strokes are fitted again when the
    /// board changes size, as when the window goes full screen.
    touched: bool,

    /// The board's size, as last painted.
    pub size: (f32, f32),

    /// Where a pan started, in window pixels, and the offset then.
    pan: Option<(Point<Pixels>, (f32, f32))>,
}

/* === Enums === */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Brush {
    Pen,
    Highlighter,
    Eraser,
    Hand,
    Select,
}

/* === Traits === */

/* === Implementations === */

impl Inked {
    fn new(drawing: Drawing) -> Self {
        Self::with_unread(drawing, Vec::new())
    }

    fn with_unread(drawing: Drawing, unread: Vec<usize>) -> Self {
        let shapes = drawing.items.iter().map(item_shape).collect();
        Self { drawing, shapes, unread }
    }
}

impl Inks {
    /// The drawing written as `body`, outlined.
    pub fn get(&self, body: &str) -> Rc<Inked> {
        let mut inked = self.inked.borrow_mut();
        if let Some(found) = inked.get(body) {
            return found.clone();
        }
        if inked.len() >= CACHE_LIMIT {
            inked.clear();
        }
        let (drawing, unread) = Drawing::read(body);
        let made = Rc::new(Inked::with_unread(drawing, unread));
        inked.insert(body.to_owned(), made.clone());
        made
    }

    /// The picture stored as `hash`, decoded for painting; `None` when it is missing or unreadable.
    pub fn picture(&self, hash: &str, blobs: &dyn BlobStore) -> Option<Arc<RenderImage>> {
        if let Some(found) = self.pictures.borrow().get(hash) {
            return found.clone();
        }
        let decoded = blobs.get(hash).ok().and_then(|bytes| decode_picture(&bytes));
        let mut pictures = self.pictures.borrow_mut();
        if pictures.len() >= PICTURE_LIMIT {
            self.retired.borrow_mut().extend(pictures.drain().filter_map(|(_, image)| image));
        }
        pictures.insert(hash.to_owned(), decoded.clone());
        decoded
    }

    /// Frees the atlas space of pictures the cache let go of.
    pub fn release(&self, window: &mut Window) {
        for image in self.retired.borrow_mut().drain(..) {
            window.drop_image(image).ok();
        }
    }
}

impl Brush {
    fn icon(self) -> &'static str {
        match self {
            Self::Pen => "pen",
            Self::Highlighter => "highlighter",
            Self::Eraser => "eraser",
            Self::Hand => "hand",
            Self::Select => "mouse-pointer-2",
        }
    }
}

impl View {
    fn new() -> Self {
        Self {
            offset: (0., 0.),
            zoom: 1.,
            fitted: false,
            touched: false,
            size: (0., 0.),
            pan: None,
        }
    }

    /// Shows the canvas rectangle `extent` (left, top, right, bottom) in the middle of the board, no
    /// larger than its own size.
    fn fit(&mut self, extent: (f32, f32, f32, f32)) {
        let (w, h) = self.size;
        let (width, height) = ((extent.2 - extent.0).max(1.), (extent.3 - extent.1).max(1.));
        let zoom = ((w - 2. * BOARD_PADDING) / width).min((h - 2. * BOARD_PADDING) / height);
        self.zoom = zoom.clamp(BOARD_ZOOM.0, 1.);
        self.offset = ((w - width * self.zoom) / 2. - extent.0 * self.zoom, (h - height * self.zoom) / 2. - extent.1 * self.zoom);
        self.fitted = true;
    }

    /// Zooms by `factor`, keeping the point at `at` (from the board's corner) where it is.
    fn zoom_at(&mut self, factor: f32, at: (f32, f32)) {
        let zoom = (self.zoom * factor).clamp(BOARD_ZOOM.0, BOARD_ZOOM.1);
        let ratio = zoom / self.zoom;
        self.offset = (at.0 - (at.0 - self.offset.0) * ratio, at.1 - (at.1 - self.offset.1) * ratio);
        self.zoom = zoom;
    }
}

impl Outliner {
    /// Opens the drawing block `block` for drawing, leaving any block being edited.
    pub(crate) fn start_sketch(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        self.stop_editing();
        let Some(body) = self.drawing_body(block) else { return };
        let (brush, colour) = self.sketch.as_ref().map_or((Brush::Pen, Colour::Ink), |sketch| (sketch.brush, sketch.colour));
        self.sketch = Some(Sketch {
            block,
            brush,
            colour,
            inked: Rc::new(Inked::new(Drawing::parse(&body))),
            stroke: None,
            erased: false,
            selected: None,
            moving: None,
            resize: None,
            scale: Rc::new(Cell::new(1.)),
            board: None,
        });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Closes the whiteboard when the open drawing is on one, otherwise the open drawing; false when
    /// none is open.
    pub(crate) fn stop_sketch(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(sketch) = self.sketch.as_mut().filter(|sketch| sketch.board.is_some()) {
            sketch.board = None;
            if sketch.brush == Brush::Hand {
                sketch.brush = Brush::Pen;
            }
            cx.notify();
            return true;
        }
        let open = self.sketch.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    /// Opens the open drawing as a whiteboard over the whole window.
    pub(crate) fn expand_sketch(&mut self, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.sketch else { return };
        sketch.board = Some(Rc::new(Cell::new(View::new())));
        cx.notify();
    }

    /// Puts the window in full screen while a whiteboard is open, and back when it closes, unless it
    /// was full screen already.
    pub(crate) fn sync_fullscreen(&mut self, window: &mut Window) {
        let board = self.sketch.as_ref().is_some_and(|sketch| sketch.board.is_some());
        if board && !self.board_fullscreen && !window.is_fullscreen() {
            window.toggle_fullscreen();
            self.board_fullscreen = true;
        } else if !board && self.board_fullscreen {
            if window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            self.board_fullscreen = false;
        }
    }

    /// Zooms the whiteboard by `factor` around its middle, or fits the canvas to it with `None`.
    pub(crate) fn zoom_board(&mut self, factor: Option<f32>, cx: &mut Context<Self>) {
        let Some(sketch) = &self.sketch else { return };
        let Some(board) = &sketch.board else { return };
        let mut view = board.get();
        match factor {
            Some(factor) => view.zoom_at(factor, (view.size.0 / 2., view.size.1 / 2.)),
            None => view.fit(extent(&sketch.inked)),
        }
        view.touched = true;
        board.set(view);
        cx.notify();
    }

    /// Reads the open drawing again from its block, after undo or redo changed it.
    pub(crate) fn reload_sketch(&mut self) {
        let Some(block) = self.sketch.as_ref().map(|sketch| sketch.block) else { return };
        match self.drawing_body(block) {
            Some(body) => {
                if let Some(sketch) = &mut self.sketch {
                    sketch.inked = Rc::new(Inked::new(Drawing::parse(&body)));
                    sketch.selected = sketch.selected.filter(|&index| index < sketch.inked.drawing.items.len());
                    sketch.moving = None;
                    sketch.stroke = None;
                    sketch.erased = false;
                    sketch.resize = None;
                }
            }
            None => self.sketch = None,
        }
    }

    /// The body of `block` when it is a drawing.
    fn drawing_body(&self, block: NodeId) -> Option<String> {
        self.workspace.read(|graph| {
            let node = graph.node(block)?;
            fence(&node.content).filter(|fence| fence.language == LANGUAGE).map(|fence| fence.body.to_owned())
        })
    }

    pub(crate) fn sketch_press(&mut self, at: Sample, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.sketch else { return };
        match sketch.brush {
            Brush::Eraser => erase(sketch, at),
            Brush::Hand => {}
            Brush::Select => {
                let drawing = &sketch.inked.drawing;
                let scale = sketch.scale.get().max(0.01);
                let reach = HANDLE_REACH / scale;
                let corner = sketch.selected.filter(|&index| {
                    matches!(drawing.items.get(index), Some(Item::Picture(picture))
                        if (at.x - (picture.x + picture.width)).abs() <= reach && (at.y - (picture.y + picture.height)).abs() <= reach)
                });
                let (index, resize) = match corner {
                    Some(index) => (Some(index), true),
                    None => (drawing.item_at(at.x, at.y, STROKE_REACH / scale), false),
                };
                sketch.selected = index;
                sketch.moving = index.map(|index| Moving {
                    index,
                    start: at,
                    original: drawing.items[index].clone(),
                    resize,
                    moved: false,
                });
            }
            brush => {
                let (tool, width) = match brush {
                    Brush::Highlighter => (Tool::Highlighter, HIGHLIGHTER_WIDTH),
                    _ => (Tool::Pen, PEN_WIDTH),
                };
                sketch.stroke = Some(Stroke {
                    tool,
                    colour: sketch.colour,
                    width,
                    points: vec![at],
                });
            }
        }
        cx.notify();
    }

    pub(crate) fn sketch_drag(&mut self, at: Sample, y: Pixels, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.sketch else { return };
        if let Some((start, height)) = sketch.resize {
            let mut drawing = sketch.inked.drawing.clone();
            drawing.set_height((height + (y - start).as_f32() / sketch.scale.get().max(0.01)).round());
            sketch.inked = Rc::new(Inked {
                drawing,
                shapes: sketch.inked.shapes.clone(),
                unread: Vec::new(),
            });
            cx.notify();
            return;
        }
        if let Some(moving) = &mut sketch.moving {
            let (dx, dy) = (at.x - moving.start.x, at.y - moving.start.y);
            let mut item = moving.original.clone();
            match &mut item {
                // Resizing From the Corner Keeps the Picture's Shape.
                Item::Picture(picture) if moving.resize => {
                    let width = (picture.width + dx.max(dy * picture.width / picture.height)).max(PICTURE_MIN);
                    picture.height *= width / picture.width;
                    picture.width = width;
                }
                item => item.translate(dx, dy),
            }
            moving.moved = true;
            let mut drawing = sketch.inked.drawing.clone();
            let mut shapes = sketch.inked.shapes.clone();
            shapes[moving.index] = item_shape(&item);
            drawing.items[moving.index] = item;
            sketch.inked = Rc::new(Inked { drawing, shapes, unread: Vec::new() });
            cx.notify();
            return;
        }
        if sketch.brush == Brush::Eraser {
            erase(sketch, at);
            cx.notify();
            return;
        }
        let Some(stroke) = &mut sketch.stroke else { return };
        let Some(last) = stroke.points.last().copied() else { return };
        let step = ((at.x - last.x).powi(2) + (at.y - last.y).powi(2)).sqrt();
        if step < MIN_STEP {
            return;
        }
        // Faster Movement Draws Thinner, Eased So the Width Changes Smoothly.
        let target = 0.75 - step.min(FAST_STEP) / FAST_STEP * 0.45;
        stroke.points.push(Sample {
            pressure: last.pressure * 0.7 + target * 0.3,
            ..at
        });
        cx.notify();
    }

    /// Ends the gesture in progress and stores what it changed as one edit.
    pub(crate) fn sketch_release(&mut self, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.sketch else { return };
        let moved = sketch.moving.take().is_some_and(|moving| moving.moved);
        let mut changed = std::mem::take(&mut sketch.erased) || sketch.resize.take().is_some() || moved;
        let mut drawing = sketch.inked.drawing.clone();
        if let Some(stroke) = sketch.stroke.take() {
            drawing.items.push(Item::Stroke(stroke));
            changed = true;
        }
        if changed {
            self.store_sketch(drawing, cx);
        }
    }

    /// Stores `drawing` as the open drawing's block, as one edit. On a whiteboard the canvas first
    /// grows to hold everything on it, and the view shifts with it so nothing moves on screen.
    fn store_sketch(&mut self, mut drawing: Drawing, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.sketch else { return };
        if let Some(board) = &sketch.board {
            let shift = drawing.grow_to_fit(BOARD_MARGIN);
            let mut view = board.get();
            view.offset = (view.offset.0 - shift.0 * view.zoom, view.offset.1 - shift.1 * view.zoom);
            board.set(view);
        }
        let block = sketch.block;
        sketch.inked = Rc::new(Inked::new(drawing));
        let content = sketch.inked.drawing.fence();
        let result = self.workspace.apply(EditBlock { block, content });
        self.report(result);
        cx.notify();
    }

    /// Places the picture `bytes` on the open drawing, in the middle of what is shown, no larger
    /// than its own size or most of the view, and selects it. The bytes go to the blob store first,
    /// so the edit that places the picture only names them.
    pub(crate) fn place_picture(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let Some(sketch) = &self.sketch else { return };
        let Some((width, height)) = picture_size(bytes) else {
            self.status = Some("That image could not be read.".into());
            cx.notify();
            return;
        };
        let hash = match self.workspace.blobs().put(bytes) {
            Ok(hash) => hash,
            Err(error) => {
                self.status = Some(format!("Cannot store the image: {error}").into());
                cx.notify();
                return;
            }
        };
        let drawing = &sketch.inked.drawing;
        let (centre, room) = match sketch.board.as_ref().map(|board| board.get()) {
            Some(view) => (
                ((view.size.0 / 2. - view.offset.0) / view.zoom, (view.size.1 / 2. - view.offset.1) / view.zoom),
                view.size.0.min(view.size.1) * PICTURE_ROOM / view.zoom,
            ),
            None => ((drawing.width / 2., drawing.height / 2.), drawing.width.min(drawing.height) * 0.8),
        };
        let fit = (room / width.max(height)).min(1.);
        let (width, height) = (width * fit, height * fit);
        let mut drawing = drawing.clone();
        drawing.items.push(Item::Picture(Picture {
            hash,
            x: (centre.0 - width / 2.).round(),
            y: (centre.1 - height / 2.).round(),
            width: width.round().max(1.),
            height: height.round().max(1.),
        }));
        if let Some(sketch) = &mut self.sketch {
            sketch.selected = Some(drawing.items.len() - 1);
            sketch.brush = Brush::Select;
        }
        self.store_sketch(drawing, cx);
    }

    /// Places the image on the clipboard on the open drawing; false when the clipboard holds none.
    pub(crate) fn paste_picture(&mut self, cx: &mut Context<Self>) -> bool {
        let image = cx.read_from_clipboard().and_then(|item| {
            item.entries().iter().find_map(|entry| match entry {
                ClipboardEntry::Image(image) => Some(image.bytes.clone()),
                _ => None,
            })
        });
        let Some(bytes) = image else { return false };
        self.place_picture(&bytes, cx);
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
            this.update(cx, |this, cx| {
                for path in paths {
                    match std::fs::read(&path) {
                        Ok(bytes) => this.place_picture(&bytes, cx),
                        Err(error) => this.status = Some(format!("Cannot read {}: {error}", path.display()).into()),
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Removes the selected picture or stroke from the open drawing; false when none is selected.
    pub(crate) fn delete_selected(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(sketch) = &mut self.sketch else { return false };
        let Some(index) = sketch.selected.take().filter(|&index| index < sketch.inked.drawing.items.len()) else { return false };
        let mut drawing = sketch.inked.drawing.clone();
        drawing.items.remove(index);
        self.store_sketch(drawing, cx);
        true
    }

    /// Moves the selected picture or stroke along the open drawing's stacking order, as one edit
    /// when it moves; false when none is selected.
    pub(crate) fn arrange_selected(&mut self, arrange: Arrange, cx: &mut Context<Self>) -> bool {
        let Some(sketch) = &mut self.sketch else { return false };
        let Some(index) = sketch.selected.filter(|&index| index < sketch.inked.drawing.items.len()) else { return false };
        let mut drawing = sketch.inked.drawing.clone();
        if let Some(to) = drawing.arrange(index, arrange) {
            sketch.selected = Some(to);
            self.store_sketch(drawing, cx);
        }
        true
    }

    /// Selects the picture or stroke under `at` in the open drawing, or nothing, as a right-click
    /// does before its menu opens.
    pub(crate) fn sketch_select_at(&mut self, at: Sample, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.sketch else { return };
        let reach = STROKE_REACH / sketch.scale.get().max(0.01);
        sketch.selected = sketch.inked.drawing.item_at(at.x, at.y, reach);
        cx.notify();
    }

    /// Keys for the open drawing: the secondary key with V pastes an image, Delete or Backspace
    /// removes the selected item, Page Up, Page Down, Home and End restack it, and Enter closes the
    /// drawing and starts a new block below it.
    pub(crate) fn sketch_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.sketch.is_none() || self.editing.is_some() {
            return;
        }
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        let handled = if keystroke.key == "v" && modifiers.secondary(cx) && !modifiers.alt && !modifiers.shift {
            self.paste_picture(cx)
        } else if matches!(keystroke.key.as_str(), "delete" | "backspace") && !modifiers.modified() {
            self.delete_selected(cx)
        } else if let Some(arrange) =
            Arrange::ALL.into_iter().find(|arrange| arrange.key() == keystroke.key).filter(|_| !modifiers.modified())
        {
            self.arrange_selected(arrange, cx)
        } else if keystroke.key == "enter" && !modifiers.modified() {
            let block = self.sketch.take().map(|sketch| sketch.block);
            block.inspect(|&block| self.insert_after(block, window, cx)).is_some()
        } else {
            false
        };
        if handled {
            cx.stop_propagation();
        }
    }

    /// The decoded pictures of `drawing` and the selected one, for painting.
    fn pictures(&self, drawing: &Drawing, sketch: Option<&Sketch>) -> Rc<Pictures> {
        let blobs = self.workspace.blobs();
        Rc::new(Pictures {
            images: drawing
                .items
                .iter()
                .map(|item| match item {
                    Item::Picture(picture) => self.inks.picture(&picture.hash, blobs),
                    Item::Stroke(_) => None,
                })
                .collect(),
            selected: sketch.and_then(|sketch| sketch.selected),
            selecting: sketch.is_some_and(|sketch| sketch.brush == Brush::Select),
        })
    }

    pub(crate) fn start_resize(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.sketch else { return };
        sketch.resize = Some((y, sketch.inked.drawing.height));
        cx.notify();
    }

    /// Puts the drawing written as `body` on the clipboard as an image on the page's background.
    pub(crate) fn copy_drawing(&mut self, body: &str, cx: &mut Context<Self>) {
        let palette = self.palette;
        let drawing = Drawing::parse(body);
        let blobs = self.workspace.blobs();
        let copied = kastalia_ink::png(
            &drawing,
            COPY_SCALE,
            |colour| rgb(colour_of(colour, &palette)),
            Some(rgb(palette.ground)),
            |hash| blobs.get(hash).ok(),
        )
        .ok_or_else(|| "The drawing could not be drawn.".to_owned())
        .and_then(|png| clipboard::copy(Copy::Image { bytes: png, kind: "image/png".into() }, cx));
        match copied {
            Ok(()) => self.inform("Copied the drawing."),
            Err(error) => self.status = Some(error.into()),
        }
        cx.notify();
    }

    /// A drawing block that is not being edited as text: at rest, or open for drawing. A drawing
    /// open on the whiteboard shows at rest in its block.
    pub(crate) fn render_drawing(&self, id: NodeId, body: String, cx: &mut Context<Self>) -> AnyElement {
        match &self.sketch {
            Some(sketch) if sketch.block == id && sketch.board.is_none() => self.render_sketch(id, sketch, cx),
            _ => self.render_drawing_at_rest(id, body, cx),
        }
    }

    fn render_drawing_at_rest(&self, id: NodeId, body: String, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let inked = self.inks.get(&body);
        let empty = inked.drawing.items.is_empty();
        let (copied, menu_body, outliner) = (body.clone(), body, cx.entity().downgrade());
        let content = div()
            .id(("drawing", key(id)))
            .w_full()
            .py_1()
            .cursor_pointer()
            .child(
                frame(&inked.drawing, cx)
                    .rounded_md()
                    .when(empty, |frame| frame.bg(palette.plate))
                    .child(paint(self.pictures(&inked.drawing, None), inked, None, Vec::new(), palette, None, None))
                    .when(empty, |frame| {
                        frame.child(
                            div()
                                .absolute()
                                .size_full()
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
                popup
                    .item(PopupMenuItem::new("Copy Image").on_click(move |_, _, cx| {
                        image.update(cx, |this, cx| this.copy_drawing(&image_body, cx)).ok();
                    }))
                    .item(PopupMenuItem::new("Edit Source").on_click(move |_, window, cx| {
                        source.update(cx, |this, cx| this.edit(id, Caret::End, window, cx)).ok();
                    }))
                    .separator()
                    .item(PopupMenuItem::new("Delete").on_click(move |_, window, cx| {
                        delete.update(cx, |this, cx| this.delete_block(id, window, cx)).ok();
                    }))
            });
        HoverTools::new(("drawing-tools", key(id)), content)
            .tool(ToolButton::new("copy", "copy").on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.copy_drawing(&copied, cx);
            })))
            .into_any_element()
    }

    /// The open drawing as a whiteboard over the whole window, when it is on one.
    pub(crate) fn render_whiteboard(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sketch = self.sketch.as_ref()?;
        let board = sketch.board.clone()?;
        let palette = self.palette;
        let current = sketch.stroke.iter().map(shape).collect();
        let hand = sketch.brush == Brush::Hand;
        let surface = div().id("whiteboard-surface").relative().flex_1().overflow_hidden().child(paint(
            self.pictures(&sketch.inked.drawing, Some(sketch)),
            sketch.inked.clone(),
            Some(cx.entity().downgrade()),
            current,
            palette,
            Some(sketch.scale.clone()),
            Some((board, hand)),
        ));
        let surface = arrange_menu(surface, cx.entity().downgrade());
        let toolbar =
            h_stack().w_full().justify_center().p_2().border_b_1().border_color(palette.rule).child(self.sketch_toolbar(sketch, cx));
        Some(
            deferred(v_stack().id("whiteboard").absolute().inset_0().occlude().bg(palette.ground).child(toolbar).child(surface))
                .with_priority(3)
                .into_any_element(),
        )
    }

    /// The tools of the open drawing: brushes, colours, undo and the view, then Done.
    fn sketch_toolbar(&self, sketch: &Sketch, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        let on_board = sketch.board.as_ref().map(|board| board.get());
        let brushes: &[Brush] = if on_board.is_some() {
            &[Brush::Pen, Brush::Highlighter, Brush::Eraser, Brush::Select, Brush::Hand]
        } else {
            &[Brush::Pen, Brush::Highlighter, Brush::Eraser, Brush::Select]
        };
        let brushes = brushes.iter().map(|&brush| {
            ToolButton::new(brush.icon(), brush.icon()).active(sketch.brush == brush).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(sketch) = &mut this.sketch {
                    sketch.brush = brush;
                }
                cx.notify();
            }))
        });
        let colours = Colour::ALL.map(|colour| {
            let chosen = sketch.colour == colour && matches!(sketch.brush, Brush::Pen | Brush::Highlighter);

            div()
                .id(colour.name())
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .when(chosen, |swatch| swatch.border_2().border_color(palette.accent))
                .child(div().size(px(14.)).rounded_full().bg(colour_of(colour, &palette)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(sketch) = &mut this.sketch {
                        sketch.colour = colour;
                        if !matches!(sketch.brush, Brush::Pen | Brush::Highlighter) {
                            sketch.brush = Brush::Pen;
                        }
                    }
                    cx.notify();
                }))
        });
        let separator = || div().w(px(1.)).h(px(18.)).mx_1().bg(palette.rule);
        let view = match on_board {
            None => h_stack().child(ToolButton::new("expand", "maximize-2").on_click(cx.listener(|this, _, _, cx| this.expand_sketch(cx)))),
            Some(view) => h_stack()
                .gap_0p5()
                .child(
                    ToolButton::new("zoom-out", "zoom-out")
                        .on_click(cx.listener(|this, _, _, cx| this.zoom_board(Some(1. / ZOOM_STEP), cx))),
                )
                .child(
                    div()
                        .min_w(px(44.))
                        .text_center()
                        .text_size(ui(12.))
                        .text_color(palette.muted)
                        .child(format!("{:.0}%", view.zoom * 100.)),
                )
                .child(ToolButton::new("zoom-in", "zoom-in").on_click(cx.listener(|this, _, _, cx| this.zoom_board(Some(ZOOM_STEP), cx))))
                .child(ToolButton::new("fit", "scan").on_click(cx.listener(|this, _, _, cx| this.zoom_board(None, cx))))
                .child(ToolButton::new("shrink", "minimize-2").on_click(cx.listener(|this, _, _, cx| {
                    this.stop_sketch(cx);
                }))),
        };
        h_stack()
            .self_start()
            .gap_0p5()
            .p_0p5()
            .rounded_md()
            .bg(palette.ground)
            .border_1()
            .border_color(palette.rule)
            .children(brushes)
            .child(separator())
            .children(colours)
            .child(separator())
            .child(ToolButton::new("image", "image-plus").on_click(cx.listener(|this, _, window, cx| this.insert_pictures(window, cx))))
            .when(sketch.selected.is_some(), |toolbar| {
                toolbar.child(ToolButton::new("delete-selected", "trash").on_click(cx.listener(|this, _, _, cx| {
                    this.delete_selected(cx);
                })))
            })
            .child(ToolButton::new("undo", "undo-2").on_click(cx.listener(|this, _, window, cx| this.history(true, window, cx))))
            .child(separator())
            .child(view)
            .child(separator())
            .child(
                h_stack()
                    .id("done")
                    .gap_1()
                    .px_2()
                    .h(px(28.))
                    .rounded(px(2.))
                    .cursor_pointer()
                    .text_size(ui(13.))
                    .text_color(palette.muted)
                    .hover(move |done| done.bg(palette.plate))
                    .child(icon("check", palette.muted, 16.))
                    .child("Done")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sketch = None;
                        cx.notify();
                    })),
            )
    }

    fn render_sketch(&self, id: NodeId, sketch: &Sketch, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let toolbar = self.sketch_toolbar(sketch, cx);
        let current = sketch.stroke.iter().map(shape).collect();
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
            .child(toolbar)
            .child(arrange_menu(
                div().id(("drawing-canvas", key(id))).w_full().child(
                    frame(&sketch.inked.drawing, cx)
                        .rounded_md()
                        .border_1()
                        .border_color(palette.rule)
                        .bg(palette.plate.opacity(0.35))
                        .child(paint(
                            self.pictures(&sketch.inked.drawing, Some(sketch)),
                            sketch.inked.clone(),
                            Some(cx.entity().downgrade()),
                            current,
                            palette,
                            Some(sketch.scale.clone()),
                            None,
                        )),
                ),
                cx.entity().downgrade(),
            ))
            .child(grip)
            .into_any_element()
    }
}

/* === Public Functions === */

/// The colour a stroke colour paints in `palette`: ink follows the text, the others are lighter
/// on dark themes so they keep their contrast.
pub fn colour_of(colour: Colour, palette: &Palette) -> Hsla {
    let (hue, saturation, light, dark) = match colour {
        Colour::Ink => return palette.ink,
        Colour::Red => (10., 0.70, 0.45, 0.64),
        Colour::Blue => (215., 0.56, 0.42, 0.68),
        Colour::Green => (123., 0.35, 0.36, 0.60),
        Colour::Amber => (40., 0.78, 0.49, 0.60),
    };
    hsla(hue / 360., saturation, if palette.dark { dark } else { light }, 1.)
}

/* === Private Functions === */

fn shape(stroke: &Stroke) -> Shape {
    (outline(stroke), stroke.colour, stroke.tool.alpha())
}

fn item_shape(item: &Item) -> Option<Shape> {
    match item {
        Item::Stroke(stroke) => Some(shape(stroke)),
        Item::Picture(_) => None,
    }
}

/// Gives the open drawing's canvas a right-click menu for the item the click selects: the four
/// stacking moves and Delete. With nothing under the pointer there is no menu.
fn arrange_menu(canvas: Stateful<Div>, outliner: WeakEntity<Outliner>) -> impl IntoElement {
    canvas.context_menu(move |popup, _, cx| {
        let selected =
            outliner.upgrade().is_some_and(|outliner| outliner.read(cx).sketch.as_ref().is_some_and(|sketch| sketch.selected.is_some()));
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

/// Removes the strokes the eraser touches at `at`.
fn erase(sketch: &mut Sketch, at: Sample) {
    let mut drawing = sketch.inked.drawing.clone();
    if drawing.erase(at, ERASER_RADIUS) {
        sketch.inked = Rc::new(Inked::new(drawing));
        sketch.erased = true;
        sketch.selected = None;
    }
}

/// The box a drawing is shown in: its own size, shrunk to fit the column without changing shape.
fn frame(drawing: &Drawing, cx: &App) -> Div {
    div().relative().w_full().max_w(px(drawing.width * zoom(cx))).aspect_ratio(drawing.width / drawing.height.max(1.))
}

/// Paints the pictures and strokes of `inked` and the stroke in progress, with a frame and a corner
/// handle on the selected picture; with an `outliner`, also takes the
/// pointer: presses, drags and releases on the canvas draw, and a resize follows the pointer
/// anywhere in the window until the button is released.
///
/// On a whiteboard (`board`, with whether the hand is chosen) the canvas follows the board's view
/// over a dot grid that fills the board, so all of it is drawable; the canvas grows on release to
/// hold what was drawn. The middle
/// button, or the left one with the hand, pans; the wheel pans, and zooms with the secondary key.
fn paint(
    pictures: Rc<Pictures>, inked: Rc<Inked>, outliner: Option<WeakEntity<Outliner>>, current: Vec<Shape>, palette: Palette,
    scale_out: Option<Rc<Cell<f32>>>, board: Option<(Rc<Cell<View>>, bool)>,
) -> impl IntoElement {
    let (width, height) = (inked.drawing.width, inked.drawing.height);
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, cx| {
            // A Canvas Point p Is Painted at origin + offset + p * scale.
            let (offset, scale) = match &board {
                Some((view, _)) => {
                    let mut shown = view.get();
                    let size = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
                    let resized = shown.size != size;
                    shown.size = size;
                    if !shown.fitted || (resized && !shown.touched) {
                        shown.fit(extent(&inked));
                        // The Toolbar Shows the Zoom the Fit Chose.
                        if let Some(outliner) = outliner.clone() {
                            cx.defer(move |cx| {
                                outliner.update(cx, |_, cx| cx.notify()).ok();
                            });
                        }
                    }
                    view.set(shown);
                    (shown.offset, shown.zoom)
                }
                None => ((0., 0.), bounds.size.width.as_f32() / width.max(1.)),
            };
            if let Some(out) = &scale_out {
                out.set(scale);
            }
            let origin = bounds.origin;
            let to_window = move |x: f32, y: f32| point(origin.x + px(offset.0 + x * scale), origin.y + px(offset.1 + y * scale));
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                if board.is_some() {
                    paint_grid(window, bounds, offset, scale, palette.rule);
                }
                let rect = |picture: &Picture| {
                    Bounds::from_corners(to_window(picture.x, picture.y), to_window(picture.x + picture.width, picture.y + picture.height))
                };
                let paint_shape = |window: &mut Window, (points, colour, alpha): &Shape| {
                    let mut path = PathBuilder::fill().with_style(PathStyle::Fill(FillOptions { fill_rule: FillRule::NonZero }));
                    let mut corners = points.iter().map(|&(x, y)| to_window(x, y));
                    let Some(first) = corners.next() else { return };
                    path.move_to(first);
                    for corner in corners {
                        path.line_to(corner);
                    }
                    path.close();
                    if let Ok(path) = path.build() {
                        window.paint_path(path, colour_of(*colour, &palette).opacity(*alpha));
                    }
                };
                // Items Paint Bottom First, So Each Covers the Ones Below It.
                for (index, (item, shape)) in inked.drawing.items.iter().zip(&inked.shapes).enumerate() {
                    match (item, shape) {
                        (Item::Picture(picture), _) => match pictures.images.get(index).cloned().flatten() {
                            Some(image) => {
                                window.paint_image(bounds, rect(picture), Corners::default(), image, 0, false).ok();
                            }
                            None => window.paint_quad(fill(rect(picture), palette.plate)),
                        },
                        (Item::Stroke(_), Some(shape)) => paint_shape(window, shape),
                        (Item::Stroke(_), None) => {}
                    }
                }
                for shape in &current {
                    paint_shape(window, shape);
                }
                if let Some(item) = pictures.selected.and_then(|index| inked.drawing.items.get(index)) {
                    let (left, top, right, bottom) = item.bounds();
                    let mut frame = Bounds::from_corners(to_window(left, top), to_window(right, bottom));
                    // A Stroke's Frame Stands Off the Line, So It Shows Beside It.
                    if matches!(item, Item::Stroke(_)) {
                        frame = frame.dilate(px(STROKE_FRAME));
                    }
                    window.paint_quad(gpui_kit::outline(frame, palette.accent, BorderStyle::Solid));
                    // Only a Picture Resizes, From Its Corner.
                    if matches!(item, Item::Picture(_)) {
                        let handle = px(10.);
                        let corner = frame.bottom_right();
                        let grip = Bounds::new(point(corner.x - handle / 2., corner.y - handle / 2.), size(handle, handle));
                        window.paint_quad(fill(grip, palette.accent).corner_radii(px(2.)));
                    }
                }
            });
            let Some(outliner) = outliner else { return };
            let hand = board.as_ref().is_some_and(|(_, hand)| *hand);
            let cursor = match (hand, pictures.selecting) {
                (true, _) => CursorStyle::OpenHand,
                (_, true) => CursorStyle::Arrow,
                _ => CursorStyle::Crosshair,
            };
            window.set_cursor_style(cursor, &hitbox);
            let on_board = board.is_some();
            // Window Positions Become Canvas Pixels, Kept Inside the Canvas Unless on a Whiteboard.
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
                    let mut moved = view.get();
                    moved.pan = Some((event.position, moved.offset));
                    view.set(moved);
                } else if event.button == MouseButton::Left {
                    cx.stop_propagation();
                    press.update(cx, |this, cx| this.sketch_press(at(event.position), cx)).ok();
                } else if event.button == MouseButton::Right {
                    // The Click Selects What It Is On, Then Bubbles On to Open Its Menu.
                    press.update(cx, |this, cx| this.sketch_select_at(at(event.position), cx)).ok();
                }
            });
            let drag = outliner.clone();
            let drag_view = view.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                if let Some(view) = &drag_view
                    && let Some((start, from)) = view.get().pan
                {
                    let mut moved = view.get();
                    moved.offset = (from.0 + (event.position.x - start.x).as_f32(), from.1 + (event.position.y - start.y).as_f32());
                    view.set(moved);
                    window.refresh();
                } else if event.pressed_button == Some(MouseButton::Left) {
                    drag.update(cx, |this, cx| this.sketch_drag(at(event.position), event.position.y, cx)).ok();
                }
            });
            let release = outliner.clone();
            let release_view = view.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                if let Some(view) = &release_view
                    && view.get().pan.is_some()
                {
                    let mut moved = view.get();
                    moved.pan = None;
                    view.set(moved);
                } else if event.button == MouseButton::Left {
                    release.update(cx, |this, cx| this.sketch_release(cx)).ok();
                }
            });
            let Some(view) = view else { return };
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                    return;
                }
                cx.stop_propagation();
                let delta = event.delta.pixel_delta(px(20.));
                let mut moved = view.get();
                moved.touched = true;
                if event.modifiers.secondary(cx) {
                    let factor = 1.002_f32.powf(delta.y.as_f32());
                    moved.zoom_at(factor, ((event.position.x - origin.x).as_f32(), (event.position.y - origin.y).as_f32()));
                } else {
                    moved.offset = (moved.offset.0 + delta.x.as_f32(), moved.offset.1 + delta.y.as_f32());
                }
                view.set(moved);
                // The Toolbar Shows the Zoom.
                outliner.update(cx, |_, cx| cx.notify()).ok();
            });
        },
    )
    .absolute()
    .size_full()
}

/// The left, top, right and bottom of the strokes and pictures of `inked`, or of its canvas when it
/// has none.
fn extent(inked: &Inked) -> (f32, f32, f32, f32) {
    let mut points = inked.drawing.items.iter().map(Item::bounds).flat_map(|(left, top, right, bottom)| [(left, top), (right, bottom)]);
    let Some((x, y)) = points.next() else { return (0., 0., inked.drawing.width, inked.drawing.height) };
    points.fold((x, y, x, y), |(left, top, right, bottom), (x, y)| (left.min(x), top.min(y), right.max(x), bottom.max(y)))
}

/// Paints the whiteboard's dot grid over `bounds` for the view `offset` and `zoom`, leaving out
/// dots while they would crowd.
fn paint_grid(window: &mut Window, bounds: Bounds<Pixels>, offset: (f32, f32), zoom: f32, colour: Hsla) {
    let mut step = GRID_STEP * zoom;
    while step < GRID_MIN_GAP {
        step *= 2.;
    }
    let (width, height) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
    let (first_x, first_y) = (offset.0.rem_euclid(step), offset.1.rem_euclid(step));
    let dot = px(2.);
    let mut y = first_y;
    while y < height {
        let mut x = first_x;
        while x < width {
            let at = point(bounds.origin.x + px(x) - dot / 2., bounds.origin.y + px(y) - dot / 2.);
            window.paint_quad(fill(Bounds::new(at, size(dot, dot)), colour).corner_radii(dot / 2.));
            x += step;
        }
        y += step;
    }
}

/// A picture's size in pixels, read from its header without decoding it.
fn picture_size(bytes: &[u8]) -> Option<(f32, f32)> {
    let (width, height) = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()?;
    (width > 0 && height > 0).then_some((width as f32, height as f32))
}

/// A picture decoded for painting, no larger than `PICTURE_SIDE` on its longest side.
fn decode_picture(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let mut decoded = image::load_from_memory(bytes).ok()?;
    if decoded.width().max(decoded.height()) > PICTURE_SIDE {
        decoded = decoded.resize(PICTURE_SIDE, PICTURE_SIDE, image::imageops::FilterType::Triangle);
    }
    let mut pixels = decoded.into_rgba8();
    // GPUI Draws Straight BGRA.
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
}

/// A colour as 8-bit RGB.
fn rgb(colour: Hsla) -> [u8; 3] {
    let rgba = Rgba::from(colour);
    [rgba.r, rgba.g, rgba.b].map(|channel| (channel.clamp(0., 1.) * 255.).round() as u8)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn colours_follow_the_theme() {
        let (light, dark) = (Palette::light(), Palette::dark());
        assert_eq!(colour_of(Colour::Ink, &light), light.ink);
        assert_eq!(colour_of(Colour::Ink, &dark), dark.ink);
        assert!(colour_of(Colour::Blue, &dark).l > colour_of(Colour::Blue, &light).l);
        assert_eq!(rgb(hsla(0., 0., 1., 1.)), [255, 255, 255]);
    }

    #[::core::prelude::v1::test]
    fn drawings_at_rest_are_outlined_once_per_text() {
        let inks = Inks::default();
        let body = "size 300 100\npen ink 2 1,1 50,50";
        let first = inks.get(body);
        assert!(Rc::ptr_eq(&first, &inks.get(body)));
        assert_eq!(first.shapes.len(), 1);
        assert_eq!(first.drawing.width, 300.);
    }

    #[::core::prelude::v1::test]
    fn whiteboards_fit_and_zoom_around_the_pointer() {
        let mut view = View::new();
        view.size = (1000., 600.);
        view.fit((100., 50., 500., 250.));
        assert!(view.fitted);
        assert_eq!(view.zoom, 1., "a fit never magnifies");
        assert_eq!(view.offset, (500. - 200. - 100., 300. - 100. - 50.), "the strokes sit in the middle");
        view.fit((0., 0., 2000., 400.));
        assert!((view.zoom - 880. / 2000.).abs() < 1e-3, "{}", view.zoom);
        // The Canvas Point Under the Pointer Stays Under It.
        let at = (300., 200.);
        let before = ((at.0 - view.offset.0) / view.zoom, (at.1 - view.offset.1) / view.zoom);
        view.zoom_at(2., at);
        let after = ((at.0 - view.offset.0) / view.zoom, (at.1 - view.offset.1) / view.zoom);
        assert!((before.0 - after.0).abs() < 1e-3 && (before.1 - after.1).abs() < 1e-3);
        view.zoom_at(1000., at);
        assert_eq!(view.zoom, BOARD_ZOOM.1);
    }
}
