/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A drawing open for drawing: its tools and what the pointer does with them. It works on the drawing
// alone and knows neither the graph nor the window. What ends a change returns whether the drawing is
// different, and `Outliner::store_sketch` then stores it as one edit.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::Cell;
use std::rc::Rc;

// Third Party Imports
use gpui_kit::Pixels;

// Local Imports
use super::look::Inked;
use super::text::Typing;
use crate::board::View;
use kastalia_domain::NodeId;
use kastalia_ink::{Arrange, Colour, Drawing, Handle, Item, Picture, Point as Sample, Shape, ShapeKind, Stroke, TextBox, Tool};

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

/// The space kept around the strokes when a whiteboard canvas grows, in canvas pixels.
const BOARD_MARGIN: f32 = 40.;

/// How much of the board or canvas a pasted picture may take.
const PICTURE_ROOM: f32 = 0.6;

/// The shortest drag that draws a shape, in logical pixels; a shorter one is a click.
const SHAPE_MIN: f32 = 4.;

/// How close to a selected item's handle a press resizes it, how large a handle is, and the shortest
/// side that has one in its middle, in logical pixels.
const HANDLE_REACH: f32 = 12.;
pub(super) const HANDLE_SIZE: f32 = 8.;
const HANDLE_ROOM: f32 = 24.;

/// The sizes the Text Size menu offers, in a tool's logical pixels.
pub(super) const TEXT_SIZES: [(&str, f32); 3] = [("Small", 14.), ("Medium", 20.), ("Large", 32.)];

/// The width of a new text box, in text sizes.
const TEXT_WIDTH: f32 = 14.;

/// How close to a stroke a press of the select tool picks it, in logical pixels.
const STROKE_REACH: f32 = 6.;

/// How far the frame of a selected item stands off it, in logical pixels, so it is not taken for a part
/// of it.
pub(super) const FRAME_GAP: f32 = 4.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The image a sketch annotates: its blob and its size in pixels, which is the canvas's size.
#[derive(Clone, Debug, PartialEq)]
pub struct Backdrop {
    pub hash: String,
    pub size: (f32, f32),
}

/// An item being moved, or resized by one of its handles: where the press was and the item then.
struct Moving {
    index: usize,
    start: Sample,
    original: Item,
    handle: Option<Handle>,
    moved: bool,
}

/// The drawing open for drawing, its tools and the gesture in progress.
pub struct Sketch {
    pub block: NodeId,
    pub brush: Brush,
    pub colour: Colour,
    pub(super) inked: Rc<Inked>,

    /// The stroke or shape being drawn, until the button is released.
    pub(super) pending: Option<Item>,

    /// Whether the pending line or arrow is drawn point by point: it outlasts the button, its end
    /// follows the pointer and each click adds a point.
    pub(super) placing: bool,
    erased: bool,

    /// The item chosen with the select tool, as an index into the drawing's items.
    pub selected: Option<usize>,
    moving: Option<Moving>,

    /// Where a resize started, in window pixels, and the height then.
    resize: Option<(Pixels, f32)>,

    /// Window pixels per canvas pixel, as last painted.
    pub(super) scale: Rc<Cell<f32>>,

    /// The view of the drawing when it is open as a whiteboard over the whole window.
    pub board: Option<Rc<Cell<View>>>,

    /// The image the strokes annotate; none for a drawing block.
    pub image: Option<Backdrop>,

    /// The size of new text, in a tool's logical pixels.
    pub(super) text_size: f32,

    /// The text box being typed in.
    pub(super) typing: Option<Typing>,
}

/* === Enums === */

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

impl Sketch {
    /// The part of the canvas its element shows, in which handles have to stay; none on the board, which
    /// shows more when it is panned.
    pub(super) fn room(&self) -> Option<(f32, f32, f32, f32)> {
        self.board.is_none().then(|| shown_part(&self.inked, self.image.is_some()))
    }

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
    pub(super) fn unit(&self) -> f32 {
        if self.image.is_some() { self.inked.drawing.unit() } else { 1. }
    }

    /// The selected text box, when the select tool can work on it.
    pub(super) fn selected_text(&self) -> Option<&TextBox> {
        match self.inked.drawing.items.get(self.selected.filter(|_| self.brush == Brush::Select)?)? {
            Item::Text(text) => Some(text),
            _ => None,
        }
    }

    /// Whether two canvas points are too close for a drag between them to draw a shape.
    fn near(&self, from: (f32, f32), to: (f32, f32)) -> bool {
        (to.0 - from.0).hypot(to.1 - from.1) * self.scale.get() < SHAPE_MIN
    }

    /// The line or arrow being drawn point by point.
    pub(super) fn placed(&mut self) -> Option<&mut Shape> {
        match &mut self.pending {
            Some(Item::Shape(shape)) if self.placing => Some(shape),
            _ => None,
        }
    }

    /// The canvas rectangle Fit shows: an annotated image with the notes beside it, else what is drawn.
    pub(super) fn extent(&self) -> (f32, f32, f32, f32) {
        extent(&self.inked, self.image.is_some())
    }

    /// Shows `drawing`, what undo or redo made of this one, and drops what was going on.
    pub(super) fn follow(&mut self, drawing: Drawing) {
        self.inked = Rc::new(self.inked.followed_by(drawing));
        self.selected = self.selected.filter(|&index| index < self.inked.drawing.items.len());
        self.moving = None;
        self.typing = None;
        self.pending = None;
        self.placing = false;
        self.erased = false;
        self.resize = None;
    }

    /// Makes `drawing` the open one. On a whiteboard the canvas first grows to hold everything on it, and
    /// the view shifts with it so nothing moves on screen; an annotated image keeps its size.
    fn put(&mut self, mut drawing: Drawing) {
        if let Some(board) = self.board.as_ref().filter(|_| self.image.is_none()) {
            let shift = drawing.grow_to_fit(BOARD_MARGIN);
            let mut view = board.get();
            view.offset = (view.offset.0 - shift.0 * view.zoom, view.offset.1 - shift.1 * view.zoom);
            board.set(view);
        }
        self.inked = Rc::new(self.inked.followed_by(drawing));
    }

    /// Makes an empty canvas `width` wide; false when it has items or is as wide already.
    pub(super) fn widen(&mut self, width: f32) -> bool {
        let drawing = &self.inked.drawing;
        if !drawing.items.is_empty() || drawing.width >= width {
            return false;
        }
        self.inked = Rc::new(Inked::new(Drawing { width, ..drawing.clone() }));
        true
    }

    /// Whether an item is being dragged.
    pub(super) fn is_moving(&self) -> bool {
        self.moving.as_ref().is_some_and(|moving| moving.moved)
    }

    /// Starts to change the drawing's height with the pointer at `y` down the window.
    pub(super) fn start_resize(&mut self, y: Pixels) {
        self.resize = Some((y, self.inked.drawing.height));
    }

    /// Starts what the tool does with a press at `at`.
    pub(super) fn press(&mut self, at: Sample) {
        match self.brush {
            Brush::Eraser => self.erase(at),
            // A Click With the Text Tool Opens a Field Instead; See `type_at`.
            Brush::Hand | Brush::Text => {}
            Brush::Select => {
                let drawing = &self.inked.drawing;
                let scale = self.scale.get().max(0.01);
                let grabbed = self.selected.and_then(|index| Some((index, handle_at(drawing.items.get(index)?, scale, self.room(), at)?)));
                let (index, handle) = match grabbed {
                    Some((index, handle)) => (Some(index), Some(handle)),
                    None => (drawing.item_at(at.x, at.y, STROKE_REACH / scale), None),
                };
                self.selected = index;
                self.moving = index.map(|index| Moving {
                    index,
                    start: at,
                    original: drawing.items[index].clone(),
                    handle,
                    moved: false,
                });
            }
            Brush::Shape(kind) => {
                self.selected = None;
                self.pending = Some(Item::Shape(Shape {
                    kind,
                    colour: self.colour,
                    width: PEN_WIDTH * self.unit(),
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
                self.pending = Some(Item::Stroke(Stroke {
                    tool,
                    colour: self.colour,
                    width: width * self.unit(),
                    points: vec![at],
                }));
            }
        }
    }

    /// Follows the pointer to `at`, `y` down the window; `even` is whether Shift keeps a shape being
    /// drawn even, a square, a circle, or a line at a step of 45 degrees, and one being resized in
    /// proportion. Returns whether anything looks different.
    pub(super) fn drag(&mut self, at: Sample, y: Pixels, even: bool) -> bool {
        let unit = self.unit();
        if let Some((start, height)) = self.resize {
            let mut drawing = self.inked.drawing.clone();
            drawing.set_height((height + (y - start).as_f32() / self.scale.get().max(0.01)).round());
            self.inked = Rc::new(Inked {
                drawing,
                looks: self.inked.looks.clone(),
                unread: Vec::new(),
            });
            return true;
        }
        if let Some(moving) = &mut self.moving {
            let (dx, dy) = (at.x - moving.start.x, at.y - moving.start.y);
            let item = match moving.handle {
                Some(handle) => moving.original.resized(handle, (dx, dy), even),
                None => {
                    let mut item = moving.original.clone();
                    item.translate(dx, dy);
                    item
                }
            };
            moving.moved = true;
            let inked = self.inked.with_item(moving.index, item);
            self.inked = Rc::new(inked);
            return true;
        }
        if self.brush == Brush::Eraser {
            self.erase(at);
            return true;
        }
        let stroke = match &mut self.pending {
            Some(Item::Stroke(stroke)) => stroke,
            Some(Item::Shape(shape)) => {
                let to = (at.x, at.y);
                shape.to = if even { shape.kind.constrain(shape.anchor(), to) } else { to };
                return true;
            }
            _ => return false,
        };
        let Some(last) = stroke.points.last().copied() else { return false };
        let step = ((at.x - last.x).powi(2) + (at.y - last.y).powi(2)).sqrt() / unit;
        if step < MIN_STEP {
            return false;
        }
        // Faster Movement Draws Thinner, Eased So the Width Changes Smoothly.
        let target = 0.75 - step.min(FAST_STEP) / FAST_STEP * 0.45;
        stroke.points.push(Sample {
            pressure: last.pressure * 0.7 + target * 0.3,
            ..at
        });
        true
    }

    /// Ends the gesture in progress. A click with the line or arrow tool starts drawing one point by point
    /// instead, which `finish_points` ends.
    pub(super) fn release(&mut self) -> bool {
        let moved = self.moving.take().filter(|moving| moving.moved);
        let mut changed = std::mem::take(&mut self.erased) || self.resize.take().is_some() || moved.is_some();
        let mut drawing = self.inked.drawing.clone();
        // A Text Made Narrower Takes More Lines, Which a Drawing in the Page Grows to Hold.
        if self.board.is_none()
            && let Some(Item::Text(text)) =
                moved.filter(|moving| moving.handle.is_some()).and_then(|moving| drawing.items.get(moving.index))
        {
            let bottom = text.y + text.height();
            drawing.set_height(drawing.height.max(bottom.ceil()));
        }
        let clicked = match &self.pending {
            Some(Item::Shape(shape)) if self.near(shape.from, shape.to) => Some(shape.kind),
            _ => None,
        };
        self.placing |= clicked.is_some_and(ShapeKind::bends);
        // A Click With Another Shape Tool Draws Nothing.
        if !self.placing
            && let Some(item) = self.pending.take().filter(|_| clicked.is_none())
        {
            drawing.items.push(item);
            changed = true;
        }
        if changed {
            self.put(drawing);
        }
        changed
    }

    /// Ends the line or arrow being drawn point by point: as it is shown, up to the pointer, or with
    /// `shown` false only up to the last point clicked. One left without a second point is dropped.
    pub(super) fn finish_points(&mut self, shown: bool) -> bool {
        self.placing = false;
        let Some(Item::Shape(mut shape)) = self.pending.take() else { return false };
        // A Pointer Still on the Last Point Ends the Shape There, Not Beside It.
        if !shown || self.near(shape.anchor(), shape.to) {
            let Some(last) = shape.through.pop() else { return false };
            shape.to = last;
        }
        let mut drawing = self.inked.drawing.clone();
        drawing.items.push(Item::Shape(shape));
        self.put(drawing);
        true
    }

    /// Drops the line or arrow being drawn point by point.
    pub(super) fn drop_points(&mut self) {
        self.placing = false;
        self.pending = None;
    }

    /// Adds the picture `hash` of `size` in the middle of what is shown, no larger than its own size or
    /// most of the view, and selects it.
    pub(super) fn place_picture(&mut self, hash: String, (width, height): (f32, f32)) {
        let drawing = &self.inked.drawing;
        let (centre, room) = match self.board.as_ref().map(|board| board.get()) {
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
        self.selected = Some(drawing.items.len() - 1);
        self.brush = Brush::Select;
        self.put(drawing);
    }

    /// Removes the selected item.
    pub(super) fn delete_selected(&mut self) -> bool {
        let Some(index) = self.selected.take().filter(|&index| index < self.inked.drawing.items.len()) else { return false };
        let mut drawing = self.inked.drawing.clone();
        drawing.items.remove(index);
        self.put(drawing);
        true
    }

    /// Moves the selected item along the stacking order; `None` when none is selected.
    pub(super) fn arrange_selected(&mut self, arrange: Arrange) -> Option<bool> {
        let index = self.selected.filter(|&index| index < self.inked.drawing.items.len())?;
        let mut drawing = self.inked.drawing.clone();
        let to = drawing.arrange(index, arrange);
        if to.is_some() {
            self.selected = to;
            self.put(drawing);
        }
        Some(to.is_some())
    }

    /// Chooses `colour` for what is drawn next. With the select tool it colours the selected stroke, shape
    /// or text instead; with the eraser or the hand it goes back to the pen.
    pub(super) fn choose_colour(&mut self, colour: Colour) -> bool {
        self.colour = colour;
        // The Text Being Typed Takes the Colour and Is Stored With It.
        if let Some(typing) = &mut self.typing {
            typing.text.colour = colour;
            return false;
        }
        if let Some(shape) = self.placed() {
            shape.colour = colour;
            return false;
        }
        let mut drawing = self.inked.drawing.clone();
        let current = match self.selected.filter(|_| self.brush == Brush::Select).and_then(|index| drawing.items.get_mut(index)) {
            Some(Item::Stroke(stroke)) => Some(&mut stroke.colour),
            Some(Item::Shape(shape)) => Some(&mut shape.colour),
            Some(Item::Text(text)) => Some(&mut text.colour),
            _ => None,
        };
        match current {
            Some(current) if *current != colour => {
                *current = colour;
                self.put(drawing);
                return true;
            }
            Some(_) => {}
            None if !self.brush.draws() => self.brush = Brush::Pen,
            None => {}
        }
        false
    }

    /// Sets the size of new text to `size`, in a tool's logical pixels, and of the selected text box.
    pub(super) fn choose_text_size(&mut self, size: f32) -> bool {
        self.text_size = size;
        let size = size * self.unit();
        let mut drawing = self.inked.drawing.clone();
        if let Some(Item::Text(text)) = self.selected.and_then(|index| drawing.items.get_mut(index))
            && text.size != size
        {
            // The Box Keeps Its Shape, So Its Lines Break Where They Did.
            text.width *= size / text.size;
            text.least_height *= size / text.size;
            text.size = size;
            self.put(drawing);
            return true;
        }
        false
    }

    /// Changes the text box typed in, which is stored when typing ends, or else the selected one; `None`
    /// when there is neither.
    pub(super) fn change_text(&mut self, change: impl FnOnce(&mut TextBox)) -> Option<bool> {
        if let Some(typing) = &mut self.typing {
            change(&mut typing.text);
            return Some(false);
        }
        let mut text = self.selected_text()?.clone();
        change(&mut text);
        let mut drawing = self.inked.drawing.clone();
        let item = drawing.items.get_mut(self.selected?)?;
        let text = Item::Text(text);
        let changed = *item != text;
        if changed {
            *item = text;
            self.put(drawing);
        }
        Some(changed)
    }

    /// With the text tool, or on a double click with the select tool, starts typing in the text box at
    /// `at` or in a new one, and returns its text; `None` when the press is not for text.
    pub(super) fn start_typing(&mut self, at: Sample, clicks: usize) -> Option<String> {
        let drawing = &self.inked.drawing;
        let reach = STROKE_REACH / self.scale.get().max(0.01);
        let found = drawing.item_at(at.x, at.y, reach).and_then(|index| match &drawing.items[index] {
            Item::Text(text) => Some((index, text.clone())),
            _ => None,
        });
        let typing = match (self.brush, found) {
            (Brush::Text, Some((index, text))) => Typing::new(Some(index), &text),
            (Brush::Select, Some((index, text))) if clicks == 2 => Typing::new(Some(index), &text),
            (Brush::Text, None) => {
                let size = self.text_size * self.unit();
                // Off the Whiteboard the Canvas Ends: the Box Starts Inside It.
                let bounded = self.board.is_none();
                let width = if bounded { (size * TEXT_WIDTH).min(drawing.width) } else { size * TEXT_WIDTH };
                let x = if bounded { at.x.min(drawing.width - width) } else { at.x };
                // The First Line Is Centred on the Pointer.
                let line = size * TextBox::LINE_HEIGHT;
                let y = at.y - line / 2.;
                let y = if bounded { y.min(drawing.height - line).max(0.) } else { y };
                Typing::new(None, &TextBox::new(self.colour, size, (x, y), width))
            }
            _ => return None,
        };
        let value = typing.text.text.clone();
        self.moving = None;
        self.selected = None;
        self.typing = Some(typing);
        Some(value)
    }

    /// Ends typing with the box as `text`, selected and ready to move, colour or size; one left empty is
    /// removed.
    pub(super) fn finish_typing(&mut self, mut text: TextBox) -> bool {
        let Some(Typing { index, .. }) = self.typing.take() else { return false };
        let kept = text.text.trim_end().to_owned();
        text.retype(&kept, kept.len(), None);
        let mut drawing = self.inked.drawing.clone();
        let index = index.filter(|&index| index < drawing.items.len());
        if kept.is_empty() {
            if let Some(index) = index {
                drawing.items.remove(index);
                self.put(drawing);
            }
            return index.is_some();
        }
        // A Drawing in the Page Grows Down to Hold Its Text; the Whiteboard Grows by Itself.
        if self.board.is_none() {
            drawing.set_height(drawing.height.max((text.y + text.height()).ceil()));
        }
        // A Text That Shows the Same Keeps Its Own Tabs and Line Breaks.
        let changed = index.is_none_or(|index| !matches!(&drawing.items[index], Item::Text(stored) if stored.as_shown() == text));
        let at = match index {
            Some(index) => {
                if changed {
                    drawing.items[index] = Item::Text(text);
                }
                index
            }
            None => {
                drawing.items.push(Item::Text(text));
                drawing.items.len() - 1
            }
        };
        self.selected = Some(at);
        self.brush = Brush::Select;
        if changed {
            self.put(drawing);
        }
        changed
    }

    /// Selects the item under `at`, or nothing.
    pub(super) fn select_at(&mut self, at: Sample) {
        let reach = STROKE_REACH / self.scale.get().max(0.01);
        self.selected = self.inked.drawing.item_at(at.x, at.y, reach);
    }

    /// Removes the strokes the eraser touches at `at`.
    fn erase(&mut self, at: Sample) {
        let mut drawing = self.inked.drawing.clone();
        if drawing.erase(at, ERASER_RADIUS * self.unit()) {
            self.inked = Rc::new(self.inked.followed_by(drawing));
            self.erased = true;
            self.selected = None;
        }
    }
}

impl Brush {
    /// The tools of an open drawing in toolbar order: those that draw, then those that change what
    /// is drawn. Pan is on the board only.
    pub(super) const DRAWING: [Self; 7] = [
        Self::Pen,
        Self::Highlighter,
        Self::Shape(ShapeKind::Rectangle),
        Self::Shape(ShapeKind::Ellipse),
        Self::Shape(ShapeKind::Line),
        Self::Shape(ShapeKind::Arrow),
        Self::Text,
    ];
    pub(super) const CHANGING: [Self; 2] = [Self::Eraser, Self::Select];

    /// Whether the tool draws in the chosen colour.
    pub(super) fn draws(self) -> bool {
        Self::DRAWING.contains(&self)
    }

    pub(super) fn icon(self) -> &'static str {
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
    pub(super) fn tooltip(self) -> String {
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

/* === Public Functions === */

/// The part of the canvas `inked` its element shows in the page: the image and the notes beside it when
/// it `annotates` one, else the canvas.
pub(super) fn shown_part(inked: &Inked, annotates: bool) -> (f32, f32, f32, f32) {
    if annotates { inked.drawing.frame() } else { (0., 0., inked.drawing.width, inked.drawing.height) }
}

/// The frame of a selected item in canvas pixels, a little off it at every `scale`, but with the whole of
/// its handles in `room`, outside of which nothing shows; none for a line or an arrow, which shows the
/// handles on its ends alone.
pub(super) fn frame_of(item: &Item, scale: f32, room: Option<(f32, f32, f32, f32)>) -> Option<(f32, f32, f32, f32)> {
    if matches!(item, Item::Shape(shape) if shape.kind.bends()) {
        return None;
    }
    let ((left, top, right, bottom), gap) = (item.bounds(), FRAME_GAP / scale.max(0.01));
    let (left, top, right, bottom) = (left - gap, top - gap, right + gap, bottom + gap);
    let Some(room) = room else { return Some((left, top, right, bottom)) };
    let half = HANDLE_SIZE / 2. / scale.max(0.01);
    let across = |at: f32| at.min(room.2 - half).max(room.0 + half);
    let down = |at: f32| at.min(room.3 - half).max(room.1 + half);
    Some((across(left), down(top), across(right), down(bottom)))
}

/// The handles a selected item shows and where they lie on the canvas: on its frame, with none in the
/// middle of a side too short for three.
pub(super) fn handles(item: &Item, scale: f32, room: Option<(f32, f32, f32, f32)>) -> Vec<(Handle, (f32, f32))> {
    let Some(frame) = frame_of(item, scale, room) else { return item.handles() };
    let (across, down) = ((frame.2 - frame.0) * scale, (frame.3 - frame.1) * scale);
    let shown = |handle: &Handle| match handle {
        Handle::Top | Handle::Bottom => across >= HANDLE_ROOM,
        Handle::Left | Handle::Right => down >= HANDLE_ROOM,
        _ => true,
    };
    Handle::BOX.into_iter().filter(shown).map(|handle| (handle, handle.on(frame))).collect()
}

/// The left, top, right and bottom of the strokes and pictures of `inked`, or of its canvas when it
/// has none; the image and the notes beside it when `inked` `annotates` one.
pub(super) fn extent(inked: &Inked, annotates: bool) -> (f32, f32, f32, f32) {
    if annotates {
        return inked.drawing.frame();
    }
    let mut points = inked.drawing.items.iter().map(Item::bounds).flat_map(|(left, top, right, bottom)| [(left, top), (right, bottom)]);
    let Some((x, y)) = points.next() else { return (0., 0., inked.drawing.width, inked.drawing.height) };
    points.fold((x, y, x, y), |(left, top, right, bottom), (x, y)| (left.min(x), top.min(y), right.max(x), bottom.max(y)))
}

/* === Private Functions === */

/// The handle of `item` a press at `at` drags: the nearest within reach. On a small item the reach is
/// shorter, so that its middle still moves it.
fn handle_at(item: &Item, scale: f32, room: Option<(f32, f32, f32, f32)>, at: Sample) -> Option<Handle> {
    let shorter = frame_of(item, scale, room).map_or(f32::INFINITY, |(left, top, right, bottom)| (right - left).min(bottom - top) * scale);
    let reach = HANDLE_REACH.min((shorter / 3.).max(HANDLE_SIZE / 2.)) / scale.max(0.01);
    let away = |(x, y): (f32, f32)| (at.x - x).abs().max((at.y - y).abs());
    let near = handles(item, scale, room).into_iter().map(|(handle, on)| (handle, away(on))).filter(|(_, away)| *away <= reach);
    near.min_by(|one, other| one.1.total_cmp(&other.1)).map(|(handle, _)| handle)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_item_shows_the_same_handles() {
        let hash = "0".repeat(64);
        let body = format!(
            "size 720 240\nimage blob:{hash} 100 50 200 100\npen ink 2 100,50,0.5 300,150,0.5\nrectangle ink 2 100,50 300,150\ntext ink 20 100,50 200x100 \"a\"\narrow ink 2 100,50 300,150"
        );
        let drawing = Drawing::parse(&body);
        let at = |(x, y): (f32, f32)| Sample { x, y, pressure: 0.5 };
        for scale in [0.5, 1., 4.] {
            for item in &drawing.items[..4] {
                let shown = handles(item, scale, None);
                assert_eq!(shown.len(), 8);
                for (handle, on) in shown {
                    assert_eq!(handle_at(item, scale, None, at(on)), Some(handle), "{item:?} at {scale}");
                }
                assert_eq!(handle_at(item, scale, None, at((200., 100.))), None);
            }
            assert_eq!(handles(&drawing.items[4], scale, None).len(), 2, "an arrow has its ends");
            assert_eq!(frame_of(&drawing.items[4], scale, None), None);
        }

        // A Small Item Keeps Its Corners and Can Still Be Moved.
        let small = Drawing::parse("text ink 8 100,50 200 \"a\"").items.remove(0);
        assert_eq!(handles(&small, 1., None).len(), 6, "no room for a handle in the middle of its short sides");
        assert_eq!(handle_at(&small, 1., None, at((150., 55.))), None);
        assert_eq!(handle_at(&small, 1., None, at((96., 46.))), Some(Handle::TopLeft));

        // At the Edge of a Drawing in the Page the Frame Stays Inside, So No Handle Is Cut Off.
        let edge = Drawing::parse("text ink 20 0,0 720 \"a\"").items.remove(0);
        let room = Some((0., 0., 720., 240.));
        assert_eq!(frame_of(&edge, 1., room), Some((4., 4., 716., 30.)));
        assert_eq!(handle_at(&edge, 1., room, at((360., 2.))), Some(Handle::Top));
    }
}
