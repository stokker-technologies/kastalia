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
// Shift keeping it even. The select tool picks a picture, a stroke or a shape to move, colour,
// delete or restack, and resizes a picture or a shape from its handles: Page Up and Page Down bring it forward or send it backward, Home and End bring it to
// the front or send it to the back, and its right-click menu offers the same. Each finished
// stroke, erase gesture, move, restack or resize is one `EditBlock`,
// so it enters the undo history and reaches SQLite like typing does, and nothing runs on the edit
// path while the pen moves except adding a point to the stroke in progress.
//
// The same tools annotate an image (see `annotate`): the sketch then carries the image it draws over,
// which is always on the board, keeps its own size and is never part of what the tools select, erase
// or store. Its colours are the fixed ones exports use, since the image does not follow the theme;
// beside the image, on the app's own ground, black ink follows the theme so it can be read.
//
// The text tool puts a text box where it is clicked and types into it in place, in a field over the
// canvas with the box's font, size and wrapping. Escape or a click elsewhere ends it, as one edit;
// a double click with the select tool types in a box again. `kastalia-ink` breaks the lines, so the
// text the app paints with its own text system matches the outlines exports fill.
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
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

// Third Party Imports
use gpui_kit::component::input::{self, InputEvent, Textarea, TextareaState, WrappingIndent};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Caret, Outliner, key};
use crate::board::{self, View};
use crate::clipboard::{self, Copy};
use crate::components::{HoverTools, ToolButton, h_stack, icon, v_stack};
use crate::figure::{align_menu, figure_menu, justify, over};
use crate::page::{EDITOR_INSET_X, EDITOR_INSET_Y};
use crate::theme::{Palette, SANS, ui, zoom};
use kastalia_domain::NodeId;
use kastalia_domain::edits::EditBlock;
use kastalia_domain::markup::fence;
use kastalia_ink::{Arrange, Colour, Drawing, Item, LANGUAGE, Picture, Point as Sample, Shape, ShapeKind, Stroke, TextBox, Tool};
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

/// How many pictures stay decoded for painting.
const PICTURE_LIMIT: usize = 64;

/// The longest side a picture is decoded at; larger ones are scaled down for the screen.
const PICTURE_SIDE: u32 = 2048;

/// How much of the board or canvas a pasted picture may take, and the smallest a resize leaves it.
const PICTURE_ROOM: f32 = 0.6;
const PICTURE_MIN: f32 = 16.;

/// The shortest drag that draws a shape, in logical pixels; a shorter one is a click.
const SHAPE_MIN: f32 = 4.;

/// How close to a selected item's handle a press resizes it, in logical pixels.
const HANDLE_REACH: f32 = 12.;

/// The sizes the Text Size menu offers, in a tool's logical pixels.
const TEXT_SIZES: [(&str, f32); 3] = [("Small", 14.), ("Medium", 20.), ("Large", 32.)];

/// The width of a new text box, and the narrowest one a drag of its handle leaves, in text sizes.
const TEXT_WIDTH: f32 = 14.;
const TEXT_MIN_WIDTH: f32 = 2.;

/// How far before its right edge a gpui-kit text field wraps, in logical pixels.
const FIELD_WRAP_MARGIN: f32 = 10.;

/// How close to a stroke a press of the select tool picks it, in logical pixels.
const STROKE_REACH: f32 = 6.;

/// What starts the cache key of an image's annotations.
const ANNOTATIONS: &str = "annotations\n";

/// How far the frame of a selected stroke or text box stands off it, in logical pixels.
const STROKE_FRAME: f32 = 4.;

/* === Macros === */

/* === Type Aliases === */

/// The closed polygons of an item in canvas pixels, filled together, with their colour and opacity.
type Contours = (Vec<Vec<(f32, f32)>>, Colour, f32);

/* === Structs === */

/// A drawing ready to paint: how each of its items looks.
#[derive(Debug)]
pub struct Inked {
    pub drawing: Drawing,
    looks: Vec<Look>,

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

/// The image a sketch annotates: its blob and its size in pixels, which is the canvas's size.
#[derive(Clone, Debug, PartialEq)]
pub struct Backdrop {
    pub hash: String,
    pub size: (f32, f32),
}

/// The decoded pictures of a drawing, one per item (none for strokes), and the item selected.
#[derive(Default)]
struct Pictures {
    images: Vec<Option<Arc<RenderImage>>>,
    selected: Option<usize>,

    /// The text box being typed in, which its field shows instead.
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

/// An item being moved, or resized by one of its handles: where the press was and the item then.
struct Moving {
    index: usize,
    start: Sample,
    original: Item,
    handle: Option<usize>,
    moved: bool,
}

/// The drawing open for drawing, its tools and the gesture in progress.
pub struct Sketch {
    pub block: NodeId,
    pub brush: Brush,
    pub colour: Colour,
    inked: Rc<Inked>,

    /// The stroke or shape being drawn, until the button is released.
    pending: Option<Item>,

    /// Whether the pending line or arrow is drawn point by point: it outlasts the button, its end
    /// follows the pointer and each click adds a point.
    placing: bool,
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

    /// The image the strokes annotate; none for a drawing block.
    pub image: Option<Backdrop>,

    /// The size of new text, in a tool's logical pixels.
    text_size: f32,

    /// The text box being typed in.
    typing: Option<Typing>,
}

/// A text box being typed in: where it is in the drawing, nowhere while it is new, and the box as it
/// will be stored, its text aside, which the field holds.
struct Typing {
    index: Option<usize>,
    text: TextBox,
}

/* === Enums === */

/// How an item is painted: a picture from its image, a stroke or shape as filled polygons, and a
/// text box as its lines.
#[derive(Clone, Debug)]
enum Look {
    Picture,
    Filled(Contours),
    Lines(Vec<SharedString>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Brush {
    Pen,
    Highlighter,
    Shape(ShapeKind),
    Text,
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
        let looks = drawing.items.iter().map(Look::of).collect();
        Self { drawing, looks, unread }
    }

    /// The same drawing with the item at `index` replaced, so a drag prepares only what it changes.
    fn with_item(&self, index: usize, item: Item) -> Self {
        let (mut drawing, mut looks) = (self.drawing.clone(), self.looks.clone());
        looks[index] = Look::of(&item);
        drawing.items[index] = item;
        Self { drawing, looks, unread: Vec::new() }
    }
}

impl Look {
    fn of(item: &Item) -> Self {
        match item {
            Item::Text(text) => Self::Lines(text.lines().into_iter().map(SharedString::from).collect()),
            item => item.contours().map_or(Self::Picture, Self::Filled),
        }
    }
}

impl Sketch {
    /// `drawing` of `block` opened with `brush` and `colour`, over `image` when it annotates one.
    pub(crate) fn new(block: NodeId, drawing: Drawing, brush: Brush, colour: Colour, image: Option<Backdrop>) -> Self {
        Self {
            block,
            brush,
            colour,
            inked: Rc::new(Inked::new(drawing)),
            pending: None,
            placing: false,
            erased: false,
            selected: None,
            moving: None,
            resize: None,
            scale: Rc::new(Cell::new(1.)),
            board: None,
            image,
            text_size: TEXT_SIZES[1].1,
            typing: None,
        }
    }

    /// How many canvas pixels a tool's logical pixel covers.
    fn unit(&self) -> f32 {
        if self.image.is_some() { self.inked.drawing.unit() } else { 1. }
    }

    /// Whether two canvas points are too close for a drag between them to draw a shape.
    fn near(&self, from: (f32, f32), to: (f32, f32)) -> bool {
        (to.0 - from.0).hypot(to.1 - from.1) * self.scale.get() < SHAPE_MIN
    }

    /// The line or arrow being drawn point by point.
    fn placed(&mut self) -> Option<&mut Shape> {
        match &mut self.pending {
            Some(Item::Shape(shape)) if self.placing => Some(shape),
            _ => None,
        }
    }

    /// The canvas rectangle Fit shows: an annotated image with the notes beside it, else what is drawn.
    fn extent(&self) -> (f32, f32, f32, f32) {
        extent(&self.inked, self.image.is_some())
    }
}

impl Inks {
    /// The annotations written as `body`, outlined; `None` when they do not give the image's size.
    pub fn annotations(&self, body: &str) -> Option<Rc<Inked>> {
        // Kept Apart From Drawings, Whose Canvas Size Is Bounded.
        let key = format!("{ANNOTATIONS}{body}");
        if let Some(found) = self.inked.borrow().get(&key) {
            return Some(found.clone());
        }
        let made = Rc::new(Inked::new(Drawing::overlay(body)?));
        let mut inked = self.inked.borrow_mut();
        if inked.len() >= CACHE_LIMIT {
            inked.clear();
        }
        inked.insert(key, made.clone());
        Some(made)
    }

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
    /// The tools of an open drawing in toolbar order: those that draw, then those that change what
    /// is drawn. Pan is on the board only.
    const DRAWING: [Self; 7] = [
        Self::Pen,
        Self::Highlighter,
        Self::Shape(ShapeKind::Rectangle),
        Self::Shape(ShapeKind::Ellipse),
        Self::Shape(ShapeKind::Line),
        Self::Shape(ShapeKind::Arrow),
        Self::Text,
    ];
    const CHANGING: [Self; 2] = [Self::Eraser, Self::Select];

    /// Whether the tool draws in the chosen colour.
    fn draws(self) -> bool {
        Self::DRAWING.contains(&self)
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Pen => "pen",
            Self::Highlighter => "highlighter",
            Self::Shape(ShapeKind::Rectangle) => "square",
            Self::Shape(ShapeKind::Ellipse) => "circle",
            Self::Shape(ShapeKind::Line) => "slash",
            Self::Shape(ShapeKind::Arrow) => "move-up-right",
            Self::Text => "type",
            Self::Eraser => "eraser",
            Self::Hand => "hand",
            Self::Select => "mouse-pointer-2",
        }
    }

    /// What the tool's button says under the pointer: its name, and what it does beyond a drag.
    fn tooltip(self) -> String {
        match self {
            Self::Shape(kind) if kind.bends() => format!("{} (Click Point by Point for a Curve, Enter Ends It)", kind.title()),
            brush => brush.title().to_owned(),
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Pen => "Pen",
            Self::Highlighter => "Highlighter",
            Self::Shape(kind) => kind.title(),
            Self::Text => "Text",
            Self::Eraser => "Eraser",
            Self::Hand => "Pan",
            Self::Select => "Select",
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
        let (brush, colour) = self.sketch.as_ref().map_or((Brush::Pen, Colour::Ink), |sketch| (sketch.brush, sketch.colour));
        self.sketch = Some(Sketch::new(block, Drawing::parse(&body), brush, colour, None));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Closes the whiteboard when the open drawing is on one, otherwise the open drawing; false when
    /// none is open. Annotations have no place but the board, so they close with it.
    pub(crate) fn stop_sketch(&mut self, cx: &mut Context<Self>) -> bool {
        self.store_typing(cx);
        if let Some(sketch) = self.sketch.as_mut().filter(|sketch| sketch.board.is_some() && sketch.image.is_none()) {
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

    /// Zooms the whiteboard by `factor` around its middle, or fits the canvas to it with `None`.
    pub(crate) fn zoom_board(&mut self, factor: Option<f32>, cx: &mut Context<Self>) {
        let Some(sketch) = &self.sketch else { return };
        let Some(board) = &sketch.board else { return };
        let mut view = board.get();
        view.step(factor, sketch.extent());
        board.set(view);
        cx.notify();
    }

    /// Reads the open drawing again from its block, after undo or redo changed it.
    pub(crate) fn reload_sketch(&mut self) {
        let Some(sketch) = &self.sketch else { return };
        let stored = match &sketch.image {
            Some(image) => self.annotations_on(sketch.block, image),
            None => self.drawing_body(sketch.block).map(|body| Drawing::parse(&body)),
        };
        match stored {
            Some(drawing) => {
                if let Some(sketch) = &mut self.sketch {
                    sketch.inked = Rc::new(Inked::new(drawing));
                    sketch.selected = sketch.selected.filter(|&index| index < sketch.inked.drawing.items.len());
                    sketch.moving = None;
                    sketch.typing = None;
                    sketch.pending = None;
                    sketch.placing = false;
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
            if let Some(shape) = self.sketch.as_mut().and_then(Sketch::placed) {
                shape.through.push(shape.to);
            }
        } else if !self.type_at(at, clicks, window, cx) {
            self.sketch_press(at, cx);
        }
    }

    /// Whether a line or arrow is being drawn point by point.
    pub(crate) fn placing(&self) -> bool {
        self.sketch.as_ref().is_some_and(|sketch| sketch.placing)
    }

    /// Ends the line or arrow being drawn point by point and stores it as one edit: as it is shown, up
    /// to the pointer, or with `shown` false only up to the last point clicked, for a pointer that left
    /// to press a button. One left without a second point is dropped. False when none is being drawn.
    pub(crate) fn finish_points(&mut self, shown: bool, cx: &mut Context<Self>) -> bool {
        let Some(sketch) = self.sketch.as_mut().filter(|sketch| sketch.placing) else { return false };
        sketch.placing = false;
        cx.notify();
        let Some(Item::Shape(mut shape)) = sketch.pending.take() else { return true };
        // A Pointer Still on the Last Point Ends the Shape There, Not Beside It.
        if !shown || sketch.near(shape.anchor(), shape.to) {
            let Some(last) = shape.through.pop() else { return true };
            shape.to = last;
        }
        let mut drawing = sketch.inked.drawing.clone();
        drawing.items.push(Item::Shape(shape));
        self.store_sketch(drawing, cx);
        true
    }

    /// Takes back the last point of the line or arrow being drawn point by point, and drops it with
    /// its first point.
    pub(crate) fn remove_point(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(shape) = self.sketch.as_mut().and_then(Sketch::placed) else { return false };
        if shape.through.pop().is_none() {
            return self.drop_points(cx);
        }
        cx.notify();
        true
    }

    /// Drops the line or arrow being drawn point by point; false when none is.
    pub(crate) fn drop_points(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(sketch) = self.sketch.as_mut().filter(|sketch| sketch.placing) else { return false };
        sketch.placing = false;
        sketch.pending = None;
        cx.notify();
        true
    }

    pub(crate) fn sketch_press(&mut self, at: Sample, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.sketch else { return };
        match sketch.brush {
            Brush::Eraser => erase(sketch, at),
            // A Click With the Text Tool Opens a Field Instead; See `type_at`.
            Brush::Hand | Brush::Text => {}
            Brush::Select => {
                let drawing = &sketch.inked.drawing;
                let scale = sketch.scale.get().max(0.01);
                let reach = HANDLE_REACH / scale;
                let grabbed = sketch.selected.and_then(|index| {
                    let near = |&(x, y): &(f32, f32)| (at.x - x).abs() <= reach && (at.y - y).abs() <= reach;
                    Some((index, handles(drawing.items.get(index)?).iter().position(near)?))
                });
                let (index, handle) = match grabbed {
                    Some((index, handle)) => (Some(index), Some(handle)),
                    None => (drawing.item_at(at.x, at.y, STROKE_REACH / scale), None),
                };
                sketch.selected = index;
                sketch.moving = index.map(|index| Moving {
                    index,
                    start: at,
                    original: drawing.items[index].clone(),
                    handle,
                    moved: false,
                });
            }
            Brush::Shape(kind) => {
                sketch.selected = None;
                sketch.pending = Some(Item::Shape(Shape {
                    kind,
                    colour: sketch.colour,
                    width: PEN_WIDTH * sketch.unit(),
                    from: (at.x, at.y),
                    through: Vec::new(),
                    to: (at.x, at.y),
                }));
            }
            brush => {
                let (tool, width) = match brush {
                    Brush::Highlighter => (Tool::Highlighter, HIGHLIGHTER_WIDTH),
                    _ => (Tool::Pen, PEN_WIDTH),
                };
                sketch.pending = Some(Item::Stroke(Stroke {
                    tool,
                    colour: sketch.colour,
                    width: width * sketch.unit(),
                    points: vec![at],
                }));
            }
        }
        cx.notify();
    }

    /// Follows the pointer to `at`, `y` down the window; `even` is whether Shift keeps a shape being
    /// drawn even: a square, a circle, or a line at a step of 45 degrees.
    pub(crate) fn sketch_drag(&mut self, at: Sample, y: Pixels, even: bool, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.sketch else { return };
        let unit = sketch.unit();
        if let Some((start, height)) = sketch.resize {
            let mut drawing = sketch.inked.drawing.clone();
            drawing.set_height((height + (y - start).as_f32() / sketch.scale.get().max(0.01)).round());
            sketch.inked = Rc::new(Inked {
                drawing,
                looks: sketch.inked.looks.clone(),
                unread: Vec::new(),
            });
            cx.notify();
            return;
        }
        if let Some(moving) = &mut sketch.moving {
            let (dx, dy) = (at.x - moving.start.x, at.y - moving.start.y);
            let mut item = moving.original.clone();
            match (&mut item, moving.handle) {
                (Item::Shape(shape), Some(handle)) => *shape = shape.drag_handle(handle, (at.x, at.y)),
                (Item::Text(text), Some(_)) => text.width = (at.x - text.x).max(text.size * TEXT_MIN_WIDTH),
                // Resizing From the Corner Keeps the Picture's Shape.
                (Item::Picture(picture), Some(_)) => {
                    let width = (picture.width + dx.max(dy * picture.width / picture.height)).max(PICTURE_MIN);
                    picture.height *= width / picture.width;
                    picture.width = width;
                }
                (item, _) => item.translate(dx, dy),
            }
            moving.moved = true;
            let inked = sketch.inked.with_item(moving.index, item);
            sketch.inked = Rc::new(inked);
            cx.notify();
            return;
        }
        if sketch.brush == Brush::Eraser {
            erase(sketch, at);
            cx.notify();
            return;
        }
        let stroke = match &mut sketch.pending {
            Some(Item::Stroke(stroke)) => stroke,
            Some(Item::Shape(shape)) => {
                let to = (at.x, at.y);
                shape.to = if even { shape.kind.constrain(shape.anchor(), to) } else { to };
                return cx.notify();
            }
            _ => return,
        };
        let Some(last) = stroke.points.last().copied() else { return };
        let step = ((at.x - last.x).powi(2) + (at.y - last.y).powi(2)).sqrt() / unit;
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

    /// Ends the gesture in progress and stores what it changed as one edit. A click with the line or
    /// arrow tool starts drawing one point by point instead, which `finish_points` ends.
    pub(crate) fn sketch_release(&mut self, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.sketch else { return };
        let moved = sketch.moving.take().is_some_and(|moving| moving.moved);
        let mut changed = std::mem::take(&mut sketch.erased) || sketch.resize.take().is_some() || moved;
        let mut drawing = sketch.inked.drawing.clone();
        let clicked = match &sketch.pending {
            Some(Item::Shape(shape)) if sketch.near(shape.from, shape.to) => Some(shape.kind),
            _ => None,
        };
        sketch.placing |= clicked.is_some_and(ShapeKind::bends);
        // A Click With Another Shape Tool Draws Nothing.
        if !sketch.placing
            && let Some(item) = sketch.pending.take().filter(|_| clicked.is_none())
        {
            drawing.items.push(item);
            changed = true;
        }
        cx.notify();
        if changed {
            self.store_sketch(drawing, cx);
        }
    }

    /// Stores `drawing` as the open drawing's block, as one edit. On a whiteboard the canvas first
    /// grows to hold everything on it, and the view shifts with it so nothing moves on screen; an
    /// annotated image keeps its size.
    fn store_sketch(&mut self, mut drawing: Drawing, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.sketch else { return };
        if let Some(board) = sketch.board.as_ref().filter(|_| sketch.image.is_none()) {
            let shift = drawing.grow_to_fit(BOARD_MARGIN);
            let mut view = board.get();
            view.offset = (view.offset.0 - shift.0 * view.zoom, view.offset.1 - shift.1 * view.zoom);
            board.set(view);
        }
        let block = sketch.block;
        sketch.inked = Rc::new(Inked::new(drawing));
        let inked = sketch.inked.clone();
        let content = match sketch.image.clone() {
            Some(image) => self.annotated_text(block, &image.hash, &inked.drawing),
            None => Some(inked.drawing.fence()),
        };
        let Some(content) = content else { return };
        let result = self.workspace.apply(EditBlock { block, content });
        self.report(result);
        cx.notify();
    }

    /// Places the picture `bytes` on the open drawing, in the middle of what is shown, no larger
    /// than its own size or most of the view, and selects it. The bytes go to the blob store first,
    /// so the edit that places the picture only names them.
    pub(crate) fn place_picture(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        if self.sketch.is_none() {
            return;
        }
        let stored = store_picture(self.workspace.blobs(), bytes);
        self.place_stored_picture(stored, cx);
    }

    fn place_stored_picture(&mut self, stored: Result<(String, (f32, f32)), String>, cx: &mut Context<Self>) {
        self.finish_points(false, cx);
        let Some(sketch) = &self.sketch else { return };
        let (hash, (width, height)) = match stored {
            Ok(stored) => stored,
            Err(error) => {
                self.status = Some(error.into());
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
        // Annotations Hold What Is Drawn on the Image, Not More Images.
        if self.sketch.as_ref().is_some_and(|sketch| sketch.image.is_some()) {
            return false;
        }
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
            let Ok((session, blobs)) = this.update(cx, |this, _| (this.workspace.session(), this.workspace.blob_store())) else { return };
            let read = move |path: PathBuf| match std::fs::read(&path) {
                Ok(bytes) => store_picture(blobs.as_ref(), &bytes),
                Err(error) => Err(format!("Cannot read {}: {error}", path.display())),
            };
            let stored = cx.background_spawn(async move { paths.into_iter().map(read).collect::<Vec<_>>() }).await;
            this.update(cx, |this, cx| {
                if session.belongs_to(&this.workspace) {
                    stored.into_iter().for_each(|picture| this.place_stored_picture(picture, cx));
                }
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

    /// Chooses `colour` for what is drawn next. With the select tool it colours the selected stroke or
    /// shape instead, as one edit; with the eraser or the hand it goes back to the pen.
    pub(crate) fn choose_colour(&mut self, colour: Colour, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.sketch else { return };
        sketch.colour = colour;
        // The Text Being Typed Takes the Colour and Is Stored With It.
        if let Some(typing) = &mut sketch.typing {
            typing.text.colour = colour;
            return cx.notify();
        }
        if let Some(shape) = sketch.placed() {
            shape.colour = colour;
            return cx.notify();
        }
        let mut drawing = sketch.inked.drawing.clone();
        let current = match sketch.selected.filter(|_| sketch.brush == Brush::Select).and_then(|index| drawing.items.get_mut(index)) {
            Some(Item::Stroke(stroke)) => Some(&mut stroke.colour),
            Some(Item::Shape(shape)) => Some(&mut shape.colour),
            Some(Item::Text(text)) => Some(&mut text.colour),
            _ => None,
        };
        match current {
            Some(current) if *current != colour => {
                *current = colour;
                return self.store_sketch(drawing, cx);
            }
            Some(_) => {}
            None if !sketch.brush.draws() => sketch.brush = Brush::Pen,
            None => {}
        }
        cx.notify();
    }

    /// Sets the size of new text to `size`, in a tool's logical pixels, and of the selected text box,
    /// as one edit.
    pub(crate) fn choose_text_size(&mut self, size: f32, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.sketch else { return };
        sketch.text_size = size;
        let size = size * sketch.unit();
        let mut drawing = sketch.inked.drawing.clone();
        if let Some(Item::Text(text)) = sketch.selected.and_then(|index| drawing.items.get_mut(index))
            && text.size != size
        {
            // The Box Keeps Its Shape, So Its Lines Break Where They Did.
            text.width *= size / text.size;
            text.size = size;
            return self.store_sketch(drawing, cx);
        }
        cx.notify();
    }

    /// The field text boxes are typed in: Enter writes a new line.
    pub(crate) fn text_box_field(window: &mut Window, cx: &mut Context<Self>) -> Entity<TextareaState> {
        cx.new(|cx| {
            let mut field = TextareaState::new(window, cx).auto_grow(1, 400);
            // `TextBox::lines` Does Not Indent the Rest of a Wrapped Line Like Its Start.
            field.set_wrapping_indent(WrappingIndent::None, window, cx);
            field
        })
    }

    /// Takes a press at `at` that has to do with text: ends typing, or with the text tool, or on a
    /// double click with the select tool, types in the text box there or in a new one. False leaves
    /// the press to `sketch_press`.
    pub(crate) fn type_at(&mut self, at: Sample, clicks: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.stop_typing(window, cx) {
            return true;
        }
        let Some(sketch) = &mut self.sketch else { return false };
        let drawing = &sketch.inked.drawing;
        let reach = STROKE_REACH / sketch.scale.get().max(0.01);
        let found = drawing.item_at(at.x, at.y, reach).and_then(|index| match &drawing.items[index] {
            Item::Text(text) => Some((index, text.clone())),
            _ => None,
        });
        let typing = match (sketch.brush, found) {
            (Brush::Text, Some((index, text))) => Typing { index: Some(index), text },
            (Brush::Select, Some((index, text))) if clicks == 2 => Typing { index: Some(index), text },
            (Brush::Text, None) => {
                let size = sketch.text_size * sketch.unit();
                // Off the Whiteboard the Canvas Ends: the Box Starts Inside It.
                let bounded = sketch.board.is_none();
                let width = if bounded { (size * TEXT_WIDTH).min(drawing.width) } else { size * TEXT_WIDTH };
                let x = if bounded { at.x.min(drawing.width - width) } else { at.x };
                // The First Line Is Centred on the Pointer.
                let line = size * TextBox::LINE_HEIGHT;
                let y = at.y - line / 2.;
                let y = if bounded { y.min(drawing.height - line).max(0.) } else { y };
                let text = TextBox {
                    colour: sketch.colour,
                    size,
                    x,
                    y,
                    width,
                    text: String::new(),
                };
                Typing { index: None, text }
            }
            _ => return false,
        };
        let value = typing.text.text.replace('\t', TextBox::TAB);
        sketch.moving = None;
        sketch.selected = None;
        sketch.typing = Some(typing);
        let field = self.text_box.clone();
        field.update(cx, |field, cx| field.set_value(value, window, cx));
        // The Press Itself Would Take the Focus Back.
        window.defer(cx, move |window, cx| field.update(cx, |field, cx| field.focus(window, cx)));
        cx.notify();
        true
    }

    /// Stores the text box being typed in, or the line or arrow being drawn point by point, and gives
    /// the keys back to the drawing; false when there is neither.
    pub(crate) fn stop_typing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let stored = self.store_typing(cx);
        if stored {
            window.focus(&self.focus, cx);
        }
        stored
    }

    /// Stores the text box being typed in as one edit, selected and ready to move, colour or size; one
    /// left empty is removed. A line or arrow being drawn point by point is stored up to its last point.
    /// False when there is neither.
    pub(crate) fn store_typing(&mut self, cx: &mut Context<Self>) -> bool {
        if self.finish_points(false, cx) {
            return true;
        }
        let value = self.text_box.read(cx).value().trim_end().to_owned();
        let Some(sketch) = &mut self.sketch else { return false };
        let Some(Typing { index, mut text }) = sketch.typing.take() else { return false };
        cx.notify();
        let mut drawing = sketch.inked.drawing.clone();
        let index = index.filter(|&index| index < drawing.items.len());
        if value.trim().is_empty() {
            if let Some(index) = index {
                drawing.items.remove(index);
                self.store_sketch(drawing, cx);
            }
            return true;
        }
        if text.text.replace('\t', TextBox::TAB) != value {
            text.text = value;
        }
        // A Drawing in the Page Grows Down to Hold Its Text; the Whiteboard Grows by Itself.
        if sketch.board.is_none() {
            drawing.set_height(drawing.height.max((text.y + text.height()).ceil()));
        }
        let text = Item::Text(text);
        let changed = index.is_none_or(|index| drawing.items[index] != text);
        let at = match index {
            Some(index) => {
                drawing.items[index] = text;
                index
            }
            None => {
                drawing.items.push(text);
                drawing.items.len() - 1
            }
        };
        sketch.selected = Some(at);
        sketch.brush = Brush::Select;
        if changed {
            self.store_sketch(drawing, cx);
        }
        true
    }

    /// The field over the canvas while a text box is typed in, a canvas point `p` being at
    /// `offset + p * scale` from the corner of the canvas's element.
    fn render_typing(&self, sketch: &Sketch, offset: (f32, f32), scale: f32, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let text = &sketch.typing.as_ref()?.text;
        let palette = self.palette;
        let size = text.size * scale;
        // The Field's Width Is Rounded to Pixels, Which Must Not Move a Word to Another Line.
        let typed = TextBox {
            text: self.text_box.read(cx).value().to_string(),
            ..text.clone()
        };
        let spare = (typed.steady_width(1. / scale.max(0.01)) - text.width) * scale;
        // The Field Has One Colour, So Black Text Across the Edge of an Image Is Typed on Paper, Which
        // Shows It on Both Sides of the Edge.
        let place = Item::Text(typed).bounds();
        let (on_image, beside) = if sketch.image.is_some() { grounds(&sketch.inked.drawing, place) } else { (false, false) };
        let paper = on_image && beside && palette.dark && text.colour == Colour::Ink;
        let field = Textarea::new(&self.text_box)
            .appearance(false)
            .p_0()
            .font_family(SANS)
            .font_features(kerned())
            .text_size(px(size))
            .line_height(px(size * TextBox::LINE_HEIGHT))
            .text_color(ink(text.colour, on_image, &palette));
        Some(
            div()
                .id("text-box-field")
                .absolute()
                .left(px(offset.0 + text.x * scale))
                .top(px(offset.1 + text.y * scale))
                .w(px(text.width * scale))
                // A Press in the Field Moves Its Caret and Draws Nothing.
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_action(cx.listener(|this, _: &input::Escape, window, cx| {
                    this.stop_typing(window, cx);
                }))
                .child(
                    div()
                        .absolute()
                        .inset(px(-STROKE_FRAME))
                        .rounded(px(2.))
                        .border_1()
                        .border_color(palette.accent)
                        .when(paper, |frame| frame.bg(white())),
                )
                // The Field Pads Its Text, as the Block Editor Does, and Wraps It Short of Its Own Width.
                .child(
                    div().ml(px(-EDITOR_INSET_X)).mr(px(-EDITOR_INSET_X - FIELD_WRAP_MARGIN - spare)).my(px(-EDITOR_INSET_Y)).child(field),
                ),
        )
    }

    /// Follows the text box's field: leaving it stores the text, and tabs become the spaces a text box
    /// shows them as.
    pub(crate) fn on_text_box(&mut self, field: &Entity<TextareaState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            // The Window Losing the Focus Blurs the Field Too, Which Then Still Holds the Keys.
            InputEvent::Blur if field.focus_handle(cx).is_focused(window) => {
                self.stop_typing(window, cx);
            }
            InputEvent::Blur => {
                self.store_typing(cx);
            }
            InputEvent::Change => {
                cx.notify();
                let value = field.read(cx).value();
                if value.contains('\t') {
                    let caret = value[..field.read(cx).selected_range().end].replace('\t', TextBox::TAB).len();
                    let value = value.replace('\t', TextBox::TAB);
                    field.update(cx, |field, cx| {
                        field.set_value(value, window, cx);
                        field.set_selected_range(caret..caret, cx);
                    });
                }
            }
            _ => {}
        }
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
    /// drawing and starts a new block below it. While a line or arrow is drawn point by point, Enter
    /// ends it and Delete or Backspace takes back its last point.
    pub(crate) fn sketch_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The Text Box's Field Takes Its Own Keys.
        if self.sketch.as_ref().is_none_or(|sketch| sketch.typing.is_some()) || self.editing.is_some() {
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
        } else if keystroke.key == "enter" && !modifiers.modified() && self.sketch.as_ref().is_some_and(|sketch| sketch.image.is_some()) {
            self.stop_sketch(cx)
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
                    Item::Stroke(_) | Item::Shape(_) | Item::Text(_) => None,
                })
                .collect(),
            selected: sketch.and_then(|sketch| sketch.selected),
            hidden: sketch.and_then(|sketch| sketch.typing.as_ref()?.index),
            selecting: sketch.is_some_and(|sketch| sketch.brush == Brush::Select),
            typing: sketch.is_some_and(|sketch| sketch.brush == Brush::Text),
            annotates: sketch.is_some_and(|sketch| sketch.image.is_some()),
            backdrop: sketch.and_then(|sketch| sketch.image.as_ref()).and_then(|image| self.inks.picture(&image.hash, blobs)),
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
        let align = self.figure_align(id);
        let width = inked.drawing.width * zoom(cx);
        let content = justify(div().id(("drawing", key(id))).flex().w_full().py_1().cursor_pointer(), align)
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
                let (image, source, delete, placed) = (outliner.clone(), outliner.clone(), outliner.clone(), outliner.clone());
                let image_body = menu_body.clone();
                let popup = popup
                    .item(PopupMenuItem::new("Copy Image").on_click(move |_, _, cx| {
                        image.update(cx, |this, cx| this.copy_drawing(&image_body, cx)).ok();
                    }))
                    .item(PopupMenuItem::new("Edit Source").on_click(move |_, window, cx| {
                        source.update(cx, |this, cx| this.edit(id, Caret::End, window, cx)).ok();
                    }))
                    .separator();
                let popup = align_menu(popup, id, align, placed).separator();
                figure_menu(popup, id, None, outliner.clone()).separator().item(PopupMenuItem::new("Delete").on_click(
                    move |_, window, cx| {
                        delete.update(cx, |this, cx| this.delete_block(id, window, cx)).ok();
                    },
                ))
            });
        HoverTools::new(("drawing-tools", key(id)), content)
            .over(width, align)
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
            .align(self.figure_align_button(id, cx))
            .edit(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.edit(id, Caret::End, window, cx);
            }))
            .into_any_element()
    }

    /// The open drawing as a whiteboard over the whole window, when it is on one.
    pub(crate) fn render_whiteboard(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sketch = self.sketch.as_ref()?;
        let board = sketch.board.clone()?;
        let palette = self.palette;
        let current = sketch.pending.iter().filter_map(Item::contours).collect();
        let hand = sketch.brush == Brush::Hand;
        let surface = div().id("whiteboard-surface").test_support().relative().flex_1().overflow_hidden().child(paint(
            self.pictures(&sketch.inked.drawing, Some(sketch)),
            sketch.inked.clone(),
            Some(cx.entity().downgrade()),
            current,
            palette,
            Some(sketch.scale.clone()),
            Some((board.clone(), hand)),
        ));
        let view = board.get();
        let surface = surface.children(self.render_typing(sketch, view.offset, view.zoom, cx));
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
                    if let Some(sketch) = &mut this.sketch {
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
            // On the Whiteboard the Board Has No Column to Sit In.
            .when_some(on_board.is_none().then(|| self.figure_align_button(sketch.block, cx)), |toolbar, align| toolbar.child(align))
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
                    this.sketch = None;
                    cx.notify();
                }),
            ))
    }

    fn render_sketch(&self, id: NodeId, sketch: &Sketch, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let align = self.figure_align(id);
        let toolbar = over(sketch.inked.drawing.width * zoom(cx), align, self.sketch_toolbar(sketch, cx));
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
                justify(div().id(("drawing-canvas", key(id))).flex().w_full(), align).child(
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
                        ))
                        .children(self.render_typing(sketch, (0., 0.), sketch.scale.get(), cx)),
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

/// Annotations painted over the image they annotate, in a box that shows their `Drawing::frame`.
pub(crate) fn paint_annotations(inked: Rc<Inked>, palette: Palette) -> impl IntoElement {
    let pictures = Pictures { annotates: true, ..Pictures::default() };
    paint(Rc::new(pictures), inked, None, Vec::new(), palette, None, None)
}

/// Paints the outlined items of `inked` within `bounds` of `window`, a canvas point `p` at
/// `origin + p * scale`, in the colours of annotations.
pub(crate) fn paint_annotations_at(
    window: &mut Window, inked: &Inked, bounds: Bounds<Pixels>, origin: Point<Pixels>, scale: f32, palette: &Palette, cx: &mut App,
) {
    let to_window = |x: f32, y: f32| point(origin.x + px(x * scale), origin.y + px(y * scale));
    let image = Bounds::from_corners(origin, to_window(inked.drawing.width, inked.drawing.height));
    for (item, look) in inked.drawing.items.iter().zip(&inked.looks) {
        paint_ink(window, item, look, bounds, Some(image), scale, palette, to_window, cx);
    }
}

/* === Private Functions === */

/// Whether the canvas rectangle (left, top, right, bottom) lies on the image `drawing` annotates, and
/// whether it lies beside it; both when it crosses the image's edge.
fn grounds(drawing: &Drawing, (left, top, right, bottom): (f32, f32, f32, f32)) -> (bool, bool) {
    let on = right > 0. && bottom > 0. && left < drawing.width && top < drawing.height;
    let within = left >= 0. && top >= 0. && right <= drawing.width && bottom <= drawing.height;
    (on, !within)
}

/// Paints the stroke, shape or text box `item` as its `look` within `bounds`, its canvas points placed
/// by `to_window` at `scale`, over the `image` it annotates, if any. Pictures are left out.
#[allow(clippy::too_many_arguments)]
fn paint_ink(
    window: &mut Window, item: &Item, look: &Look, bounds: Bounds<Pixels>, image: Option<Bounds<Pixels>>, scale: f32, palette: &Palette,
    to_window: impl Fn(f32, f32) -> Point<Pixels> + std::marker::Copy, cx: &mut App,
) {
    let (left, top, right, bottom) = item.bounds();
    let reach = Bounds::from_corners(to_window(left, top), to_window(right, bottom));
    match (item, look) {
        (Item::Text(text), Look::Lines(lines)) => {
            // A Glyph Can Hang Over the Side of Its Box, but Not by Its Own Size.
            let reach = reach.dilate(px(text.size * scale));
            on_grounds(window, bounds, image, reach, text.colour, palette, |window, annotates| {
                paint_text(window, text, lines, scale, annotates, palette, to_window, cx);
            });
        }
        (_, Look::Filled(shape)) => {
            on_grounds(window, bounds, image, reach.dilate(px(1.)), shape.1, palette, |window, annotates| {
                paint_shape(window, shape, annotates, palette, to_window);
            });
        }
        _ => {}
    }
}

/// Calls `paint` for an item of the given `colour`, with whether to paint it as an annotation: false
/// on a drawing, which covers no `image`, and true on one. Black ink would vanish beside the image on
/// a dark ground, so there it is painted in parts, each within its own part of `bounds`: fixed on the
/// image and in the theme's ink around it. The parts the item does not `reach` are left out, so most
/// items are painted once. The other colours read on both.
fn on_grounds(
    window: &mut Window, bounds: Bounds<Pixels>, image: Option<Bounds<Pixels>>, reach: Bounds<Pixels>, colour: Colour, palette: &Palette,
    mut paint: impl FnMut(&mut Window, bool),
) {
    let Some(image) = image else { return paint(window, false) };
    if colour != Colour::Ink || !palette.dark {
        return paint(window, true);
    }
    if image.intersects(&reach) {
        window.with_content_mask(Some(ContentMask { bounds: image }), |window| paint(window, true));
    }
    for bounds in around(bounds, image).filter(|part| part.intersects(&reach)) {
        window.with_content_mask(Some(ContentMask { bounds }), |window| paint(window, false));
    }
}

/// The parts of `bounds` that `inner` leaves free: above it, below it, left and right of it.
fn around(bounds: Bounds<Pixels>, inner: Bounds<Pixels>) -> impl Iterator<Item = Bounds<Pixels>> {
    let (from, to) = (bounds.origin, bounds.bottom_right());
    let (left, right) = (inner.left().clamp(from.x, to.x), inner.right().clamp(from.x, to.x));
    let (top, bottom) = (inner.top().clamp(from.y, to.y), inner.bottom().clamp(from.y, to.y));
    [
        (from, point(to.x, top)),
        (point(from.x, bottom), to),
        (point(from.x, top), point(left, bottom)),
        (point(right, top), point(to.x, bottom)),
    ]
    .into_iter()
    .map(|(from, to)| Bounds::from_corners(from, to))
    .filter(|part| part.size.width > px(0.) && part.size.height > px(0.))
}

/// The colour `colour` paints: the theme's, or the fixed one on an image, which looks the same in
/// every theme.
fn ink(colour: Colour, annotates: bool, palette: &Palette) -> Hsla {
    if !annotates {
        return colour_of(colour, palette);
    }
    let [r, g, b] = colour.light();
    Rgba {
        r: f32::from(r) / 255.,
        g: f32::from(g) / 255.,
        b: f32::from(b) / 255.,
        a: 1.,
    }
    .into()
}

/// Fills one outlined shape, its canvas points placed by `to_window`.
fn paint_shape(
    window: &mut Window, (polygons, colour, alpha): &Contours, annotates: bool, palette: &Palette,
    to_window: impl Fn(f32, f32) -> Point<Pixels>,
) {
    let mut path = PathBuilder::fill().with_style(PathStyle::Fill(FillOptions { fill_rule: FillRule::NonZero }));
    for polygon in polygons {
        let mut corners = polygon.iter().map(|&(x, y)| to_window(x, y));
        let Some(first) = corners.next() else { continue };
        path.move_to(first);
        for corner in corners {
            path.line_to(corner);
        }
        path.close();
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, ink(*colour, annotates, palette).opacity(*alpha));
    }
}

/// Paints the `lines` of a text box with the app's text system, at the size and in the places the
/// outlines of its exports have.
#[allow(clippy::too_many_arguments)]
fn paint_text(
    window: &mut Window, text: &TextBox, lines: &[SharedString], scale: f32, annotates: bool, palette: &Palette,
    to_window: impl Fn(f32, f32) -> Point<Pixels>, cx: &mut App,
) {
    let line_height = text.size * TextBox::LINE_HEIGHT;
    let colour = ink(text.colour, annotates, palette);
    // On a Whole Device Pixel, Where the Layout Puts the Field the Text Is Typed In.
    let pixels = window.scale_factor();
    let snap = |at: Pixels| px((f32::from(at) * pixels).round() / pixels);
    let corner = to_window(text.x, text.y);
    let corner = point(snap(corner.x), snap(corner.y));
    let shape = |line: SharedString, window: &Window| {
        let run = TextRun {
            len: line.len(),
            font: Font { features: kerned(), ..font(SANS) },
            color: colour,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window.text_system().shape_line(line, px(text.size * scale), &[run], None)
    };
    // The Baseline Lies Half This Far Below the Middle of a Line. A Font That Stands in for a Character
    // Roboto Lacks Would Move It, So Every Line Keeps That of Roboto Alone, as the Exports Do.
    let below = |line: &ShapedLine| line.ascent - line.descent;
    let roboto = below(&shape("x".into(), window));
    for (index, line) in lines.iter().enumerate().filter(|(_, line)| !line.is_empty()) {
        let shaped = shape(line.clone(), window);
        let origin = point(corner.x, corner.y + px(index as f32 * line_height * scale) + (roboto - below(&shaped)) / 2.);
        shaped.paint(origin, px(line_height * scale), TextAlign::Left, None, window, cx).ok();
    }
}

/// The features of a text box's font. Windows kerns no text unless asked, while `TextBox` measures and
/// exports it kerned, so its lines would break elsewhere on screen.
fn kerned() -> FontFeatures {
    FontFeatures(Arc::new(vec![("kern".to_owned(), 1)]))
}

/// Where a selected item is resized from: a picture's corner, a shape's ends or corners, the right
/// side of a text box, nowhere on a stroke.
fn handles(item: &Item) -> Vec<(f32, f32)> {
    match item {
        Item::Picture(picture) => vec![(picture.x + picture.width, picture.y + picture.height)],
        Item::Shape(shape) => shape.handles(),
        Item::Text(text) => vec![(text.x + text.width, text.y + text.height() / 2.)],
        Item::Stroke(_) => Vec::new(),
    }
}

/// Gives the open drawing's canvas a right-click menu for the item the click selects: the four
/// stacking moves and Delete. With nothing under the pointer there is no menu.
fn arrange_menu(canvas: impl ContextMenuExt + IntoElement + 'static, outliner: WeakEntity<Outliner>) -> impl IntoElement {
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
    if drawing.erase(at, ERASER_RADIUS * sketch.unit()) {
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
/// hold what was drawn. Annotations are drawn on the image and around it, and shown elsewhere in a
/// box that holds both. The middle
/// button, or the left one with the hand, pans; the wheel zooms around the pointer, and pans with Shift or the secondary key.
fn paint(
    pictures: Rc<Pictures>, inked: Rc<Inked>, outliner: Option<WeakEntity<Outliner>>, current: Vec<Contours>, palette: Palette,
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
                    if shown.follow(size, extent(&inked, pictures.annotates)) {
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
                // In the Page a Box Holds the Image and the Notes Beside It.
                None if pictures.annotates => {
                    let (left, top, right, _) = inked.drawing.frame();
                    let scale = bounds.size.width.as_f32() / (right - left).max(1.);
                    ((-left * scale, -top * scale), scale)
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
                for shape in &current {
                    on_grounds(window, bounds, annotated, bounds, shape.1, &palette, |window, annotates| {
                        paint_shape(window, shape, annotates, &palette, to_window);
                    });
                }
                if let Some(item) = pictures.selected.filter(|_| pictures.hidden.is_none()).and_then(|index| inked.drawing.items.get(index))
                {
                    let (left, top, right, bottom) = item.bounds();
                    let mut frame = Bounds::from_corners(to_window(left, top), to_window(right, bottom));
                    // The Frame of a Stroke or Text Stands Off It, So It Shows Beside It.
                    if matches!(item, Item::Stroke(_) | Item::Text(_)) {
                        frame = frame.dilate(px(STROKE_FRAME));
                    }
                    // A Shape Shows Its Handles Alone, So a Frame Is Not Taken for Part of It.
                    if !matches!(item, Item::Shape(_)) {
                        window.paint_quad(gpui_kit::outline(frame, palette.accent, BorderStyle::Solid));
                    }
                    for (x, y) in handles(item) {
                        let handle = px(10.);
                        let corner = to_window(x, y);
                        let grip = Bounds::new(point(corner.x - handle / 2., corner.y - handle / 2.), size(handle, handle));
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
    .absolute()
    .size_full()
}

/// The left, top, right and bottom of the strokes and pictures of `inked`, or of its canvas when it
/// has none; the image and the notes beside it when `inked` `annotates` one.
fn extent(inked: &Inked, annotates: bool) -> (f32, f32, f32, f32) {
    if annotates {
        return inked.drawing.frame();
    }
    let mut points = inked.drawing.items.iter().map(Item::bounds).flat_map(|(left, top, right, bottom)| [(left, top), (right, bottom)]);
    let Some((x, y)) = points.next() else { return (0., 0., inked.drawing.width, inked.drawing.height) };
    points.fold((x, y, x, y), |(left, top, right, bottom), (x, y)| (left.min(x), top.min(y), right.max(x), bottom.max(y)))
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

/// A picture decoded for painting, no larger than `PICTURE_SIDE` on its longest side.
fn decode_picture(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let mut decoded = kastalia_ink::decode_picture(bytes)?;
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
pub(crate) fn rgb(colour: Hsla) -> [u8; 3] {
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
    fn a_box_lies_on_the_image_beside_it_or_across_its_edge() {
        let drawing = Drawing {
            width: 400.,
            height: 300.,
            items: Vec::new(),
        };
        assert_eq!(grounds(&drawing, (10., 10., 100., 40.)), (true, false));
        assert_eq!(grounds(&drawing, (420., 10., 500., 40.)), (false, true));
        assert_eq!(grounds(&drawing, (350., 10., 450., 40.)), (true, true));
        assert_eq!(grounds(&drawing, (-50., 10., 450., 40.)), (true, true));
    }

    #[::core::prelude::v1::test]
    fn drawings_at_rest_are_outlined_once_per_text() {
        let inks = Inks::default();
        let body = "size 300 100\npen ink 2 1,1 50,50";
        let first = inks.get(body);
        assert!(Rc::ptr_eq(&first, &inks.get(body)));
        assert_eq!(first.looks.len(), 1);
        assert_eq!(first.drawing.width, 300.);
    }
}
