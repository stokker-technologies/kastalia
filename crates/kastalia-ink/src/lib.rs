/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Handwritten drawings written in ```` ```drawing ```` blocks.
//
// A drawing is text, one line per item, so it stays ordinary block content: each finished stroke
// is one edit, which undo takes back, SQLite stores and sync carries like any other text. The first
// line gives the canvas size in logical pixels; each stroke line names its tool, its colour and its
// width, then its points as `x,y,pressure`. A rectangle, ellipse, line or arrow names its kind,
// colour and width, then two `x,y` points, opposite corners or the ends of the line or arrow. A line
// or arrow with more points is a smooth curve through all of them, in order.
//
//     size 720 240
//     pen ink 2.5 10.0,20.0,0.50 12.5,21.0,0.55
//     highlighter amber 14 40.0,60.0,0.50 90.0,62.0,0.50
//     rectangle red 2.5 10,10 90,50
//     arrow red 2.5 10,10 50,60 90,50
//     image blob:9f86d081… 40 30 320 180
//     text red 16 10,10 200 "The spring"
//
// An `image` line places a picture from the graph's blob store, named by the SHA-256 of its bytes,
// with its left, top, width and height. The `blob:` prefix is the graph's generic way for block text to reference a blob, so garbage
// collection keeps what a drawing shows.
//
// A `text` line places a text box; `text.rs` describes it.
//
// Every item but a line or an arrow is resized from the corners and sides of its box
// (`Item::handles`, `Item::resized`), in the same way whatever it is.
//
// The lines after `size` are the drawing's stacking order, bottom first: each item
// paints over the ones before it. `arrange` moves one up or down that order. Pictures used to be
// written before every stroke, so drawings from before stacking order look as they always did.
//
// Colours are names, not values, so a drawing follows the light, dark and custom themes: the app
// maps each name to its palette, and exports use the light theme's colours.
//
// `outline` turns a stroke into the closed shape that is filled to draw it: the points smoothed,
// then offset on both sides by a radius that follows the pressure, with round ends. The app, PNG
// and SVG fill each item's contours together with the non-zero rule, so sharp turns can overlap
// and the inner contour of a rectangle or ellipse winds the other way to leave a hole.

/* === Modules === */

mod text;

/* === Re-Exports === */

pub use text::{Line, Mark, Marks, Span, TextAlign, TextBox, TextPlace};

/* === Imports === */

// Standard Library Imports
use std::fmt::Write as _;

// Third Party Imports
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use image::ImageDecoder as _;
use image::metadata::Orientation;
use tiny_skia::{FillRule, FilterQuality, Paint, PathBuilder, Pixmap, PixmapPaint, Transform};

// Local Imports

/* === Constants === */

/// The fence language that draws a block as a drawing.
pub const LANGUAGE: &str = "drawing";

/// The size of a new canvas, in logical pixels.
pub const WIDTH: f32 = 720.;
pub const HEIGHT: f32 = 240.;

/// The heights a canvas can be resized to.
pub const MIN_HEIGHT: f32 = 80.;
pub const MAX_HEIGHT: f32 = 2400.;

/// How a block's text names a blob from the graph's store.
pub const BLOB_PREFIX: &str = "blob:";

/// How opaque highlighter strokes are, so the strokes under them show through.
pub const HIGHLIGHTER_ALPHA: f32 = 0.35;

/// How far each point moves toward the next while smoothing, from 0 (no move) to 1.
const SMOOTHING: f32 = 0.5;

/// The longest side of an image on which the tools draw at their own size, in pixels.
const IMAGE_REFERENCE: f32 = 1000.;

/// How far annotations may reach past their image before the space around it shows, and the space
/// left beyond them then, in a tool's logical pixels. A thick line along the edge hangs over by half
/// its width, which is less.
const FRAME_SLACK: f32 = 8.;
const FRAME_MARGIN: f32 = 16.;

/// How far from its image an annotation can still be shown, in pixels.
const FRAME_REACH: f32 = 100_000.;

/// The shortest side a resize leaves an item, unless it was shorter before, in canvas pixels.
const LEAST_SIDE: f32 = 16.;

/// The narrowest box a resize leaves a text, in parts of the text size.
const LEAST_TEXT: f32 = 2.;

/// How many segments draw each round end of a stroke.
const CAP_SEGMENTS: usize = 8;

/* === Macros === */

/* === Type Aliases === */

/// A point in double precision, so ends at opposite limits of `f32` can be subtracted.
type Place = (f64, f64);

type Contours = Vec<Vec<(f32, f32)>>;

/* === Structs === */

/// A drawing: its canvas size and what is drawn on it, in stacking order from the bottom up.
#[derive(Clone, Debug, PartialEq)]
pub struct Drawing {
    pub width: f32,
    pub height: f32,
    pub items: Vec<Item>,
}

/// A picture placed on a canvas: a blob's hash and the rectangle it fills, in logical pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub hash: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// One stroke of a pen or highlighter.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub tool: Tool,
    pub colour: Colour,

    /// The stroke's width at middle pressure, in logical pixels.
    pub width: f32,
    pub points: Vec<Point>,
}

/// An outline between two ends or opposite corners in canvas pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub kind: ShapeKind,
    pub colour: Colour,
    pub width: f32,
    pub from: (f32, f32),

    /// The points a line or arrow curves through on its way, in order; none for a straight one and
    /// for the other shapes.
    pub through: Vec<(f32, f32)>,
    pub to: (f32, f32),
}

/// A point of a stroke, in the canvas's logical pixels, with the pen pressure from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
}

/* === Enums === */

/// One thing drawn on a canvas.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Picture(Picture),
    Stroke(Stroke),
    Shape(Shape),
    Text(TextBox),
}

/// Where an item is resized from: a corner or the middle of a side of its box, or a point of a line or
/// an arrow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Handle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,

    /// The point at this index of `Shape::handles`.
    Point(usize),
}

/// How a box follows a drag of one of its handles.
#[derive(Clone, Copy, PartialEq)]
enum Drag {
    /// Its corners keep its proportions, and it never turns over.
    Even,

    /// Every side goes where it is dragged, past the one across from it too.
    Over,
}

/// A move along a drawing's stacking order, with the keys Inkscape gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Arrange {
    /// Above everything (Home).
    Front,

    /// Above the next item above it that it overlaps (Page Up).
    Forward,

    /// Below the next item below it that it overlaps (Page Down).
    Backward,

    /// Below everything (End).
    Back,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    /// An opaque line whose width follows the pressure.
    Pen,

    /// A wide, even, see-through line.
    Highlighter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShapeKind {
    Rectangle,
    Ellipse,
    Line,
    Arrow,
}

/// The colours of strokes, shapes and text, named so they follow the theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Colour {
    Ink,
    Red,
    Blue,
    Green,
    Amber,
}

/* === Traits === */

/* === Implementations === */

impl Drawing {
    /// An empty canvas of the default size.
    pub fn new() -> Self {
        Self {
            width: WIDTH,
            height: HEIGHT,
            items: Vec::new(),
        }
    }

    /// Reads the body of a drawing fence. Lines that do not read are skipped, so a hand-edited or
    /// newer drawing still shows what this version understands.
    pub fn parse(body: &str) -> Self {
        Self::read(body).0
    }

    /// Reads the body of a drawing fence like `parse`, and also says which lines were skipped
    /// because they did not read, counted from 1 within the body.
    pub fn read(body: &str) -> (Self, Vec<usize>) {
        let (mut drawing, unread, _) = Self::read_lines(body);
        drawing.set_height(drawing.height);
        (drawing, unread)
    }

    /// Reads image annotations in pixels. Without a readable image size there is no overlay.
    pub fn overlay(body: &str) -> Option<Self> {
        let (drawing, _, sized) = Self::read_lines(body);
        sized.then_some(drawing)
    }

    fn read_lines(body: &str) -> (Self, Vec<usize>, bool) {
        let mut drawing = Self::new();
        let mut unread = Vec::new();
        let mut sized = false;
        for (index, line) in body.lines().enumerate() {
            let mut words = line.split_whitespace();
            let read = match words.next() {
                Some("size") => {
                    let mut number = || words.next().and_then(|word| word.parse::<f32>().ok()).filter(|value| value.is_finite());
                    match (number(), number()) {
                        (Some(width), Some(height)) => {
                            drawing.width = width.clamp(1., 100_000.);
                            drawing.height = height.clamp(1., 100_000.);
                            sized = true;
                            true
                        }
                        _ => false,
                    }
                }
                Some("image") => Picture::parse(words).map(|picture| drawing.items.push(Item::Picture(picture))).is_some(),
                Some("text") => TextBox::parse(line).map(|text| drawing.items.push(Item::Text(text))).is_some(),
                Some(name) => Item::parse_ink(name, words).map(|item| drawing.items.push(item)).is_some(),
                None => true,
            };
            if !read {
                unread.push(index + 1);
            }
        }
        (drawing, unread, sized)
    }

    /// How many pixels of an annotated image a tool's logical pixel covers, so a pen line shows about
    /// as wide on a large photo as on a small screenshot.
    pub fn unit(&self) -> f32 {
        (self.width.max(self.height) / IMAGE_REFERENCE).max(1.)
    }

    /// The left, top, right and bottom of what an annotated image shows: the image, and the space
    /// around it where notes lie beside it, in whole pixels of the image.
    pub fn frame(&self) -> (f32, f32, f32, f32) {
        let (slack, margin) = (FRAME_SLACK * self.unit(), FRAME_MARGIN * self.unit());
        // How Far the Frame Lies Past a Side That Items Reach `past` It.
        let room = |past: f32| if past > slack { (past + margin).ceil().min(FRAME_REACH) } else { 0. };
        // A Short Text in a Wide Box Takes the Room of the Text.
        let shown = self.items.iter().map(|item| if let Item::Text(text) = item { text.filled() } else { item.bounds() });
        let (left, top, right, bottom) = shown.fold((0_f32, 0_f32, 0_f32, 0_f32), |(left, top, right, bottom), (l, t, r, b)| {
            (left.max(-l), top.max(-t), right.max(r - self.width), bottom.max(b - self.height))
        });
        (0. - room(left), 0. - room(top), self.width + room(right), self.height + room(bottom))
    }

    /// What exports paint behind an annotated image: white paper once notes lie beside it, since ink
    /// needs a light ground, and nothing otherwise.
    pub fn paper(&self) -> Option<[u8; 3]> {
        (self.frame() != (0., 0., self.width, self.height)).then_some([0xff; 3])
    }

    /// A copy of these annotations on a canvas as large as their `frame`, moved so that it starts at
    /// the frame's corner.
    pub fn framed(&self) -> Self {
        let (left, top, right, bottom) = self.frame();
        let mut drawing = self.clone();
        if (left, top) != (0., 0.) {
            for item in &mut drawing.items {
                item.translate(-left, -top);
            }
        }
        (drawing.width, drawing.height) = (right - left, bottom - top);
        drawing
    }

    /// These annotations with their image, the picture named by `hash`, beneath them. The canvas is
    /// the image's size, or larger where notes lie beside it.
    pub fn over(&self, hash: &str) -> Self {
        let (left, top, ..) = self.frame();
        let mut drawing = self.framed();
        drawing.items.insert(
            0,
            Item::Picture(Picture {
                hash: hash.to_owned(),
                x: 0. - left,
                y: 0. - top,
                width: self.width,
                height: self.height,
            }),
        );
        drawing
    }

    /// The fence body that reads back as this drawing.
    pub fn body(&self) -> String {
        let mut body = format!("size {} {}", number(self.width), number(self.height));
        for item in &self.items {
            body.push('\n');
            match item {
                Item::Picture(picture) => picture.write(&mut body),
                Item::Stroke(stroke) => stroke.write(&mut body),
                Item::Shape(shape) => shape.write(&mut body),
                Item::Text(text) => text.write(&mut body),
            }
        }
        body
    }

    /// The whole block text: the body inside a drawing fence.
    pub fn fence(&self) -> String {
        format!("```{LANGUAGE}\n{}\n```", self.body())
    }

    /// The pictures, bottom first.
    pub fn pictures(&self) -> impl Iterator<Item = &Picture> {
        self.items.iter().filter_map(|item| match item {
            Item::Picture(picture) => Some(picture),
            Item::Stroke(_) | Item::Shape(_) | Item::Text(_) => None,
        })
    }

    /// The strokes, bottom first.
    pub fn strokes(&self) -> impl Iterator<Item = &Stroke> {
        self.items.iter().filter_map(|item| match item {
            Item::Stroke(stroke) => Some(stroke),
            Item::Picture(_) | Item::Shape(_) | Item::Text(_) => None,
        })
    }

    /// The drawing as layers to paint bottom first: each picture alone, and each run of ink
    /// between pictures together, so an export can draw a run as one vector image.
    pub fn layers(&self) -> Vec<Layer<'_>> {
        let mut layers = Vec::new();
        for item in &self.items {
            match (item, layers.last_mut()) {
                (Item::Picture(picture), _) => layers.push(Layer::Picture(picture)),
                (_, Some(Layer::Ink(run))) => run.push(item),
                _ => layers.push(Layer::Ink(vec![item])),
            }
        }
        layers
    }

    /// Removes the strokes, shapes and text boxes within `radius` of `at` and reports whether any were removed.
    pub fn erase(&mut self, at: Point, radius: f32) -> bool {
        let before = self.items.len();
        self.items.retain(|item| !item.ink_touches(at, radius));
        self.items.len() != before
    }

    /// The topmost item at `(x, y)`, as an index into `items`: a picture under the point, or a
    /// stroke, shape or text box within `reach` of it.
    pub fn item_at(&self, x: f32, y: f32, reach: f32) -> Option<usize> {
        let at = Point { x, y, pressure: 0.5 };
        self.items.iter().rposition(|item| match item {
            Item::Picture(picture) => x >= picture.x && x <= picture.x + picture.width && y >= picture.y && y <= picture.y + picture.height,
            _ => item.ink_touches(at, reach),
        })
    }

    /// Moves the item at `index` along the stacking order. Forward and Backward step past the
    /// nearest item that overlaps it, since passing one it does not overlap changes nothing on
    /// the canvas. Returns where the item now is, or `None` when nothing moved.
    pub fn arrange(&mut self, index: usize, arrange: Arrange) -> Option<usize> {
        let count = self.items.len();
        if index >= count {
            return None;
        }
        let bounds = self.items[index].bounds();
        let overlaps = |item: &Item| {
            let (l, t, r, b) = item.bounds();
            l <= bounds.2 && r >= bounds.0 && t <= bounds.3 && b >= bounds.1
        };
        let to = match arrange {
            Arrange::Front => count - 1,
            Arrange::Back => 0,
            Arrange::Forward => index + 1 + self.items[index + 1..].iter().position(overlaps)?,
            Arrange::Backward => self.items[..index].iter().rposition(overlaps)?,
        };
        if to == index {
            return None;
        }
        let item = self.items.remove(index);
        self.items.insert(to, item);
        Some(to)
    }

    /// Grows the canvas so every item lies inside it with `margin` to spare, moving
    /// them right and down when some reach past the top or left edge. Returns how far they moved, so
    /// a view can follow them. The canvas never shrinks.
    pub fn grow_to_fit(&mut self, margin: f32) -> (f32, f32) {
        let Some((left, top, right, bottom)) = self
            .items
            .iter()
            .map(Item::bounds)
            .reduce(|(left, top, right, bottom), (l, t, r, b)| (left.min(l), top.min(t), right.max(r), bottom.max(b)))
        else {
            return (0., 0.);
        };
        let shift = ((margin - left).max(0.).ceil(), (margin - top).max(0.).ceil());
        if shift != (0., 0.) {
            for item in &mut self.items {
                item.translate(shift.0, shift.1);
            }
        }
        self.width = (self.width + shift.0).max((right + shift.0 + margin).ceil()).min(100_000_f32.max(self.width));
        self.height = (self.height + shift.1).max((bottom + shift.1 + margin).ceil()).min(MAX_HEIGHT.max(self.height));
        shift
    }

    /// Sets the canvas height, kept within `MIN_HEIGHT` and `MAX_HEIGHT`.
    pub fn set_height(&mut self, height: f32) {
        self.height = height.clamp(MIN_HEIGHT, MAX_HEIGHT);
    }
}

impl Default for Drawing {
    fn default() -> Self {
        Self::new()
    }
}

impl Item {
    fn parse_ink<'a>(name: &str, mut words: impl Iterator<Item = &'a str>) -> Option<Self> {
        let colour = Colour::named(words.next()?)?;
        let width = words.next()?.parse::<f32>().ok().filter(|width| width.is_finite() && *width > 0.)?.min(200.);
        if let Some(tool) = Tool::named(name) {
            let points = words.filter_map(Point::parse).collect::<Vec<_>>();
            return (!points.is_empty()).then_some(Self::Stroke(Stroke { tool, colour, width, points }));
        }
        let kind = ShapeKind::ALL.into_iter().find(|kind| kind.name() == name)?;
        let point = |word: &str| {
            let (x, y) = word.split_once(',')?;
            let (x, y) = (x.parse::<f32>().ok()?, y.parse::<f32>().ok()?);
            (x.is_finite() && y.is_finite()).then_some((x, y))
        };
        let points = words.map(point).collect::<Option<Vec<_>>>()?;
        let &[from, ref through @ .., to] = points.as_slice() else { return None };
        (through.is_empty() || kind.bends()).then(|| {
            let through = through.to_vec();
            Self::Shape(Shape { kind, colour, width, from, through, to })
        })
    }

    /// The closed polygons to fill together with the non-zero rule, their colour and opacity.
    /// Pictures have no ink contours.
    pub fn contours(&self) -> Option<(Contours, Colour, f32)> {
        match self {
            Self::Picture(_) => None,
            Self::Stroke(stroke) => Some((vec![outline(stroke)], stroke.colour, stroke.tool.alpha())),
            Self::Shape(shape) => Some((shape.contours(), shape.colour, 1.)),
            Self::Text(text) => Some((text.contours(), text.colour, 1.)),
        }
    }

    fn ink_touches(&self, at: Point, radius: f32) -> bool {
        match self {
            Self::Picture(_) => false,
            Self::Stroke(stroke) => stroke.touches(at, radius),
            Self::Shape(shape) => shape.touches(at, radius),
            Self::Text(text) => text.touches(at, radius),
        }
    }

    /// The left, top, right and bottom of what the item paints, or of a text box's whole box.
    pub fn bounds(&self) -> (f32, f32, f32, f32) {
        match self {
            Self::Picture(picture) => (picture.x, picture.y, picture.x + picture.width, picture.y + picture.height),
            Self::Shape(shape) => shape
                .contours()
                .into_iter()
                .flatten()
                .fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |(left, top, right, bottom), (x, y)| {
                    (left.min(x), top.min(y), right.max(x), bottom.max(y))
                }),
            Self::Text(text) => text.bounds(),
            Self::Stroke(stroke) => {
                let radius = stroke.max_radius();
                stroke.points.iter().fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |(left, top, right, bottom), point| {
                    (left.min(point.x - radius), top.min(point.y - radius), right.max(point.x + radius), bottom.max(point.y + radius))
                })
            }
        }
    }

    /// Moves the item by `dx` and `dy`.
    pub fn translate(&mut self, dx: f32, dy: f32) {
        match self {
            Self::Picture(picture) => {
                picture.x += dx;
                picture.y += dy;
            }
            Self::Shape(shape) => {
                for (x, y) in [&mut shape.from, &mut shape.to].into_iter().chain(&mut shape.through) {
                    *x = coordinate(*x as f64 + dx as f64);
                    *y = coordinate(*y as f64 + dy as f64);
                }
            }
            Self::Text(text) => text.translate(dx, dy),
            Self::Stroke(stroke) => {
                for point in &mut stroke.points {
                    point.x += dx;
                    point.y += dy;
                }
            }
        }
    }
}

impl Item {
    /// Where the item is resized from, with the place of each handle on the canvas: the points of a line
    /// or an arrow, and the corners and the middles of the sides of what any other item covers.
    pub fn handles(&self) -> Vec<(Handle, (f32, f32))> {
        match self {
            Self::Shape(shape) if shape.kind.bends() => {
                shape.handles().into_iter().enumerate().map(|(index, at)| (Handle::Point(index), at)).collect()
            }
            _ => {
                let bounds = self.bounds();
                Handle::BOX.into_iter().map(|handle| (handle, handle.on(bounds))).collect()
            }
        }
    }

    /// The item after a drag of `handle` by `dx` and `dy`. The side or corner across from the handle
    /// stays where it is.
    ///
    /// The corners of a picture or a stroke keep its proportions, and with `even` so do those of a shape;
    /// a side always stretches alone. A shape can be dragged over to its other side. A text keeps its
    /// size and wraps in the new box, which stays tall enough for it.
    pub fn resized(&self, handle: Handle, (dx, dy): (f32, f32), even: bool) -> Self {
        let mut item = self.clone();
        match &mut item {
            Self::Picture(picture) => {
                let bounds = drag_box(self.bounds(), handle, (dx, dy), Drag::Even);
                (picture.x, picture.y) = (bounds.0, bounds.1);
                (picture.width, picture.height) = (bounds.2 - bounds.0, bounds.3 - bounds.1);
            }
            Self::Shape(shape) => {
                if let Handle::Point(index) = handle {
                    let points = shape.handles();
                    let Some(&(x, y)) = points.get(index) else { return item };
                    let to = (coordinate(x as f64 + dx as f64), coordinate(y as f64 + dy as f64));
                    // Shift Turns a Line to a Step of 45 Degrees, as While It Is Drawn.
                    let to = if even && points.len() == 2 { shape.kind.constrain(points[1 - index], to) } else { to };
                    *shape = shape.drag_handle(index, to);
                    return item;
                }
                let ((x, y), (end_x, end_y)) = (shape.from, shape.to);
                let drawn = (x.min(end_x), y.min(end_y), x.max(end_x), y.max(end_y));
                let (left, top, right, bottom) = drag_box(drawn, handle, (dx, dy), if even { Drag::Even } else { Drag::Over });
                (shape.from, shape.to) = ((left, top), (right, bottom));
            }
            Self::Text(text) => {
                let (across, down) = handle.sides();
                let (left, top, right, bottom) = text.bounds();
                let room = (text.size * LEAST_TEXT).min(right - left);
                let width = (right - left + dx * across as f32).max(room);
                if across != 0 {
                    text.width = width;
                }
                if across < 0 {
                    text.x = right - width;
                }
                if down != 0 {
                    let height = bottom - top + dy * down as f32;
                    // A Box No Taller Than Its Text Goes On Following It.
                    text.least_height = if height > text.text_height() { height } else { 0. };
                }
                if down < 0 {
                    text.y = bottom - text.height();
                }
            }
            Self::Stroke(stroke) => {
                let radius = stroke.max_radius();
                let (left, top, right, bottom) = self.bounds();
                let (l, t, r, b) = drag_box((left, top, right, bottom), handle, (dx, dy), Drag::Even);
                // The Line Keeps Its Width, So Its Middle Is What Is Stretched. A Straight One Has Nothing to Stretch Across.
                let stretch = |at: f32, from: f32, to: f32, new_from: f32, new_to: f32| {
                    let (length, new_length) = (to - from - 2. * radius, (new_to - new_from - 2. * radius).max(0.));
                    if length > 0. { new_from + radius + (at - from - radius) * new_length / length } else { at }
                };
                for point in &mut stroke.points {
                    (point.x, point.y) = (stretch(point.x, left, right, l, r), stretch(point.y, top, bottom, t, b));
                }
            }
        }
        item
    }
}

impl Handle {
    /// The handles of a box, clockwise from its top left corner.
    pub const BOX: [Self; 8] =
        [Self::TopLeft, Self::Top, Self::TopRight, Self::Right, Self::BottomRight, Self::Bottom, Self::BottomLeft, Self::Left];

    /// The sides of a box the handle moves, across and down: -1 for the left or the top one, 1 for the
    /// right or the bottom one, and 0 for neither.
    pub fn sides(self) -> (i8, i8) {
        match self {
            Self::TopLeft => (-1, -1),
            Self::Top => (0, -1),
            Self::TopRight => (1, -1),
            Self::Right => (1, 0),
            Self::BottomRight => (1, 1),
            Self::Bottom => (0, 1),
            Self::BottomLeft => (-1, 1),
            Self::Left => (-1, 0),
            Self::Point(_) => (0, 0),
        }
    }

    /// Where the handle lies on the box (left, top, right, bottom).
    pub fn on(self, (left, top, right, bottom): (f32, f32, f32, f32)) -> (f32, f32) {
        let (across, down) = self.sides();
        let at = |side: i8, from: f32, to: f32| match side {
            -1 => from,
            0 => from.midpoint(to),
            _ => to,
        };
        (at(across, left, right), at(down, top, bottom))
    }
}

impl Arrange {
    /// Every move, in the order a menu lists them.
    pub const ALL: [Self; 4] = [Self::Front, Self::Forward, Self::Backward, Self::Back];

    /// The move's label in the interface, in Title Case.
    pub fn title(self) -> &'static str {
        match self {
            Self::Front => "Bring to Front",
            Self::Forward => "Bring Forward",
            Self::Backward => "Send Backward",
            Self::Back => "Send to Back",
        }
    }

    /// The key that makes the move, as GPUI names it.
    pub fn key(self) -> &'static str {
        match self {
            Self::Front => "home",
            Self::Forward => "pageup",
            Self::Backward => "pagedown",
            Self::Back => "end",
        }
    }
}

impl Picture {
    fn write(&self, out: &mut String) {
        let _ = write!(
            out,
            "image {BLOB_PREFIX}{} {} {} {} {}",
            self.hash,
            number(self.x),
            number(self.y),
            number(self.width),
            number(self.height)
        );
    }

    fn parse<'a>(mut words: impl Iterator<Item = &'a str>) -> Option<Self> {
        let hash = words.next()?.strip_prefix(BLOB_PREFIX)?;
        if !is_hash(hash) {
            return None;
        }
        let mut number = || words.next().and_then(|word| word.parse::<f32>().ok()).filter(|value| value.is_finite());
        let (x, y, width, height) = (number()?, number()?, number()?, number()?);
        (width > 0. && height > 0.).then(|| Self {
            hash: hash.to_owned(),
            x,
            y,
            width: width.min(100_000.),
            height: height.min(100_000.),
        })
    }
}

impl Point {
    fn parse(word: &str) -> Option<Self> {
        let mut parts = word.split(',').map(|part| part.parse::<f32>().ok().filter(|value| value.is_finite()));
        let (x, y) = (parts.next()??, parts.next()??);
        let pressure = parts.next().flatten().unwrap_or(0.5).clamp(0., 1.);
        Some(Self { x, y, pressure })
    }
}

impl Stroke {
    fn write(&self, out: &mut String) {
        let _ = write!(out, "{} {} {}", self.tool.name(), self.colour.name(), number(self.width));
        for point in &self.points {
            let _ = write!(out, " {:.1},{:.1},{:.2}", point.x, point.y, point.pressure);
        }
    }

    /// The radius of the stroke at `pressure`: the half width at middle pressure, thinner below it
    /// and thicker above it; a highlighter is even.
    pub fn radius(&self, pressure: f32) -> f32 {
        match self.tool {
            Tool::Pen => self.width / 2. * (0.4 + 1.2 * pressure.clamp(0., 1.)),
            Tool::Highlighter => self.width / 2.,
        }
    }

    /// The widest the stroke gets, for hit tests.
    fn max_radius(&self) -> f32 {
        self.points.iter().map(|point| self.radius(point.pressure)).fold(0., f32::max)
    }

    /// Whether the stroke passes within `radius` of `at`.
    fn touches(&self, at: Point, radius: f32) -> bool {
        let reach = radius + self.max_radius();
        let reach_squared = reach * reach;
        match self.points.as_slice() {
            [only] => distance_squared(*only, at) <= reach_squared,
            points => points.windows(2).any(|pair| segment_distance_squared(at, pair[0], pair[1]) <= reach_squared),
        }
    }
}

impl Shape {
    fn write(&self, out: &mut String) {
        let _ = write!(out, "{} {} {}", self.kind.name(), self.colour.name(), number(self.width));
        for (x, y) in self.points() {
            let _ = write!(out, " {},{}", number(x), number(y));
        }
    }

    /// Its points in order: `from`, those it curves through, then `to`.
    fn points(&self) -> impl Iterator<Item = (f32, f32)> {
        std::iter::once(self.from).chain(self.through.iter().copied()).chain([self.to])
    }

    /// The point before `to`, from which its last piece is drawn.
    pub fn anchor(&self) -> (f32, f32) {
        self.through.last().copied().unwrap_or(self.from)
    }

    /// The points a line or an arrow is dragged by, in order. A rectangle or an ellipse has none, since it
    /// is resized from its box; see `Item::handles`.
    pub fn handles(&self) -> Vec<(f32, f32)> {
        if self.kind.bends() { self.points().collect() } else { Vec::new() }
    }

    /// Moves one point of a line or an arrow, keeping the others. An unknown index leaves the shape
    /// unchanged.
    pub fn drag_handle(&self, index: usize, to: (f32, f32)) -> Shape {
        let mut shape = self.clone();
        if !self.kind.bends() {
            return shape;
        }
        match index {
            0 => shape.from = to,
            _ if index == self.through.len() + 1 => shape.to = to,
            _ => {
                if let Some(point) = shape.through.get_mut(index - 1) {
                    *point = to;
                }
            }
        }
        shape
    }

    fn contours(&self) -> Contours {
        let radius = self.width / 2.;
        let ((x, y), (end_x, end_y)) = (self.from, self.to);
        match self.kind {
            ShapeKind::Rectangle | ShapeKind::Ellipse => {
                let (left, right) = (x.min(end_x), x.max(end_x));
                let (top, bottom) = (y.min(end_y), y.max(end_y));
                let border = |offset: f32| {
                    if self.kind == ShapeKind::Rectangle {
                        let (l, t, r, b) = (left - offset, top - offset, right + offset, bottom + offset);
                        vec![(l, t), (r, t), (r, b), (l, b)]
                    } else {
                        ellipse((left, top, right, bottom), offset, self.width)
                    }
                };
                let mut contours = vec![border(radius)];
                if left + radius < right - radius && top + radius < bottom - radius {
                    let mut inner = border(-radius);
                    inner.reverse();
                    contours.push(inner);
                }
                contours
            }
            ShapeKind::Line | ShapeKind::Arrow => {
                let mut path = curve(self.points());
                let mut contours = Vec::new();
                let head = if self.kind == ShapeKind::Arrow { arrowhead(&path, 4. * self.width as f64) } else { None };
                if let Some((head, shaft)) = head {
                    contours.push(head);
                    // A Short Arrow Is All Head.
                    let Some((kept, end)) = shaft else { return contours };
                    path.truncate(kept);
                    path.push(end);
                }
                let round_end = contours.is_empty();
                contours.push(ribbon(path.len(), |index| (path[index], radius), round_end));
                contours
            }
        }
    }

    /// Tests the same winding as the fill, also counting points within reach of any edge.
    fn touches(&self, at: Point, radius: f32) -> bool {
        let mut winding = 0;
        for polygon in self.contours() {
            let Some(&(mut x, mut y)) = polygon.last() else { continue };
            for (next_x, next_y) in polygon {
                let (dx, dy) = (next_x as f64 - x as f64, next_y as f64 - y as f64);
                let (px, py) = (at.x as f64 - x as f64, at.y as f64 - y as f64);
                let length = dx * dx + dy * dy;
                let t = if length > 0. { ((px * dx + py * dy) / length).clamp(0., 1.) } else { 0. };
                if (px - t * dx).powi(2) + (py - t * dy).powi(2) <= (radius as f64).powi(2) {
                    return true;
                }
                // Count Crossings of a Ray to the Right Once at Each Vertex.
                if (y > at.y) != (next_y > at.y) && px < py * dx / dy {
                    winding += if next_y > y { 1 } else { -1 };
                }
                (x, y) = (next_x, next_y);
            }
        }
        winding != 0
    }
}

impl ShapeKind {
    /// Every shape in toolbar order.
    pub const ALL: [Self; 4] = [Self::Rectangle, Self::Ellipse, Self::Line, Self::Arrow];

    /// Whether it can curve through points between its ends.
    pub fn bends(self) -> bool {
        matches!(self, Self::Line | Self::Arrow)
    }

    /// The name written in a drawing.
    pub fn name(self) -> &'static str {
        match self {
            Self::Rectangle => "rectangle",
            Self::Ellipse => "ellipse",
            Self::Line => "line",
            Self::Arrow => "arrow",
        }
    }

    /// The shape's label in the interface.
    pub fn title(self) -> &'static str {
        match self {
            Self::Rectangle => "Rectangle",
            Self::Ellipse => "Ellipse",
            Self::Line => "Line",
            Self::Arrow => "Arrow",
        }
    }

    /// Constrains a Shift drag to a square, a circle or the nearest 45 degrees at the same length.
    pub fn constrain(self, from: (f32, f32), to: (f32, f32)) -> (f32, f32) {
        let (x, y) = (from.0 as f64, from.1 as f64);
        let (dx, dy) = (to.0 as f64 - x, to.1 as f64 - y);
        let (dx, dy) = match self {
            Self::Rectangle | Self::Ellipse => {
                let side = dx.abs().max(dy.abs());
                (side.copysign(dx), side.copysign(dy))
            }
            Self::Line | Self::Arrow => {
                // The Slope Halfway to a Diagonal Is tan(22.5°).
                let slope = std::f64::consts::SQRT_2 - 1.;
                let length = dx.hypot(dy);
                if dy.abs() <= dx.abs() * slope {
                    (length.copysign(dx), 0.)
                } else if dx.abs() <= dy.abs() * slope {
                    (0., length.copysign(dy))
                } else {
                    let side = length * std::f64::consts::FRAC_1_SQRT_2;
                    (side.copysign(dx), side.copysign(dy))
                }
            }
        };
        (coordinate(x + dx), coordinate(y + dy))
    }
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Self::Pen => "pen",
            Self::Highlighter => "highlighter",
        }
    }

    fn named(name: &str) -> Option<Self> {
        match name {
            "pen" => Some(Self::Pen),
            "highlighter" => Some(Self::Highlighter),
            _ => None,
        }
    }

    /// How opaque the tool's strokes are.
    pub fn alpha(self) -> f32 {
        match self {
            Self::Pen => 1.,
            Self::Highlighter => HIGHLIGHTER_ALPHA,
        }
    }
}

impl Colour {
    /// Every colour, in the order a palette lists them.
    pub const ALL: [Self; 5] = [Self::Ink, Self::Red, Self::Blue, Self::Green, Self::Amber];

    pub fn name(self) -> &'static str {
        match self {
            Self::Ink => "ink",
            Self::Red => "red",
            Self::Blue => "blue",
            Self::Green => "green",
            Self::Amber => "amber",
        }
    }

    /// The colour's label in the interface, in Title Case.
    pub fn title(self) -> &'static str {
        match self {
            Self::Ink => "Ink",
            Self::Red => "Red",
            Self::Blue => "Blue",
            Self::Green => "Green",
            Self::Amber => "Amber",
        }
    }

    fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|colour| colour.name() == name)
    }

    /// The colour on paper and in the light theme, as RGB.
    pub fn light(self) -> [u8; 3] {
        match self {
            Self::Ink => [0x16, 0x16, 0x16],
            Self::Red => [0xc2, 0x3b, 0x22],
            Self::Blue => [0x2f, 0x5f, 0xa8],
            Self::Green => [0x3c, 0x7d, 0x3f],
            Self::Amber => [0xe0, 0xa1, 0x1b],
        }
    }
}

/// A layer to paint in an export, either a picture or a run of strokes, shapes and text.
#[derive(Debug, PartialEq)]
pub enum Layer<'a> {
    Picture(&'a Picture),
    Ink(Vec<&'a Item>),
}

/* === Public Functions === */

/// The closed shape that draws `stroke`, as points to join in order: the smoothed path offset to
/// its left, a round end, the path offset to its right going back, and a round start.
pub fn outline(stroke: &Stroke) -> Vec<(f32, f32)> {
    let points = smooth(&stroke.points);
    let Some(first) = points.first().copied() else { return Vec::new() };
    if points.len() == 1 {
        let radius = stroke.radius(first.pressure);
        return (0..CAP_SEGMENTS * 2)
            .map(|step| {
                let angle = step as f32 / (CAP_SEGMENTS * 2) as f32 * std::f32::consts::TAU;
                (first.x + radius * angle.cos(), first.y + radius * angle.sin())
            })
            .collect();
    }
    let place = |index: usize| {
        let point = points[index];
        ((point.x as f64, point.y as f64), stroke.radius(point.pressure))
    };
    ribbon(points.len(), place, true)
}

/// The drawing as a PNG at `scale` times its size, in stacking order: pictures with the bytes
/// `picture` finds for their hash and ink in the colours `colour` gives, on `background` or on
/// a transparent canvas. Returns `None` if the canvas exceeds the image decoder's allocation
/// limit or the PNG cannot be written.
pub fn png(
    drawing: &Drawing, scale: f32, colour: impl Fn(Colour) -> [u8; 3], background: Option<[u8; 3]>,
    picture: impl Fn(&str) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    let width = (drawing.width * scale).ceil().max(1.) as u32;
    let height = (drawing.height * scale).ceil().max(1.) as u32;
    image::Limits::default().reserve_buffer(width, height, image::ColorType::Rgba8).ok()?;
    let mut pixmap = Pixmap::new(width, height)?;
    if let Some([r, g, b]) = background {
        pixmap.fill(tiny_skia::Color::from_rgba8(r, g, b, 255));
    }
    let transform = Transform::from_scale(scale, scale);
    for item in &drawing.items {
        match item {
            Item::Picture(placed) => {
                let Some(image) = picture(&placed.hash).and_then(|bytes| decode(&bytes)) else { continue };
                let (sx, sy) = (placed.width / image.width() as f32, placed.height / image.height() as f32);
                let paint = PixmapPaint {
                    quality: FilterQuality::Bicubic,
                    ..PixmapPaint::default()
                };
                let at = transform.pre_translate(placed.x, placed.y).pre_scale(sx, sy);
                pixmap.draw_pixmap(0, 0, image.as_ref(), &paint, at, None);
            }
            Item::Stroke(_) | Item::Shape(_) | Item::Text(_) => {
                let (contours, tint, alpha) = item.contours()?;
                let mut path = PathBuilder::new();
                for polygon in contours {
                    let mut points = polygon.into_iter();
                    let Some((x, y)) = points.next() else { continue };
                    path.move_to(x, y);
                    for (x, y) in points {
                        path.line_to(x, y);
                    }
                    path.close();
                }
                let Some(path) = path.finish() else { continue };
                let [r, g, b] = colour(tint);
                let mut paint = Paint::default();
                paint.set_color_rgba8(r, g, b, (alpha * 255.).round() as u8);
                paint.anti_alias = true;
                pixmap.fill_path(&path, &paint, FillRule::Winding, transform, None);
            }
        }
    }
    pixmap.encode_png().ok()
}

/// The ink in `items` as an SVG the size of `drawing`'s canvas in the light theme's colours.
/// Pictures are skipped because exports place them separately.
pub fn svg(drawing: &Drawing, items: &[&Item]) -> String {
    let mut out = svg_start(drawing);
    for item in items {
        write_ink(&mut out, item, Colour::light);
    }
    out.push_str("</svg>");
    out
}

/// The whole drawing as one SVG document, in stacking order, for saving: pictures embedded with the
/// bytes `picture` finds for their hash, ink in the colours `colour` gives, on `background` or
/// on a transparent canvas. A picture that is missing or does not decode is left out.
pub fn svg_document(
    drawing: &Drawing, colour: impl Fn(Colour) -> [u8; 3], background: Option<[u8; 3]>, picture: impl Fn(&str) -> Option<Vec<u8>>,
) -> String {
    let mut out = svg_start(drawing);
    if let Some([r, g, b]) = background {
        let _ = write!(out, "<rect width=\"100%\" height=\"100%\" fill=\"#{r:02x}{g:02x}{b:02x}\"/>");
    }
    for item in &drawing.items {
        match item {
            Item::Picture(placed) => {
                let Some((kind, bytes)) = picture(&placed.hash).and_then(|bytes| embeddable(bytes)) else { continue };
                let _ = write!(
                    out,
                    "<image x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\" href=\"data:{kind};base64,{}\"/>",
                    number(placed.x),
                    number(placed.y),
                    number(placed.width),
                    number(placed.height),
                    BASE64.encode(bytes),
                );
            }
            Item::Stroke(_) | Item::Shape(_) | Item::Text(_) => write_ink(&mut out, item, &colour),
        }
    }
    out.push_str("</svg>");
    out
}

/// A picture's width and height in pixels as it is shown, turned by its EXIF orientation, read
/// without decoding its pixels.
pub fn picture_size(bytes: impl std::io::BufRead + std::io::Seek) -> Option<(u32, u32)> {
    let mut decoder = image::ImageReader::new(bytes).with_guessed_format().ok()?.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    let sideways = matches!(
        orientation(&mut decoder),
        Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH
    );
    Some(if sideways { (height, width) } else { (width, height) })
}

/// A picture decoded as it is shown, turned by its EXIF orientation.
pub fn decode_picture(bytes: &[u8]) -> Option<image::DynamicImage> {
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_decoder().ok()?;
    image::Limits::default().reserve(decoder.total_bytes()).ok()?;
    let orientation = orientation(&mut decoder);
    let mut image = image::DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    Some(image)
}

/* === Private Functions === */

/// How a picture asks to be turned; one that does not say, or not readably, stays as it is.
fn orientation(decoder: &mut impl image::ImageDecoder) -> Orientation {
    decoder.orientation().unwrap_or(Orientation::NoTransforms)
}

/// The box (left, top, right, bottom) after a drag of `handle` by `dx` and `dy`, still in that order. No
/// side it changes gets shorter than `LEAST_SIDE` or its own length when that is less, unless the box may
/// turn over.
fn drag_box((left, top, right, bottom): (f32, f32, f32, f32), handle: Handle, (dx, dy): (f32, f32), drag: Drag) -> (f32, f32, f32, f32) {
    let (across, down) = handle.sides();
    let (width, height) = (right - left, bottom - top);
    let (mut new_width, mut new_height) = (width + dx * across as f32, height + dy * down as f32);
    if drag == Drag::Even {
        if across != 0 && down != 0 && width > 0. && height > 0. {
            // The Side Dragged Further Decides, and the Longer One Keeps the Box in Reach.
            let longer = width.max(height);
            let scale = (new_width / width).max(new_height / height).max(LEAST_SIDE.min(longer) / longer);
            (new_width, new_height) = (width * scale, height * scale);
        } else {
            (new_width, new_height) = (new_width.max(LEAST_SIDE.min(width)), new_height.max(LEAST_SIDE.min(height)));
        }
    }
    let (x, end_x) = if across < 0 { (right - new_width, right) } else { (left, left + new_width) };
    let (y, end_y) = if down < 0 { (bottom - new_height, bottom) } else { (top, top + new_height) };
    (x.min(end_x), y.min(end_y), x.max(end_x), y.max(end_y))
}

/// Keeps a translated or constrained coordinate finite even at the limits of the stored range.
fn coordinate(value: f64) -> f32 {
    value.clamp(f32::MIN as f64, f32::MAX as f64) as f32
}

/// The ellipse within `(left, top, right, bottom)` moved `offset` outward along its normals, so a line
/// `width` wide between two of them is even all around. Both borders of a line are sampled at the same
/// angles, including the four extrema. Where the inner border folds over itself at the ends of a flat
/// ellipse, the folds wind like the outer one and stay filled. The chord error stays below a tenth of a
/// pixel on a 4000 px image.
fn ellipse((left, top, right, bottom): (f32, f32, f32, f32), offset: f32, width: f32) -> Vec<(f32, f32)> {
    let (left, top, right, bottom, offset) = (left as f64, top as f64, right as f64, bottom as f64, offset as f64);
    let (x, y, across, down) = ((left + right) / 2., (top + bottom) / 2., (right - left) / 2., (bottom - top) / 2.);
    let segments = 4 * (4. * across.max(down) + 2. * width as f64).sqrt().ceil().clamp(8., 256.) as usize;
    (0..segments)
        .map(|step| {
            let (sin, cos) = (step as f64 / segments as f64 * std::f64::consts::TAU).sin_cos();
            let (nx, ny) = (down * cos, across * sin);
            let length = nx.hypot(ny);
            // The Ends of an Ellipse Without Height, and a Mere Point, Have No Normal of Their Own.
            let (nx, ny) = if length > 1e-9 { (nx / length, ny / length) } else { (cos, sin) };
            (coordinate(x + across * cos + nx * offset), coordinate(y + down * sin + ny * offset))
        })
        .collect()
}

/// The opening tag of an SVG document the size of `drawing`'s canvas.
fn svg_start(drawing: &Drawing) -> String {
    let (width, height) = (number(drawing.width), number(drawing.height));
    format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\">")
}

/// Writes all contours of one item as a single filled SVG path.
fn write_ink(out: &mut String, item: &Item, colour: impl Fn(Colour) -> [u8; 3]) {
    let Some((contours, tint, alpha)) = item.contours() else { return };
    if contours.iter().all(Vec::is_empty) {
        return;
    }
    let [r, g, b] = colour(tint);
    out.push_str("<path d=\"");
    for polygon in contours {
        for (index, (x, y)) in polygon.iter().enumerate() {
            let _ = write!(out, "{}{:.2} {:.2}", if index == 0 { "M" } else { "L" }, x, y);
        }
        out.push('Z');
    }
    let _ = write!(out, "\" fill=\"#{r:02x}{g:02x}{b:02x}\" fill-rule=\"nonzero\"");
    if alpha < 1. {
        let _ = write!(out, " fill-opacity=\"{alpha}\"");
    }
    out.push_str("/>");
}

/// A picture's media type and bytes as an SVG viewer reads them: PNG, JPEG and GIF as they are,
/// anything else that decodes written as PNG, and so is a picture its EXIF data turns, which not
/// every viewer does.
fn embeddable(bytes: Vec<u8>) -> Option<(&'static str, Vec<u8>)> {
    let decoder =
        image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format().ok().and_then(|reader| reader.into_decoder().ok());
    let turned = decoder.is_some_and(|mut decoder| orientation(&mut decoder) != Orientation::NoTransforms);
    if turned {
        Some(("image/png", decode(&bytes)?.encode_png().ok()?))
    } else if bytes.starts_with(b"\x89PNG") {
        Some(("image/png", bytes))
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        Some(("image/jpeg", bytes))
    } else if bytes.starts_with(b"GIF8") {
        Some(("image/gif", bytes))
    } else {
        Some(("image/png", decode(&bytes)?.encode_png().ok()?))
    }
}

/// The points eased toward their neighbours, so a hand's jitter does not show; the first and last
/// points stay where they are, so a stroke starts and ends where the pen did.
fn smooth(points: &[Point]) -> Vec<Point> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let mut smoothed = Vec::with_capacity(points.len());
    smoothed.push(points[0]);
    for window in points.windows(3) {
        let (before, point, after) = (window[0], window[1], window[2]);
        let middle = |a: f32, b: f32, c: f32| b + ((a + c) / 2. - b) * SMOOTHING;
        smoothed.push(Point {
            x: middle(before.x, point.x, after.x),
            y: middle(before.y, point.y, after.y),
            pressure: middle(before.pressure, point.pressure, after.pressure),
        });
    }
    smoothed.push(points[points.len() - 1]);
    smoothed
}

/// The closed shape of a line through `count` points, at least one: `at` gives each point and the
/// line's radius there. It starts round, and ends round or, without `round_end`, cut straight.
fn ribbon(count: usize, at: impl Fn(usize) -> (Place, f32), round_end: bool) -> Vec<(f32, f32)> {
    let mut shape = Vec::with_capacity(count * 2 + CAP_SEGMENTS * 2);
    let mut right = Vec::with_capacity(count);
    let (mut start, mut normal) = ((0., 1.), (0., 1.));
    for index in 0..count {
        let (before, after) = (at(index.saturating_sub(1)).0, at((index + 1).min(count - 1)).0);
        let (dx, dy) = (after.0 - before.0, after.1 - before.1);
        let length = dx.hypot(dy);
        // A Point That Does Not Move Keeps the Last Direction.
        if length > f32::EPSILON as f64 {
            normal = (-dy / length, dx / length);
        }
        if index == 0 {
            start = normal;
        }
        let ((x, y), radius) = at(index);
        let (across, down) = (normal.0 * radius as f64, normal.1 * radius as f64);
        shape.push((coordinate(x + across), coordinate(y + down)));
        right.push((coordinate(x - across), coordinate(y - down)));
    }
    let round = |shape: &mut Vec<(f32, f32)>, index: usize, normal: Place| {
        let ((x, y), radius) = at(index);
        cap(shape, (coordinate(x), coordinate(y)), radius, (normal.0 as f32, normal.1 as f32));
    };
    // The End Turns From the Left Side Through the Direction of Travel to the Right Side.
    if round_end {
        round(&mut shape, count - 1, normal);
    }
    shape.extend(right.into_iter().rev());
    // The Start Turns From the Right Side Back Through the Opposite Direction to the Left Side.
    round(&mut shape, 0, (-start.0, -start.1));
    shape
}

/// The smooth path through `points` in order, as points close enough to join with straight lines;
/// two points give the straight line between them. Each piece is a cubic Bezier curve of a centripetal
/// Catmull-Rom spline, which makes no loops or cusps between points at uneven distances. The first and
/// last pieces, which have a neighbour on one side only, are quadratic, so three points give an even arc.
fn curve(points: impl Iterator<Item = (f32, f32)>) -> Vec<Place> {
    let mut knots = points.map(|(x, y)| (x as f64, y as f64)).collect::<Vec<Place>>();
    knots.dedup();
    if knots.len() < 3 {
        return knots;
    }
    let mut path = vec![knots[0]];
    for index in 1..knots.len() {
        let (from, to) = (knots[index - 1], knots[index]);
        let leave = index.checked_sub(2).map(|before| control(knots[before], from, to));
        let arrive = knots.get(index + 1).map(|&after| control(after, to, from));
        let third = ((to.0 - from.0) / 3., (to.1 - from.1) / 3.);
        let (leave, arrive) = match (leave, arrive) {
            (Some(leave), Some(arrive)) => (leave, arrive),
            (Some(leave), None) => (leave, (leave.0 + third.0, leave.1 + third.1)),
            (None, Some(arrive)) => ((arrive.0 - third.0, arrive.1 - third.1), arrive),
            (None, None) => unreachable!("three points give each piece a neighbour"),
        };
        // The Chord Error Stays Below a Tenth of a Pixel on a 4000 px Image.
        let steps = (3. * (to.0 - from.0).hypot(to.1 - from.1).sqrt()).ceil().clamp(8., 256.) as usize;
        path.extend((1..=steps).map(|step| {
            let t = step as f64 / steps as f64;
            let s = 1. - t;
            let at = |a: f64, b: f64, c: f64, d: f64| s * s * s * a + 3. * s * s * t * b + 3. * s * t * t * c + t * t * t * d;
            (at(from.0, leave.0, arrive.0, to.0), at(from.1, leave.1, arrive.1, to.1))
        }));
    }
    path
}

/// The Bezier control point beside `at` on the piece of a centripetal Catmull-Rom spline from `at` to
/// `next`, where the piece on the other side of `at` comes from `before`.
fn control(before: Place, at: Place, next: Place) -> Place {
    let behind = (at.0 - before.0).hypot(at.1 - before.1);
    let ahead = (next.0 - at.0).hypot(next.1 - at.1);
    // The Knots Are Spaced by the Square Roots of the Distances.
    let (a, b) = (behind.sqrt(), ahead.sqrt());
    let blend =
        |before: f64, at: f64, next: f64| (behind * next - ahead * before + (2. * behind + 3. * a * b + ahead) * at) / (3. * a * (a + b));
    (blend(before.0, at.0, next.0), blend(before.1, at.1, next.1))
}

/// The triangle at the end of `path`, `reach` long and half as wide on each side of its tip, and what
/// is left of the path for the shaft: how many of its points to keep, and where it then ends, inside
/// the triangle. No shaft is left when the whole path lies within `reach` of the tip, and there is no
/// triangle when the path starts and ends at one point.
#[allow(clippy::type_complexity)]
fn arrowhead(path: &[Place], reach: f64) -> Option<(Vec<(f32, f32)>, Option<(usize, Place)>)> {
    let (&start, &tip) = (path.first()?, path.last()?);
    let away = |from: Place| (tip.0 - from.0, tip.1 - from.1);
    let far = |from: Place| away(from).0.hypot(away(from).1);
    // The Triangle Points Along the Line From Where the Path Last Comes Within Its Length of the Tip.
    let outside = path.iter().rposition(|&point| far(point) > reach);
    let (base, depth) = match outside {
        Some(index) => (crossing(path[index], path[index + 1], tip, reach), reach),
        None => (start, far(start)),
    };
    // Far From the Origin the Crossing Can Round to the Tip Itself.
    let base = if far(base) > 0. { base } else { path[outside?] };
    let (ux, uy) = (away(base).0 / far(base), away(base).1 / far(base));
    let place = |along: f64, across: f64| (tip.0 - ux * along - uy * across, tip.1 - uy * along + ux * across);
    let head = [place(depth, depth / 2.), tip, place(depth, -depth / 2.)];
    let head = head.map(|(x, y)| (coordinate(x), coordinate(y))).to_vec();
    Some((head, outside.map(|index| (index + 1, place(depth * 0.75, 0.)))))
}

/// Where the segment from `outside` to `inside` enters the circle of `radius` around `centre`.
fn crossing(outside: Place, inside: Place, centre: Place, radius: f64) -> Place {
    let (dx, dy) = (inside.0 - outside.0, inside.1 - outside.1);
    let (fx, fy) = (outside.0 - centre.0, outside.1 - centre.1);
    let (square, half) = (dx * dx + dy * dy, fx * dx + fy * dy);
    let root = (half * half - square * (fx * fx + fy * fy - radius * radius)).max(0.).sqrt();
    let t = ((-half - root) / square).clamp(0., 1.);
    (outside.0 + dx * t, outside.1 + dy * t)
}

/// A half circle of `radius` around `centre`, from the side `normal` points to, through the side
/// it turns to clockwise in screen space, to the opposite side; the end points are left out.
fn cap(shape: &mut Vec<(f32, f32)>, centre: (f32, f32), radius: f32, normal: (f32, f32)) {
    let start = normal.1.atan2(normal.0);
    for step in 1..CAP_SEGMENTS {
        let angle = start - step as f32 / CAP_SEGMENTS as f32 * std::f32::consts::PI;
        shape.push((centre.0 + radius * angle.cos(), centre.1 + radius * angle.sin()));
    }
}

fn distance_squared(a: Point, b: Point) -> f32 {
    (a.x - b.x).powi(2) + (a.y - b.y).powi(2)
}

/// The squared distance from `at` to the segment from `a` to `b`.
fn segment_distance_squared(at: Point, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let length = dx * dx + dy * dy;
    let t = if length > 0. { (((at.x - a.x) * dx + (at.y - a.y) * dy) / length).clamp(0., 1.) } else { 0. };
    let closest = Point {
        x: a.x + t * dx,
        y: a.y + t * dy,
        pressure: 0.,
    };
    distance_squared(at, closest)
}

/// Whether `text` is a blob hash: lowercase hexadecimal SHA-256.
pub fn is_hash(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Pictures in any format the app reads, as a premultiplied pixmap.
fn decode(bytes: &[u8]) -> Option<Pixmap> {
    let image = decode_picture(bytes)?.into_rgba8();
    let (width, height) = image.dimensions();
    let mut pixmap = Pixmap::new(width, height)?;
    for (pixel, target) in image.pixels().zip(pixmap.pixels_mut()) {
        let [r, g, b, a] = pixel.0;
        *target = tiny_skia::ColorU8::from_rgba(r, g, b, a).premultiply();
    }
    Some(pixmap)
}

/// A whole number or a fraction with up to two decimal places.
fn number(value: f32) -> String {
    let text = format!("{value:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn point(x: f32, y: f32) -> Point {
        Point { x, y, pressure: 0.5 }
    }

    fn line(tool: Tool, from: (f32, f32), to: (f32, f32)) -> Stroke {
        Stroke {
            tool,
            colour: Colour::Blue,
            width: 4.,
            points: (0..=10)
                .map(|step| {
                    let t = step as f32 / 10.;
                    point(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t)
                })
                .collect(),
        }
    }

    #[::core::prelude::v1::test]
    fn drawings_read_back_as_written() {
        let mut drawing = Drawing::new();
        drawing.set_height(300.);
        drawing.items.push(Item::Stroke(line(Tool::Pen, (10., 10.), (100., 40.))));
        drawing.items.push(Item::Stroke(Stroke {
            tool: Tool::Highlighter,
            colour: Colour::Amber,
            width: 14.,
            points: vec![Point { x: 5.25, y: 6.5, pressure: 0.75 }],
        }));
        let body = drawing.body();
        assert!(body.starts_with("size 720 300\npen blue 4 10.0,10.0,0.50 "));
        assert!(body.ends_with("\nhighlighter amber 14 5.2,6.5,0.75") || body.ends_with("\nhighlighter amber 14 5.3,6.5,0.75"));
        let read = Drawing::parse(&body);
        assert_eq!(read.height, 300.);
        assert_eq!(read.strokes().count(), 2);
        assert_eq!(read.strokes().next().unwrap().points.len(), 11);
        assert_eq!(read.body(), body);
        assert!(drawing.fence().starts_with("```drawing\nsize 720 300\n"));
    }

    #[::core::prelude::v1::test]
    fn shapes_read_back_in_drag_order_and_need_their_points() {
        let body = "size 100 80\nrectangle red 2.5 90,50 10,10\nellipse ink 4 1,2 3,4\nline blue 1 5.25,6 7,8\narrow amber 2 9,10 11,12";
        let (drawing, unread) = Drawing::read(body);
        assert!(unread.is_empty());
        assert_eq!(drawing.body(), body);
        for (item, kind) in drawing.items.iter().zip(ShapeKind::ALL) {
            assert!(matches!(item, Item::Shape(shape) if shape.kind == kind));
            assert_eq!(kind.title().to_lowercase(), kind.name());
        }
        let (drawing, unread) = Drawing::read(
            "line red 2 1,2\narrow red 2 1,2 3,4 5\nellipse red 2 1,2,3 4,5\nrectangle red 0 1,2 3,4\n\
             rectangle red 2 1,2 3,4 5,6\n             line blue 2 NaN,2 3,4\nline ink inf 1,2 3,4\nline pink 2 1,2 3,4\nline ink 201 1,2 3,4",
        );
        assert_eq!(unread, [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(drawing.body(), "size 720 240\nline ink 200 1,2 3,4");
    }

    #[::core::prelude::v1::test]
    fn closed_shapes_paint_and_erase_only_at_the_border() {
        for kind in ["rectangle", "ellipse"] {
            let mut drawing = Drawing::parse(&format!("size 100 80\n{kind} red 4 90,70 10,10"));
            let bytes = png(&drawing, 1., Colour::light, None, |_| None).unwrap();
            let pixels = image::load_from_memory(&bytes).unwrap().into_rgba8();
            assert_eq!(pixels.get_pixel(50, 40).0[3], 0);
            assert_eq!(pixels.get_pixel(50, 10).0, [0xc2, 0x3b, 0x22, 255]);
            let svg = svg(&drawing, &[&drawing.items[0]]);
            assert_eq!(svg.matches("<path").count(), 1);
            assert_eq!(svg.matches("ZM").count(), 1);
            assert!(svg.contains("fill-rule=\"nonzero\""));
            assert_eq!(svg, svg_document(&drawing, Colour::light, None, |_| None));
            assert_eq!(drawing.items[0].bounds(), (8., 8., 92., 72.));
            assert_eq!(drawing.item_at(50., 40., 2.), None);
            assert!(!drawing.erase(point(50., 40.), 2.));
            assert_eq!(drawing.item_at(50., 6., 1.), None);
            assert_eq!(drawing.item_at(50., 6., 2.), Some(0));
            assert!(drawing.erase(point(50., 10.), 0.));
        }
    }

    #[::core::prelude::v1::test]
    fn a_flat_ellipse_keeps_its_line_width_and_its_hole() {
        let drawing = Drawing::parse("size 420 40\nellipse red 2.5 10,10 410,30");
        let (contours, _, _) = drawing.items[0].contours().unwrap();
        let [outer, inner] = &contours[..] else { panic!("an outer and an inner border") };
        for ((ax, ay), (bx, by)) in outer.iter().zip(inner.iter().rev()) {
            assert!(((ax - bx).hypot(ay - by) - 2.5).abs() < 1e-3);
        }
        let bytes = png(&drawing, 1., Colour::light, None, |_| None).unwrap();
        let pixels = image::load_from_memory(&bytes).unwrap().into_rgba8();
        assert_eq!(pixels.get_pixel(210, 20).0[3], 0);
        assert!(pixels.get_pixel(10, 20).0[3] > 200, "the end where the inner border folds is filled");
        assert_eq!(drawing.item_at(210., 20., 2.), None);
        assert_eq!(drawing.item_at(10., 20., 0.), Some(0));
    }

    #[::core::prelude::v1::test]
    fn arrowheads_scale_with_width_and_stop_at_the_tip() {
        let mut drawing = Drawing::parse("arrow red 4 0,0 100,0\narrow red 8 0,0 100,0\narrow red 8 99,0 100,0");
        for item in &drawing.items {
            let (contours, _, _) = item.contours().unwrap();
            assert!(contours.iter().flatten().any(|&p| p == (100., 0.)));
            assert!(contours.iter().flatten().all(|&(x, _)| x <= 100.));
        }
        let small = drawing.items[0].bounds();
        let large = drawing.items[1].bounds();
        assert!(small.3 > 2.);
        assert_eq!(large.3, 2. * small.3);
        assert_eq!(drawing.item_at(70., 12., 0.), Some(1));
        assert!(drawing.erase(point(70., 12.), 0.));
        assert_eq!(drawing.item_at(70., 12., 0.), None);
        assert_eq!(drawing.arrange(0, Arrange::Forward), Some(1));
        let shift = drawing.grow_to_fit(0.);
        assert_eq!(shift, (-small.0, -small.1));
        assert_eq!(drawing.items[1].bounds().1, 0.);
    }

    #[::core::prelude::v1::test]
    fn lines_and_arrows_curve_through_every_point() {
        let body = "size 400 300\nline red 2 20,200 120,40 220,200 380,60\narrow blue 2 20,200 120,40 220,200 380,60";
        let mut drawing = Drawing::parse(body);
        assert_eq!(drawing.body(), body);
        for (index, item) in drawing.items.iter().enumerate() {
            for (x, y) in [(20., 200.), (120., 40.), (220., 200.), (380., 60.)] {
                assert!(item.ink_touches(point(x, y), 0.1), "{x},{y} lies on item {index}");
            }
            // A Curve Leaves the Straight Line Between Its Points and Turns Without a Corner.
            assert!(!item.ink_touches(point(70., 120.), 4.));
            let (left, top, right, bottom) = item.bounds();
            assert!(left > 10. && top > 30. && right < 390. && bottom < 225., "{:?}", item.bounds());
        }
        let Item::Shape(arrow) = &drawing.items[1] else { panic!("an arrow") };
        assert_eq!(arrow.contours()[0][1], (380., 60.), "the head ends at the last point");
        assert_eq!((arrow.anchor(), arrow.handles().len()), ((220., 200.), 4));
        let dragged = arrow.drag_handle(2, (230., 210.));
        assert_eq!(dragged.through, [(120., 40.), (230., 210.)]);
        assert_eq!((dragged.from, dragged.to), (arrow.from, arrow.to));
        assert_eq!(arrow.drag_handle(3, (1., 2.)).to, (1., 2.));
        assert_eq!(arrow.drag_handle(4, (1., 2.)), *arrow);
        drawing.items[1].translate(5., 10.);
        assert!(drawing.body().ends_with("arrow blue 2 25,210 125,50 225,210 385,70"));
    }

    #[::core::prelude::v1::test]
    fn three_points_give_an_even_arc() {
        let path = curve([(0., 0.), (100., 100.), (200., 0.)].into_iter());
        for (x, y) in path {
            assert!((y - (100. - (x - 100.).powi(2) / 100.)).abs() < 1e-9, "{x},{y} lies on the parabola");
        }
    }

    #[::core::prelude::v1::test]
    fn curves_with_repeated_reversed_and_huge_points_stay_finite() {
        for kind in ["line", "arrow"] {
            for points in
                ["5,5 5,5 5,5", "5,5 9,9 5,5", "10,10 200,10 10,10", "0,0 0,0 90,0 90,0 90,60 90,60", "3e38,-3e38 0,0 -3e38,-3e38"]
            {
                let drawing = Drawing::parse(&format!("{kind} blue 4 {points}"));
                let (contours, _, _) = drawing.items[0].contours().unwrap();
                assert!(!contours.is_empty());
                for polygon in contours {
                    assert!(polygon.len() >= 3);
                    assert!(polygon.iter().all(|(x, y)| x.is_finite() && y.is_finite()), "{kind} {points}");
                }
            }
        }
    }

    #[::core::prelude::v1::test]
    fn lines_are_dragged_by_their_ends() {
        for kind in [ShapeKind::Line, ShapeKind::Arrow] {
            let shape = Shape {
                kind,
                colour: Colour::Ink,
                width: 2.,
                from: (1., 2.),
                through: Vec::new(),
                to: (3., 4.),
            };
            let item = Item::Shape(shape.clone());
            assert_eq!(item.handles(), [(Handle::Point(0), shape.from), (Handle::Point(1), shape.to)]);
            assert_eq!(item.resized(Handle::Point(1), (6., 1.), false), Item::Shape(Shape { to: (9., 5.), ..shape.clone() }));
            assert_eq!(
                item.resized(Handle::Point(0), (-9., 2.5), true),
                Item::Shape(Shape {
                    from: ((3. - 121.25_f64.sqrt()) as f32, 4.),
                    ..shape.clone()
                })
            );
            assert_eq!(item.resized(Handle::Point(2), (6., 1.), false), item);
        }
    }

    #[::core::prelude::v1::test]
    fn every_box_has_eight_handles_that_keep_the_far_side() {
        let drawing = Drawing::parse(&format!(
            "size 720 240\nimage blob:{} 100 50 80 40\nrectangle red 2 100,50 180,90\nellipse red 2 180,90 100,50\npen ink 4 100,50,0.5 140,90,0.5 180,60,0.5\ntext ink 10 100,50 80x40 \"a\"",
            "0".repeat(64)
        ));
        assert_eq!(drawing.items.len(), 5);
        for item in &drawing.items {
            let before = item.bounds();
            let handles = item.handles();
            assert_eq!(handles.iter().map(|(handle, _)| *handle).collect::<Vec<_>>(), Handle::BOX);
            for (handle, at) in handles {
                assert_eq!(at, handle.on(before));
                let (across, down) = handle.sides();
                // Outward by a Fifth on Each Side the Handle Moves.
                let by = (16. * across as f32, 8. * down as f32);
                let after = item.resized(handle, by, false).bounds();
                let sides = [
                    (before.0, after.0, if across < 0 { -16. } else { 0. }),
                    (before.1, after.1, if down < 0 { -8. } else { 0. }),
                    (before.2, after.2, if across > 0 { 16. } else { 0. }),
                    (before.3, after.3, if down > 0 { 8. } else { 0. }),
                ];
                for (before, after, by) in sides {
                    // The Frame of a Stroke Is a Little Larger, So Its Proportions Differ.
                    let slack = if matches!(item, Item::Stroke(_)) { 1.5 } else { 0.01 };
                    assert!((after - before - by).abs() < slack, "{item:?} by {handle:?}: {before} to {after}");
                }
            }
        }
    }

    #[::core::prelude::v1::test]
    fn corners_keep_the_proportions_of_pictures_and_sides_stretch_them() {
        let picture = Drawing::parse(&format!("image blob:{} 100 50 80 40", "0".repeat(64))).items.remove(0);
        let size = |item: &Item| {
            let (left, top, right, bottom) = item.bounds();
            (right - left, bottom - top)
        };
        assert_eq!(size(&picture.resized(Handle::BottomRight, (80., 0.), false)), (160., 80.));
        assert_eq!(size(&picture.resized(Handle::TopLeft, (0., -40.), false)), (160., 80.));
        assert_eq!(size(&picture.resized(Handle::Right, (80., 30.), false)), (160., 40.));
        assert_eq!(size(&picture.resized(Handle::Top, (80., 30.), false)), (80., 16.), "a side is never dragged away");
        assert_eq!(size(&picture.resized(Handle::BottomRight, (-500., -500.), false)), (16., 8.));

        // A Shape Goes Where It Is Dragged, Over to Its Other Side Too, and Shift Keeps It Even.
        let shape = Drawing::parse("rectangle ink 2 100,50 180,90").items.remove(0);
        let ends = |item: Item| if let Item::Shape(shape) = item { (shape.from, shape.to) } else { panic!("still a shape") };
        assert_eq!(ends(shape.resized(Handle::BottomRight, (-100., 10.), false)), ((80., 50.), (100., 100.)));
        assert_eq!(ends(shape.resized(Handle::BottomRight, (80., 10.), true)), ((100., 50.), (260., 130.)));
    }

    #[::core::prelude::v1::test]
    fn a_resized_text_wraps_in_its_box_and_keeps_its_size() {
        let text = |item: Item| if let Item::Text(text) = item { text } else { panic!("still a text") };
        let item = Drawing::parse("text ink 10 100,50 200 \"To and fro the pilgrims washed\"").items.remove(0);
        let line = 10. * TextBox::LINE_HEIGHT;
        assert_eq!(item.bounds(), (100., 50., 300., 50. + line));

        // Narrower, It Takes More Lines and Its Far Side Stays.
        let narrow = text(item.resized(Handle::Left, (130., 40.), false));
        assert_eq!((narrow.x, narrow.width, narrow.size, narrow.y), (230., 70., 10., 50.));
        assert!(narrow.lines().len() > 1 && narrow.least_height == 0.);
        assert_eq!(text(item.resized(Handle::Left, (900., 0.), false)).width, 20.);

        // Taller Than Its Text It Keeps Its Height, and Back at the Text's It Follows It Again.
        let tall = Item::Text(text(item.resized(Handle::Bottom, (0., 37.), false)));
        assert_eq!(tall.bounds(), (100., 50., 300., 87. + line));
        let short = text(tall.resized(Handle::Top, (0., 500.), false));
        assert_eq!((short.least_height, short.y), (0., 87.));
    }

    #[::core::prelude::v1::test]
    fn shift_keeps_the_drag_quadrant_and_snaps_the_direction() {
        for (x, y) in [(1., 1.), (-1., 1.), (-1., -1.), (1., -1.)] {
            let to = (3. * x, 4. * y);
            for kind in [ShapeKind::Rectangle, ShapeKind::Ellipse] {
                assert_eq!(kind.constrain((0., 0.), to), (4. * x, 4. * y));
            }
            for kind in [ShapeKind::Line, ShapeKind::Arrow] {
                let (dx, dy) = kind.constrain((0., 0.), to);
                assert_eq!(dx * x, dy * y);
                assert!(dx * x > 0. && (dx.hypot(dy) - 5.).abs() < 1e-5);
                assert_eq!(kind.constrain((0., 0.), (7. * x, 24. * y)), (0., 25. * y));
                assert_eq!(kind.constrain((0., 0.), (24. * x, 7. * y)), (25. * x, 0.));
            }
        }
    }

    #[::core::prelude::v1::test]
    fn tiny_reversed_and_huge_shapes_have_finite_contours_inside_their_bounds() {
        for kind in ShapeKind::ALL {
            for ends in ["5,5 5,5", "10,20 9,1", "10,20 1,19", "3e38,-3e38 -3e38,3e38"] {
                let mut drawing = Drawing::parse(&format!("{} blue 4 {ends}", kind.name()));
                let item = &drawing.items[0];
                let (contours, _, _) = item.contours().unwrap();
                let (l, t, r, b) = item.bounds();
                if matches!(kind, ShapeKind::Rectangle | ShapeKind::Ellipse) && !ends.contains('e') {
                    assert_eq!(contours.len(), 1, "no inverted hole");
                }
                assert!(!contours.is_empty());
                for polygon in contours {
                    assert!(polygon.len() >= 3);
                    for (x, y) in polygon {
                        assert!(x.is_finite() && y.is_finite());
                        assert!(l <= x && x <= r && t <= y && y <= b);
                    }
                }
                drawing.grow_to_fit(10.);
                let (moved, _, _) = drawing.items[0].contours().unwrap();
                assert!(moved.iter().flatten().all(|(x, y)| x.is_finite() && y.is_finite()));
            }
        }
    }

    #[::core::prelude::v1::test]
    fn unreadable_lines_are_skipped_and_sizes_kept_in_range() {
        let read =
            Drawing::parse("size 400 5\nbrush ink 2 1,1\npen purple 2 1,1\npen ink nan 1,1\npen ink 2 x,y\npen red 3 1,2 3,4,0.9 5,6,7\n");
        assert_eq!((read.width, read.height), (400., MIN_HEIGHT));
        assert_eq!(read.strokes().count(), 1);
        assert_eq!(read.strokes().next().unwrap().points[2].pressure, 1.);
        assert_eq!(Drawing::parse(""), Drawing::new());
    }

    #[::core::prelude::v1::test]
    fn overlays_keep_the_image_size_and_stacking_order() {
        assert_eq!(Drawing::overlay("size NaN 3000\nsize 4000 inf\nsize 2\npen red 12 1,1"), None);
        let small = Drawing::overlay("size 100001 0").unwrap();
        assert_eq!((small.width, small.height), (100_000., 1.));
        let hash = "a".repeat(64);
        let body = format!(
            "bad\nsize 4000 3000\npen red 12 100.5,100,0.55 200,200,0.5\nimage blob:{hash} 10.25 20 30 40\nhighlighter amber 200 500,500"
        );
        let mut drawing = Drawing::overlay(&body).unwrap();
        drawing.grow_to_fit(0.);
        assert_eq!((drawing.width, drawing.height), (4000., 3000.));
        assert_eq!(drawing.strokes().map(|s| s.width).collect::<Vec<_>>(), [12., 200.]);
        assert_eq!(Drawing::overlay(&drawing.body()).unwrap(), drawing);
        let base = "b".repeat(64);
        let over = drawing.over(&base);
        assert_eq!(over.items[1..], drawing.items);
        let picture = over.pictures().next().unwrap();
        assert_eq!(picture.hash, base);
        assert_eq!((picture.x, picture.y, picture.width, picture.height), (0., 0., 4000., 3000.));
        assert_eq!(Drawing::overlay(&over.body()).unwrap(), over);
    }

    #[::core::prelude::v1::test]
    fn notes_beside_an_image_widen_what_it_shows() {
        let hash = "a".repeat(64);
        // A Line Along the Edge Hangs Over a Little, Which Changes Nothing.
        let edge = Drawing::overlay("size 400 300\nhighlighter amber 14 0,0 400,0 400,300").unwrap();
        assert_eq!((edge.frame(), edge.paper()), ((0., 0., 400., 300.), None));
        assert_eq!(edge.over(&hash).items[1..], edge.items);

        // Notes Past the Left and the Bottom Edge Make Room on Those Sides Only.
        let drawing = Drawing::overlay("size 400 300\nrectangle red 2 -99,50 -20,90\narrow ink 2 100,100 100,349").unwrap();
        let (left, top, right, bottom) = drawing.frame();
        assert_eq!((left, top, right), (-116., 0., 400.));
        assert!((365.0..=380.).contains(&bottom), "{bottom}");
        assert_eq!(Drawing::overlay(&drawing.body()).unwrap(), drawing, "places outside the image are kept");
        let over = drawing.over(&hash);
        assert_eq!((over.width, over.height), (516., bottom));
        let picture = over.pictures().next().unwrap();
        assert_eq!((picture.x, picture.y, picture.width, picture.height), (116., 0., 400., 300.));
        assert!(over.items[1..].iter().map(Item::bounds).all(|(l, t, r, b)| l >= 0. && t >= 0. && r <= over.width && b <= over.height));

        // A Short Text on the Image Makes No Room for the Rest of Its Box, and One Beside It Only for Itself.
        let text = |x: f32| Drawing::overlay(&format!("size 400 300\ntext ink 16 {x},100 240 \"Hi\"")).unwrap();
        assert_eq!(text(370.).frame(), (0., 0., 400., 300.));
        let (_, _, right, _) = text(420.).frame();
        assert!((440.0..=460.).contains(&right), "{right}");

        // An Export Has the Room and Its White Paper.
        let bytes = png(&over, 1., Colour::light, drawing.paper(), |_| None).unwrap();
        let image = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(image.dimensions(), (516, bottom as u32));
        assert_eq!(image.get_pixel(3, 3).0, [255; 4]);
        assert_eq!(image.get_pixel(17, 70).0, [0xc2, 0x3b, 0x22, 255]);

        // A Place No Image Reaches Stays Within What Can Be Shown.
        let far = Drawing::overlay("size 400 300\npen red 2 -1e38,1e38").unwrap();
        assert_eq!(far.frame(), (-FRAME_REACH, 0., 400., 300. + FRAME_REACH));
    }

    #[::core::prelude::v1::test]
    fn overlays_export_at_full_resolution() {
        let drawing = Drawing::overlay("size 4000 3000\npen red 12 100,100 200,200").unwrap();
        // Read Only the Header and Skip Resampling a Full Photograph.
        let bytes = png(&drawing, 1., Colour::light, None, |_| None).unwrap();
        let reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
        assert_eq!(reader.into_dimensions().unwrap(), (4000, 3000));
        let huge = Drawing::overlay("size 1e30 1e30").unwrap();
        assert!(png(&huge, 1., Colour::light, None, |_| None).is_none());
    }

    #[::core::prelude::v1::test]
    fn jpeg_orientation_is_applied_before_placement() {
        use image::ImageEncoder as _;

        let mut bytes = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut bytes);
        // Little-Endian TIFF With One Orientation Tag, 6 for a Clockwise Quarter Turn.
        encoder.set_exif_metadata(vec![73, 73, 42, 0, 8, 0, 0, 0, 1, 0, 18, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        let pixels = image::RgbImage::from_fn(16, 8, |x, _| image::Rgb([if x < 8 { 0 } else { 255 }; 3]));
        encoder.encode_image(&pixels).unwrap();
        let image = decode(&bytes).unwrap();
        assert_eq!((image.width(), image.height()), (8, 16));
        assert!(image.pixels().first().unwrap().red() < 10);
        assert!(image.pixels().last().unwrap().red() > 245);
        assert_eq!(picture_size(std::io::Cursor::new(&bytes)), Some((8, 16)));
        let (kind, embedded) = embeddable(bytes).unwrap();
        assert_eq!((kind, picture_size(std::io::Cursor::new(&embedded))), ("image/png", Some((8, 16))));
    }

    #[::core::prelude::v1::test]
    fn reading_names_the_lines_it_skipped() {
        let (read, unread) = Drawing::read("size 400 300\nbrush ink 2 1,1\n\npen ink 2 1,1 3,4\nsize wide\n");
        assert_eq!(read.strokes().count(), 1);
        assert_eq!(unread, vec![2, 5]);
        assert!(Drawing::read(&Drawing::new().body()).1.is_empty());
    }

    #[::core::prelude::v1::test]
    fn canvases_grow_to_hold_their_strokes() {
        let mut drawing = Drawing::new();
        assert_eq!(drawing.grow_to_fit(20.), (0., 0.));
        drawing.items.push(Item::Stroke(line(Tool::Pen, (100., 100.), (200., 120.))));
        assert_eq!(drawing.grow_to_fit(20.), (0., 0.));
        assert_eq!((drawing.width, drawing.height), (WIDTH, HEIGHT), "strokes inside leave the size alone");
        drawing.items.push(Item::Stroke(line(Tool::Pen, (-50., 200.), (900., 400.))));
        let shift = drawing.grow_to_fit(20.);
        assert!(shift.0 >= 72. && shift.1 == 0., "{shift:?}");
        assert!(drawing.width >= 900. + shift.0 + 20.);
        assert!(drawing.height >= 420.);
        assert!(drawing.strokes().flat_map(|stroke| &stroke.points).all(|point| point.x >= 20.));
        assert_eq!(drawing.strokes().next().unwrap().points[0].x, 100. + shift.0, "every stroke moves together");
    }

    #[::core::prelude::v1::test]
    fn the_eraser_removes_only_strokes_it_touches() {
        let mut drawing = Drawing::new();
        drawing.items.push(Item::Stroke(line(Tool::Pen, (0., 0.), (100., 0.))));
        drawing.items.push(Item::Stroke(line(Tool::Pen, (0., 50.), (100., 50.))));
        assert!(!drawing.erase(point(50., 25.), 5.));
        assert!(drawing.erase(point(50., 47.), 2.));
        assert_eq!(drawing.strokes().count(), 1);
        assert_eq!(drawing.strokes().next().unwrap().points[0].y, 0.);
    }

    #[::core::prelude::v1::test]
    fn outlines_surround_the_stroke_with_round_ends() {
        let stroke = line(Tool::Pen, (0., 0.), (100., 0.));
        let shape = outline(&stroke);
        assert_eq!(shape.len(), 11 * 2 + (CAP_SEGMENTS - 1) * 2);
        let radius = stroke.radius(0.5);
        assert!((radius - 2.).abs() < 1e-4);
        let (min_x, max_x) = shape.iter().fold((f32::MAX, f32::MIN), |(low, high), (x, _)| (low.min(*x), high.max(*x)));
        let (min_y, max_y) = shape.iter().fold((f32::MAX, f32::MIN), |(low, high), (_, y)| (low.min(*y), high.max(*y)));
        assert!(min_x < -1.5 && max_x > 101.5, "the ends are round: {min_x} {max_x}");
        assert!((min_y + radius).abs() < 1e-3 && (max_y - radius).abs() < 1e-3);
        // A Single Point Is a Dot.
        let dot = Stroke {
            points: vec![point(5., 5.)],
            ..stroke.clone()
        };
        assert_eq!(outline(&dot).len(), CAP_SEGMENTS * 2);
        // Pressure Thins and Thickens a Pen but Not a Highlighter.
        assert!(stroke.radius(0.1) < stroke.radius(0.9));
        let highlighter = line(Tool::Highlighter, (0., 0.), (1., 1.));
        assert_eq!(highlighter.radius(0.1), highlighter.radius(0.9));
    }

    #[::core::prelude::v1::test]
    fn pictures_read_back_grow_the_canvas_and_rasterize() {
        let hash = "a".repeat(64);
        let body = format!("size 300 100\nimage blob:{hash} -20 10 100 50\nimage blob:nothex 0 0 10 10\nimage blob:{hash} 0 0 0 10");
        let mut drawing = Drawing::parse(&body);
        assert_eq!(drawing.pictures().count(), 1, "bad hashes and empty sizes are skipped");
        assert_eq!(Drawing::parse(&drawing.body()), drawing);
        assert!(drawing.body().contains(&format!("image blob:{hash} -20 10 100 50")));
        assert_eq!(drawing.item_at(0., 30., 0.), Some(0));
        assert_eq!(drawing.item_at(200., 30., 0.), None);
        assert_eq!(drawing.grow_to_fit(10.), (30., 0.));
        assert_eq!(drawing.pictures().next().unwrap().x, 10.);

        // A Red Picture Shows Where It Is Placed.
        let mut red = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut red), image::ImageFormat::Png)
            .unwrap();
        let png = png(&drawing, 1., Colour::light, Some([255, 255, 255]), |found| (found == hash).then(|| red.clone())).unwrap();
        let shown = image::load_from_memory(&png).unwrap().into_rgba8();
        assert_eq!(shown.get_pixel(50, 30).0, [255, 0, 0, 255]);
        assert_eq!(shown.get_pixel(200, 30).0, [255, 255, 255, 255]);
    }

    #[::core::prelude::v1::test]
    fn drawings_rasterize_and_write_svg() {
        let mut drawing = Drawing::new();
        drawing.items.push(Item::Stroke(line(Tool::Pen, (10., 10.), (200., 100.))));
        drawing.items.push(Item::Stroke(line(Tool::Highlighter, (10., 100.), (200., 10.))));
        let png = png(&drawing, 2., Colour::light, Some([255, 255, 255]), |_| None).expect("rasterizes");
        assert_eq!(&png[1..4], b"PNG");
        let svg = svg(&drawing, &drawing.items.iter().collect::<Vec<_>>());
        assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"720\" height=\"240\""));
        assert_eq!(svg.matches("<path").count(), 2);
        assert!(svg.contains("fill=\"#2f5fa8\" fill-rule=\"nonzero\" fill-opacity=\"0.35\""));
    }

    #[::core::prelude::v1::test]
    fn old_drawings_keep_pictures_under_strokes_and_new_ones_keep_their_order() {
        let hash = "b".repeat(64);
        let old = format!("size 300 100\nimage blob:{hash} 0 0 100 50\npen ink 2 10.0,10.0,0.50 90.0,40.0,0.50");
        let drawing = Drawing::parse(&old);
        assert!(matches!(drawing.items[..], [Item::Picture(_), Item::Stroke(_)]));
        assert_eq!(drawing.body(), old, "an old drawing writes back unchanged");
        let stacked = format!("size 300 100\npen ink 2 10.0,10.0,0.50 90.0,40.0,0.50\nimage blob:{hash} 0 0 100 50");
        let drawing = Drawing::parse(&stacked);
        assert!(matches!(drawing.items[..], [Item::Stroke(_), Item::Picture(_)]));
        assert_eq!(drawing.body(), stacked);
        assert_eq!(drawing.item_at(50., 25., 2.), Some(1), "the picture on top is hit first");
        assert_eq!(drawing.item_at(250., 90., 2.), None);
    }

    #[::core::prelude::v1::test]
    fn arranging_moves_past_overlapping_items_only() {
        let mut drawing = Drawing::new();
        let picture = |x: f32| {
            Item::Picture(Picture {
                hash: "c".repeat(64),
                x,
                y: 0.,
                width: 50.,
                height: 50.,
            })
        };
        // 0 and 2 Overlap; 1 Is Far Away.
        drawing.items = vec![picture(0.), picture(500.), picture(20.), Item::Stroke(line(Tool::Pen, (10., 10.), (40., 40.)))];
        let x = |drawing: &Drawing| drawing.items.iter().map(|item| item.bounds().0.round()).collect::<Vec<_>>();
        assert_eq!(drawing.arrange(0, Arrange::Forward), Some(2), "Forward skips the picture it does not overlap");
        assert_eq!(x(&drawing), [500., 20., 0., 8.]);
        assert_eq!(drawing.arrange(0, Arrange::Forward), None, "nothing above overlaps the far picture");
        assert_eq!(drawing.arrange(2, Arrange::Backward), Some(1));
        assert_eq!(x(&drawing), [500., 0., 20., 8.]);
        assert_eq!(drawing.arrange(3, Arrange::Back), Some(0));
        assert_eq!(x(&drawing), [8., 500., 0., 20.]);
        assert_eq!(drawing.arrange(0, Arrange::Back), None);
        assert_eq!(drawing.arrange(0, Arrange::Front), Some(3));
        assert_eq!(drawing.arrange(3, Arrange::Front), None);
        assert_eq!(drawing.arrange(9, Arrange::Front), None);
        assert_eq!(Drawing::parse(&drawing.body()), drawing, "the order is stored");
    }

    #[::core::prelude::v1::test]
    fn exports_paint_in_stacking_order() {
        let hash = "d".repeat(64);
        let body = format!("size 100 100\npen ink 2 0,0 10,10\nline red 2 0,0 10,10\nimage blob:{hash} 0 0 100 100\npen blue 2 0,0 10,10");
        let drawing = Drawing::parse(&body);
        let layers = drawing.layers();
        assert!(matches!(&layers[..], [Layer::Ink(two), Layer::Picture(_), Layer::Ink(one)]
            if matches!(two.as_slice(), [Item::Stroke(_), Item::Shape(_)]) && one.len() == 1));
        let ink = svg(&drawing, &drawing.items.iter().collect::<Vec<_>>());
        assert_eq!(ink.matches("<path").count(), 3);
        assert!(!ink.contains("<image"));

        // A Picture Brought Over a Stroke Covers It, and a Stroke Over a Picture Shows.
        let mut red = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut red), image::ImageFormat::Png)
            .unwrap();
        let covered = Drawing::parse(&format!("size 100 100\npen ink 6 10,50 90,50\nimage blob:{hash} 0 0 100 100"));
        let shown = Drawing::overlay("size 100 100\npen ink 6 10,50 90,50").unwrap().over(&hash);
        let pixel = |drawing: &Drawing| {
            let png = png(drawing, 1., Colour::light, None, |_| Some(red.clone())).unwrap();
            image::load_from_memory(&png).unwrap().into_rgba8().get_pixel(50, 50).0
        };
        assert_eq!(pixel(&covered), [255, 0, 0, 255]);
        assert_eq!(pixel(&shown), [0x16, 0x16, 0x16, 255]);
    }
    #[::core::prelude::v1::test]
    fn whole_drawings_save_as_svg_with_their_pictures_in_order() {
        let hash = "e".repeat(64);
        let mut red = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut red), image::ImageFormat::Png)
            .unwrap();
        let drawing = Drawing::parse(&format!(
            "size 100 80\npen ink 6 10,50 90,50\nimage blob:{hash} 5 5 40 20\nimage blob:{} 0 0 9 9",
            "f".repeat(64)
        ));
        let svg = svg_document(&drawing, |_| [1, 2, 3], Some([255, 255, 255]), |found| (found == hash).then(|| red.clone()));
        assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100\" height=\"80\""));
        assert!(svg.contains("<rect width=\"100%\" height=\"100%\" fill=\"#ffffff\"/>"));
        assert_eq!(svg.matches("<image").count(), 1, "a missing picture is left out");
        assert!(svg.contains("x=\"5\" y=\"5\" width=\"40\" height=\"20\" preserveAspectRatio=\"none\" href=\"data:image/png;base64,iVBOR"));
        assert!(svg.find("<path").unwrap() < svg.find("<image").unwrap(), "the stroke stays under the picture");
        assert!(svg.contains("fill=\"#010203\""));
        assert!(svg_document(&drawing, Colour::light, None, |_| None).find("<rect").is_none(), "no background is transparent");
    }
}
