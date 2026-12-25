/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// How a drawing looks: its strokes and shapes as filled polygons, its text as shaped lines and its
// pictures decoded, each made once and kept while it is shown, and how they are painted.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::later::Later;
use crate::theme::{Palette, SANS};
use kastalia_ink::{Colour, Drawing, Item, Line, Mark, Marks, TextBox};
use kastalia_runtime::BlobStore;

/* === Constants === */

/// How many drawings at rest keep their outlines between frames.
const CACHE_LIMIT: usize = 64;

/// How many pictures stay decoded for painting.
const PICTURE_LIMIT: usize = 64;

/// The longest side a picture is decoded at; larger ones are scaled down for the screen.
const PICTURE_SIDE: u32 = 2048;

/// What starts the cache key of an image's annotations.
const ANNOTATIONS: &str = "annotations\n";

/* === Macros === */

/* === Type Aliases === */

/// The closed polygons of an item in canvas pixels, filled together, with their colour and opacity.
pub(super) type Contours = (Vec<Vec<(f32, f32)>>, Colour, f32);

/// Where a canvas was when a path was built for it, its corner and its scale, and the path.
type Painted = (Point<Pixels>, f32, Option<gpui_kit::Path>);

/* === Structs === */

/// A drawing ready to paint: how each of its items looks.
#[derive(Debug)]
pub struct Inked {
    pub drawing: Drawing,
    pub(super) looks: Vec<Look>,

    /// The lines of the fence body that did not read, counted from 1, so the block can say so.
    pub unread: Vec<usize>,
}

/// The filled polygons of a stroke or shape, and the path they were last painted as.
#[derive(Debug)]
pub(super) struct Filled {
    shape: Contours,
    painted: RefCell<Option<Painted>>,
}

/// Drawings at rest, outlined once per text and kept while they are shown, and the pictures on
/// them, decoded once per blob in the background.
#[derive(Default)]
pub struct Inks {
    inked: RefCell<HashMap<String, Rc<Inked>>>,
    pictures: Later<String, Option<Arc<RenderImage>>>,
}

/// A line of a text box shaped by the app's text system: the byte of the text it starts at, the top left
/// corner of its first character, and how far below the top of the line its glyphs are painted.
pub(super) struct PlacedRow {
    pub(super) line: ShapedLine,
    pub(super) start: usize,
    pub(super) corner: Point<Pixels>,
    down: Pixels,
}

/// A line of a text box ready to paint: its text and the byte it starts at, how many bytes of it look alike, and how far right of
/// the box's left side it starts, in canvas pixels.
#[derive(Clone, Debug)]
pub(super) struct Row {
    text: SharedString,
    start: usize,
    runs: Vec<(usize, Marks)>,
    indent: f32,
}

/* === Enums === */

/// How an item is painted: a picture from its image, a stroke or shape as filled polygons, and a
/// text box as its lines.
#[derive(Clone, Debug)]
pub(super) enum Look {
    Picture,
    Filled(Rc<Filled>),
    Lines(Vec<Row>),
}

/* === Traits === */

/* === Implementations === */

impl Inked {
    pub(super) fn new(drawing: Drawing) -> Self {
        Self::with_unread(drawing, Vec::new())
    }

    fn with_unread(drawing: Drawing, unread: Vec<usize>) -> Self {
        let looks = drawing.items.iter().map(Look::of).collect();
        Self { drawing, looks, unread }
    }

    /// `drawing`, which comes from this one by adding, changing or removing items: the items they share
    /// keep their looks, so the end of a stroke prepares only that stroke.
    pub(super) fn followed_by(&self, drawing: Drawing) -> Self {
        let before = &self.drawing.items;
        let removed = before.len().saturating_sub(drawing.items.len());
        let mut at = 0;
        let looks = drawing.items.iter().map(|item| {
            let ahead = before.iter().skip(at).take(removed + 1).position(|before| before == item);
            at += ahead.unwrap_or(0) + 1;
            ahead.and_then(|_| self.looks.get(at - 1)).cloned().unwrap_or_else(|| Look::of(item))
        });
        let looks = looks.collect();
        Self { drawing, looks, unread: Vec::new() }
    }

    /// The same drawing with the item at `index` replaced, so a drag prepares only what it changes.
    pub(super) fn with_item(&self, index: usize, item: Item) -> Self {
        let (mut drawing, mut looks) = (self.drawing.clone(), self.looks.clone());
        looks[index] = Look::of(&item);
        drawing.items[index] = item;
        Self { drawing, looks, unread: Vec::new() }
    }
}

impl Look {
    pub(super) fn of(item: &Item) -> Self {
        match item {
            Item::Text(text) => Self::Lines(text.lines().into_iter().map(|line| Row::of(text, line)).collect()),
            item => item.contours().map_or(Self::Picture, |shape| Self::Filled(Rc::new(Filled { shape, painted: RefCell::default() }))),
        }
    }
}

impl Filled {
    /// The path of the polygons on a canvas whose corner is at `origin`, `scale` window pixels to one of
    /// its own, as `to_window` places them. It is kept until the canvas moves, so while one stroke is
    /// drawn the others are not built again.
    fn path(&self, origin: Point<Pixels>, scale: f32, to_window: impl Fn(f32, f32) -> Point<Pixels>) -> Option<gpui_kit::Path> {
        let mut painted = self.painted.borrow_mut();
        if painted.as_ref().is_none_or(|(at, size, _)| (*at, *size) != (origin, scale)) {
            *painted = Some((origin, scale, path_of(&self.shape.0, to_window)));
        }
        painted.as_ref().and_then(|(_, _, path)| path.clone())
    }
}

impl Row {
    fn of(text: &TextBox, line: Line) -> Self {
        Self {
            indent: text.indent(&line),
            runs: line.runs().into_iter().map(|(run, marks)| (run.len(), marks)).collect(),
            start: line.start,
            text: line.text.into(),
        }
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

    /// The picture stored as `hash`, decoded for painting; `None` while it is decoded, and `Some(None)`
    /// when it is missing or unreadable.
    pub fn picture(&self, hash: &str) -> Option<Option<Arc<RenderImage>>> {
        self.pictures.get(&hash.to_owned())
    }

    /// Decodes the pictures the last frame was missing, from `blobs`.
    pub fn start(&self, blobs: Arc<dyn BlobStore>, cx: &mut Context<Outliner>) {
        let decode = move |hash: &String| blobs.get(hash).ok().and_then(|bytes| decode_picture(&bytes));
        self.pictures.start(|this| &this.drawing.inks.pictures, decode, cx);
    }

    /// Starts a frame, and frees the atlas space of pictures no longer shown.
    pub fn release(&self, window: &mut Window) {
        for image in self.pictures.next_frame(PICTURE_LIMIT).into_iter().flatten() {
            window.drop_image(image).ok();
        }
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

/// A colour as 8-bit RGB.
pub(crate) fn rgb(colour: Hsla) -> [u8; 3] {
    let rgba = Rgba::from(colour);
    [rgba.r, rgba.g, rgba.b].map(|channel| (channel.clamp(0., 1.) * 255.).round() as u8)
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

/// Paints the stroke, shape or text box `item` as its `look` within `bounds`, its canvas points placed
/// by `to_window` at `scale`, over the `image` it annotates, if any. Pictures are left out.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_ink(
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
        (_, Look::Filled(filled)) => {
            let Some(path) = filled.path(to_window(0., 0.), scale, to_window) else { return };
            let (_, colour, alpha) = &filled.shape;
            on_grounds(window, bounds, image, reach.dilate(px(1.)), *colour, palette, |window, annotates| {
                window.paint_path(path.clone(), ink(*colour, annotates, palette).opacity(*alpha));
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
pub(super) fn on_grounds(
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

/// The colour `colour` paints: the theme's, or the fixed one on an image, which looks the same in
/// every theme.
pub(super) fn ink(colour: Colour, annotates: bool, palette: &Palette) -> Hsla {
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

/// The path that fills `polygons`, their canvas points placed by `to_window`.
pub(super) fn path_of(polygons: &[Vec<(f32, f32)>], to_window: impl Fn(f32, f32) -> Point<Pixels>) -> Option<gpui_kit::Path> {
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
    path.build().ok()
}

/// Shapes the `rows` of a text box in `colour` and places them in the window.
pub(super) fn place_rows(
    window: &Window, text: &TextBox, rows: &[Row], scale: f32, colour: Hsla, to_window: impl Fn(f32, f32) -> Point<Pixels>,
) -> Vec<PlacedRow> {
    let line_height = text.size * TextBox::LINE_HEIGHT * scale;
    // On a Whole Device Pixel, So Text Is as Sharp Here as Elsewhere.
    let pixels = window.scale_factor();
    let snap = |at: Pixels| px((f32::from(at) * pixels).round() / pixels);
    let corner = to_window(text.x, text.text_top());
    let corner = point(snap(corner.x), snap(corner.y));
    let shape = |line: SharedString, runs: &[(usize, Marks)]| {
        let runs = runs.iter().map(|&(len, marks)| {
            let style = highlight(marks, text.size * scale);
            TextRun {
                len,
                font: Font {
                    features: kerned(),
                    weight: style.font_weight.unwrap_or_default(),
                    style: style.font_style.unwrap_or_default(),
                    ..font(SANS)
                },
                color: colour,
                background_color: None,
                underline: style.underline,
                strikethrough: style.strikethrough,
            }
        });
        window.text_system().shape_line(line, px(text.size * scale), &runs.collect::<Vec<_>>(), None)
    };
    // The Baseline Lies Half This Far Below the Middle of a Line. A Font That Stands in for a Character
    // Roboto Lacks Would Move It, So Every Line Keeps That of Roboto Alone, as the Exports Do.
    let below = |line: &ShapedLine| line.ascent - line.descent;
    let roboto = below(&shape("x".into(), &[(1, Marks::default())]));
    let placed = rows.iter().enumerate().map(|(index, row)| {
        let line = shape(row.text.clone(), &row.runs);
        PlacedRow {
            start: row.start,
            corner: point(corner.x + px(row.indent * scale), corner.y + px(index as f32 * line_height)),
            down: (roboto - below(&line)) / 2.,
            line,
        }
    });
    placed.collect()
}

/// How the app draws text with `marks` at `size` window pixels, in a text box and in the field it is typed
/// in. The lines under and through text are as thick as in the outlines exports fill.
pub(super) fn highlight(marks: Marks, size: f32) -> HighlightStyle {
    let thickness = px(size * TextBox::RULE);
    HighlightStyle {
        font_weight: marks.has(Mark::Bold).then_some(FontWeight::BOLD),
        font_style: marks.has(Mark::Italic).then_some(FontStyle::Italic),
        underline: marks.has(Mark::Underline).then_some(UnderlineStyle { thickness, color: None, wavy: false }),
        strikethrough: marks.has(Mark::Strike).then_some(StrikethroughStyle { thickness, color: None }),
        ..HighlightStyle::default()
    }
}

/// The features of a text box's font. Windows kerns no text unless asked, while `TextBox` measures and
/// exports it kerned, so its lines would break elsewhere on screen.
pub(super) fn kerned() -> FontFeatures {
    FontFeatures(Arc::new(vec![("kern".to_owned(), 1)]))
}

/* === Private Functions === */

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

/// Paints the `rows` of a text box with the app's text system, at the size and in the places the
/// outlines of its exports have.
#[allow(clippy::too_many_arguments)]
fn paint_text(
    window: &mut Window, text: &TextBox, rows: &[Row], scale: f32, annotates: bool, palette: &Palette,
    to_window: impl Fn(f32, f32) -> Point<Pixels>, cx: &mut App,
) {
    let height = px(text.size * TextBox::LINE_HEIGHT * scale);
    for row in place_rows(window, text, rows, scale, ink(text.colour, annotates, palette), to_window) {
        if row.line.len() > 0 {
            let origin = point(row.corner.x, row.corner.y + row.down);
            row.line.paint(origin, height, gpui_kit::TextAlign::Left, None, window, cx).ok();
        }
    }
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
    fn a_change_keeps_the_looks_of_the_other_items() {
        let line = |at: usize| format!("pen ink 2 {at},1 {at},50");
        let drawing = |lines: &[usize]| {
            let lines: Vec<String> = lines.iter().map(|at| line(*at)).collect();
            Drawing::parse(&format!("size 300 100\n{}", lines.join("\n")))
        };
        let same = |a: &Inked, at: usize, b: &Inked, to: usize| match (&a.looks[at], &b.looks[to]) {
            (Look::Filled(a), Look::Filled(b)) => Rc::ptr_eq(a, b),
            _ => false,
        };
        let first = Inked::new(drawing(&[1, 2, 3, 4]));
        let added = first.followed_by(drawing(&[1, 2, 3, 4, 5]));
        assert!((0..4).all(|at| same(&first, at, &added, at)));
        let erased = added.followed_by(drawing(&[1, 3, 5]));
        assert!(same(&added, 0, &erased, 0) && same(&added, 2, &erased, 1) && same(&added, 4, &erased, 2));
        let changed = erased.followed_by(drawing(&[1, 9, 5]));
        assert!(same(&erased, 0, &changed, 0) && !same(&erased, 1, &changed, 1) && same(&erased, 2, &changed, 2));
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
