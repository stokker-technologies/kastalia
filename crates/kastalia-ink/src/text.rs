/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Text boxes on drawings.
//
//     text red 16 10,10 200 "The spring, \"here\""
//
// A text line names its colour and size, its top left corner, its width and its text. The text is
// quoted like a JSON string, so it stays on one line; backticks are written as `\u0060`, so no text
// can close the fence around the drawing.
//
//     text red 16 10,10 200x80 center middle "The " bold italic "spring" " here"
//
// A box taller than its text gives its height after its width. `center` or `right` aligns the lines
// across the box, `middle` or `bottom` places them down it. A text with formatting is written in
// parts, each quoted with its marks before it: `bold`, `italic`, `underline` and `strike`.
//
// `TextBox::lines` breaks the text the way the app's own text fields do, so text does not move when
// the field it was typed in closes: at the places Unicode allows, mostly after spaces and hyphens,
// and inside a word only when the word alone is too wide. The space after a word counts toward the
// width of its line.
//
// Text is measured and outlined with the bundled Roboto. A character it lacks comes from an
// installed font that has it, and is left out when none does, so such text can look different on
// another machine. Exports fill the outlines and need no font.
//
// Layouts are kept, because a drawing asks for the bounds of its items each time it is painted.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::mem;
use std::ops::Range;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};

// Third Party Imports
use fontdb::{Database, FaceInfo, Family, ID, Query, Stretch, Style, Weight};
use rustybuzz::ttf_parser::{self, GlyphId, OutlineBuilder};
use rustybuzz::{Direction, Face, UnicodeBuffer, Variation};
use unicode_bidi::{BidiInfo, Level};
use unicode_segmentation::UnicodeSegmentation as _;

// Local Imports
use crate::{Colour, Contours, Point, coordinate, number};

/* === Constants === */

/// The smallest and largest text, in logical pixels.
const MIN_SIZE: f32 = 1.;
const MAX_SIZE: f32 = 2000.;

/// The narrowest and widest box, in logical pixels.
const MIN_WIDTH: f32 = 0.01;
const MAX_WIDTH: f32 = 100_000.;

const ROBOTO: &[u8] = include_bytes!("../../../assets/fonts/roboto.ttf");
const ROBOTO_ITALIC: &[u8] = include_bytes!("../../../assets/fonts/roboto-italic.ttf");

/// The weight of bold text.
const BOLD: f32 = 700.;

/// How many faces Roboto has here: upright and italic, regular and bold. See `own_face`.
const OWN_FACES: usize = 4;

/// Where GPUI draws the top of a line under and through text, below the baseline in parts of the text
/// size, so exports show it where the app does: 0.618 of Roboto's descent, and half way up its ascent.
const UNDERLINE: f32 = 0.151;
const STRIKE: f32 = -0.264;

/// The fonts asked first for a character Roboto lacks, so text looks alike on machines of a kind.
const FALLBACKS: [&str; 9] = [
    "Segoe UI",
    "Segoe UI Symbol",
    "Helvetica Neue",
    "Arial Unicode MS",
    "Noto Sans",
    "Noto Sans Symbols",
    "DejaVu Sans",
    "Liberation Sans",
    "Arial",
];

/// Fonts that map every character to a box or to nothing.
const PLACEHOLDERS: [&str; 4] = [".LastResort", "LastResort", "Last Resort", "Adobe Blank"];

/// How far a flattened curve may lie from the real one, as a part of the text size.
const TOLERANCE: f32 = 0.001;

/// How many bytes of text the newer half of the kept layouts may hold.
const KEPT_BYTES: usize = 64 * 1024;

/// How many choices of a fallback font are kept.
const KEPT_CHOICES: usize = 4096;

static FONTS: LazyLock<Mutex<Fonts>> = LazyLock::new(|| Mutex::new(Fonts::new(None)));

static LAYOUTS: LazyLock<Mutex<Layouts>> = LazyLock::new(Mutex::default);

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Text in a box: `x` and `y` are its top left corner, and lines wrap at `width`, in logical pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct TextBox {
    pub colour: Colour,

    /// The font size, taken as 1 to 2000.
    pub size: f32,
    pub x: f32,
    pub y: f32,
    pub width: f32,

    /// The least height of the box, which is always tall enough for its text.
    pub least_height: f32,
    pub align: TextAlign,
    pub place: TextPlace,
    pub text: String,

    /// The formatted parts of the text in rising order, none of them plain and no two that touch alike.
    pub spans: Vec<Span>,
}

/// A part of a text, in bytes, and how it is formatted.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Span {
    pub range: Range<usize>,
    pub marks: Marks,
}

/// The marks on a part of a text; none on plain text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Marks(u8);

/// A line of a text box as it is shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub text: String,

    /// The byte of the box's text the line starts at.
    pub start: usize,

    /// The formatted parts of the line, in bytes of its own text.
    pub spans: Vec<Span>,

    /// How wide the line is without the spaces it ends in, in parts of the text size.
    width: f32,
}

/// Text broken into lines, and its outlines once something asks for them.
#[derive(Debug)]
struct Layout {
    text: String,
    spans: Vec<Span>,
    size: f32,
    width: f32,
    align: TextAlign,
    lines: Vec<Line>,

    /// The widths that break the text into these lines, from the first up to but not including the
    /// second, in parts of the text size.
    widths: (f32, f32),

    /// The glyphs' contours for a box at the origin.
    outlines: OnceLock<Contours>,
}

/// The layouts used lately. When the newer half is full it becomes the older half, and what the older
/// half held and nobody asked for since is dropped.
#[derive(Default)]
struct Layouts {
    newer: HashMap<u64, Arc<Layout>>,
    older: HashMap<u64, Arc<Layout>>,
    bytes: usize,
}

/// Roboto and the fonts that stand in for it.
struct Fonts {
    /// Roboto's own faces first, then each fallback once a character needed it.
    faces: Vec<Face<'static>>,
    loaded: HashMap<ID, usize>,

    /// The machine's fonts in the order they are asked, listed when Roboto first lacks a character.
    installed: Option<(Database, Vec<ID>)>,

    /// The characters of each installed font looked into so far, as ranges in rising order.
    characters: HashMap<ID, Vec<(u32, u32)>>,

    /// The face each grapheme Roboto lacks is drawn with, by Roboto's face, if any has it.
    chosen: HashMap<(usize, String), Option<usize>>,
}

/// A line of text laid out from left to right, in parts of the text size.
#[derive(Default)]
struct Placed {
    glyphs: Vec<Glyph>,
    rules: Vec<Rule>,
    width: f32,
}

/// A line under or through a part of a text.
#[derive(Clone, Copy, PartialEq)]
struct Rule {
    from: f32,
    to: f32,
    mark: Mark,

    /// Whether the glyphs it crosses wind the other way round, as those of CFF fonts do. It winds as
    /// they do, since the non-zero rule would leave a hole where the two met otherwise.
    turned: bool,
}

/// A glyph on its line, in parts of the text size right of the line's start and above its baseline.
struct Glyph {
    face: usize,
    id: GlyphId,
    x: f32,
    y: f32,
}

/// Turns a glyph's curves into the corners of closed polygons.
struct Flatten<'a> {
    contours: &'a mut Contours,

    /// Where the glyph's origin lies on the canvas, and how many pixels a font unit takes.
    origin: (f32, f32),
    scale: f32,
    tolerance: f32,
    at: (f32, f32),
}

/* === Enums === */

/// A way to format a part of a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mark {
    Bold,
    Italic,
    Underline,
    Strike,
}

/// Which side of its box each line of a text lies at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// Where a text lies in a box taller than it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextPlace {
    #[default]
    Top,
    Middle,
    Bottom,
}

/* === Traits === */

/* === Implementations === */

impl Mark {
    /// Every mark, in the order a toolbar lists them.
    pub const ALL: [Self; 4] = [Self::Bold, Self::Italic, Self::Underline, Self::Strike];

    /// The word for the mark in a drawing.
    pub fn name(self) -> &'static str {
        match self {
            Self::Bold => "bold",
            Self::Italic => "italic",
            Self::Underline => "underline",
            Self::Strike => "strike",
        }
    }

    fn bit(self) -> u8 {
        1 << self as u8
    }
}

impl Marks {
    pub fn has(self, mark: Mark) -> bool {
        self.0 & mark.bit() != 0
    }

    /// These marks with `mark` on or off.
    pub fn with(self, mark: Mark, on: bool) -> Self {
        Self(if on { self.0 | mark.bit() } else { self.0 & !mark.bit() })
    }

    /// The marks both have.
    fn shared(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    fn is_plain(self) -> bool {
        self.0 == 0
    }

    /// Adds the mark `word` names; false when it names none.
    fn read(&mut self, word: &str) -> bool {
        let mark = Mark::ALL.into_iter().find(|mark| mark.name() == word);
        mark.inspect(|mark| *self = self.with(*mark, true)).is_some()
    }
}

impl TextAlign {
    pub const ALL: [Self; 3] = [Self::Left, Self::Center, Self::Right];

    /// The word for the alignment in a drawing.
    pub fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
        }
    }

    /// How much of the room beside a line lies on its left.
    fn part(self) -> f32 {
        match self {
            Self::Left => 0.,
            Self::Center => 0.5,
            Self::Right => 1.,
        }
    }
}

impl TextPlace {
    pub const ALL: [Self; 3] = [Self::Top, Self::Middle, Self::Bottom];

    /// The word for the place in a drawing.
    pub fn name(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Middle => "middle",
            Self::Bottom => "bottom",
        }
    }

    /// How much of the room left in the box lies above the text.
    fn part(self) -> f32 {
        match self {
            Self::Top => 0.,
            Self::Middle => 0.5,
            Self::Bottom => 1.,
        }
    }
}

impl Line {
    /// The line in parts that are formatted alike, in order.
    pub fn runs(&self) -> Vec<(Range<usize>, Marks)> {
        runs(&self.spans, 0..self.text.len())
    }
}

impl TextBox {
    /// The height of a line, in parts of the text size.
    pub const LINE_HEIGHT: f32 = 1.3;

    /// How thick a line under or through text is, in parts of the text size.
    pub const RULE: f32 = 0.049;

    /// What a tab in the text shows as.
    pub const TAB: &str = "    ";

    /// An empty box as tall as the text it gets.
    pub fn new(colour: Colour, size: f32, (x, y): (f32, f32), width: f32) -> Self {
        Self {
            colour,
            size,
            x,
            y,
            width,
            least_height: 0.,
            align: TextAlign::default(),
            place: TextPlace::default(),
            text: String::new(),
            spans: Vec::new(),
        }
    }

    /// The text as it is shown: wrapped at the box's width, with its own line breaks kept. There is
    /// always at least one line, so an empty box has a height.
    pub fn lines(&self) -> Vec<Line> {
        self.layout().lines.clone()
    }

    /// The height of the box: its own, or that of its text when it is taller.
    pub fn height(&self) -> f32 {
        self.text_height().max(within(self.least_height, 0., MAX_WIDTH))
    }

    /// The height of the lines alone.
    pub fn text_height(&self) -> f32 {
        self.layout().lines.len() as f32 * self.line_height()
    }

    /// The canvas y of the top of the first line, below that of the box when the box is taller than its
    /// text and the text does not lie at its top.
    pub fn text_top(&self) -> f32 {
        self.y + (self.height() - self.text_height()) * self.place.part()
    }

    /// How far right of the box's left side `line` starts.
    pub fn indent(&self, line: &Line) -> f32 {
        (self.used_width() - line.width * self.used_size()).max(0.) * self.align.part()
    }

    /// The width nearest to the box's own that breaks the text into the same lines with `slack` to
    /// spare either way, or half way between the widths that do when they are closer than that. A
    /// text field this wide breaks its text as the box does, though its width is rounded to pixels.
    pub fn steady_width(&self, slack: f32) -> f32 {
        let (least, most) = self.layout().widths;
        let (least, most) = (least * self.used_size() + slack, most * self.used_size() - slack);
        if least < most { within(self.used_width(), least, most) } else { least.midpoint(most) }
    }

    /// The canvas y of the baseline of the line at `index`: Roboto's ascent and descent centred in
    /// the line's height.
    pub fn baseline(&self, index: usize) -> f32 {
        self.text_top() + index as f32 * self.line_height() + first_baseline(self.used_size())
    }

    /// The marks all of `range` has; those of the text before it when it is empty.
    pub fn marks_in(&self, range: Range<usize>) -> Marks {
        if range.is_empty() {
            return self.marks_before(range.start);
        }
        let marks = self.runs().filter(|(run, _)| run.start < range.end && range.start < run.end).map(|(_, marks)| marks);
        marks.reduce(Marks::shared).unwrap_or_default()
    }

    /// Puts `mark` on `range` of the text, or takes it off.
    pub fn set_mark(&mut self, range: Range<usize>, mark: Mark, on: bool) {
        let mut spans = Vec::new();
        for (run, marks) in self.runs() {
            let from = range.start.clamp(run.start, run.end);
            let to = range.end.clamp(from, run.end);
            push_span(&mut spans, run.start..from, marks);
            push_span(&mut spans, from..to, marks.with(mark, on));
            push_span(&mut spans, to..run.end, marks);
        }
        self.spans = spans;
    }

    /// Changes the text to `text`, as an edit that left the caret at `caret` did. What the edit put in
    /// takes the marks `typed`, or else those of the text it replaced or follows; the rest keeps its own.
    pub fn retype(&mut self, text: &str, caret: usize, typed: Option<Marks>) {
        // The Text After the Caret Is the Old One's, So of Equal Letters the Ones Typed Are Taken as New.
        let same = |pairs: &mut dyn Iterator<Item = (char, char)>, most: usize| {
            let mut length = 0;
            for (one, other) in pairs {
                if one != other || length + one.len_utf8() > most {
                    break;
                }
                length += one.len_utf8();
            }
            length
        };
        let after = same(&mut self.text.chars().rev().zip(text.chars().rev()), text.len().saturating_sub(caret));
        let before = same(&mut self.text.chars().zip(text.chars()), self.text.len().min(text.len()) - after);
        let (replaced, put) = (before..self.text.len() - after, before..text.len() - after);
        let marks = typed.unwrap_or_else(|| {
            let first = self.text[replaced.clone()].chars().next();
            first.map_or_else(|| self.marks_before(before), |first| self.marks_in(before..before + first.len_utf8()))
        });
        let mut spans = Vec::new();
        for (run, marks) in self.runs() {
            push_span(&mut spans, run.start..run.end.min(before), marks);
        }
        push_span(&mut spans, put.clone(), marks);
        for (run, marks) in self.runs() {
            let start = run.start.max(replaced.end);
            if start < run.end {
                push_span(&mut spans, start - replaced.end + put.end..run.end - replaced.end + put.end, marks);
            }
        }
        self.spans = spans;
        self.text = text.to_owned();
    }

    /// The box with the text its lines show: line breaks of every kind as `\n`, tabs as spaces, and no
    /// other control characters.
    pub fn as_shown(&self) -> Self {
        let (text, spans) = shown(&self.text, &self.spans);
        Self { text, spans, ..self.clone() }
    }

    /// The text in parts that are formatted alike, in order.
    fn runs(&self) -> impl Iterator<Item = (Range<usize>, Marks)> + '_ {
        runs(&self.spans, 0..self.text.len()).into_iter()
    }

    /// The marks of what is typed at `at`: those of the character before it, or of the first one.
    fn marks_before(&self, at: usize) -> Marks {
        marks_at(&self.spans, at.saturating_sub(1))
    }

    /// The closed polygons of the text's glyphs. The box at the origin is outlined once.
    pub(crate) fn contours(&self) -> Contours {
        let layout = self.layout();
        let outlines = layout.outlines.get_or_init(|| layout.outline(&mut fonts()));
        let top = self.text_top();
        outlines.iter().map(|polygon| polygon.iter().map(|(x, y)| (x + self.x, y + top)).collect()).collect()
    }

    /// The left, top, right and bottom of the whole box, however little of it the text fills.
    pub(crate) fn bounds(&self) -> (f32, f32, f32, f32) {
        (self.x, self.y, self.x + self.used_width(), self.y + self.height())
    }

    /// The left, top, right and bottom of the lines in the box, which can be smaller than it.
    pub(crate) fn filled(&self) -> (f32, f32, f32, f32) {
        let layout = self.layout();
        let widest = (layout.widths.0 * self.used_size()).min(self.used_width());
        let left = self.x + (self.used_width() - widest) * self.align.part();
        let top = self.text_top();
        (left, top, left + widest, top + self.text_height())
    }

    /// Whether `at` is in the box or within `radius` of it.
    pub(crate) fn touches(&self, at: Point, radius: f32) -> bool {
        let (left, top, right, bottom) = self.bounds();
        let (dx, dy) = ((left - at.x).max(at.x - right).max(0.), (top - at.y).max(at.y - bottom).max(0.));
        dx * dx + dy * dy <= radius * radius
    }

    pub(crate) fn translate(&mut self, dx: f32, dy: f32) {
        self.x = coordinate(self.x as f64 + dx as f64);
        self.y = coordinate(self.y as f64 + dy as f64);
    }

    pub(crate) fn write(&self, out: &mut String) {
        let _ = write!(
            out,
            "text {} {} {},{} {}",
            self.colour.name(),
            number(self.used_size()),
            number(self.x),
            number(self.y),
            number(self.used_width())
        );
        let least = within(self.least_height, 0., MAX_WIDTH);
        if least > 0. {
            let _ = write!(out, "x{}", number(least));
        }
        if self.align != TextAlign::default() {
            let _ = write!(out, " {}", self.align.name());
        }
        if self.place != TextPlace::default() {
            let _ = write!(out, " {}", self.place.name());
        }
        if self.text.is_empty() {
            out.push_str(" \"\"");
        }
        for (run, marks) in self.runs() {
            for mark in Mark::ALL.into_iter().filter(|mark| marks.has(*mark)) {
                let _ = write!(out, " {}", mark.name());
            }
            out.push_str(" \"");
            escape(&self.text[run], out);
            out.push('"');
        }
    }

    /// Reads a whole `text` line, or nothing when any part of it does not read.
    pub(crate) fn parse(line: &str) -> Option<Self> {
        let (head, mut rest) = line.split_once('"')?;
        let mut words = head.split_whitespace();
        let finite = |word: &str| word.parse::<f32>().ok().filter(|value| value.is_finite());
        if words.next()? != "text" {
            return None;
        }
        let colour = Colour::named(words.next()?)?;
        let size = finite(words.next()?)?.clamp(MIN_SIZE, MAX_SIZE);
        let (x, y) = words.next()?.split_once(',')?;
        let at = (finite(x)?, finite(y)?);
        let extent = words.next()?;
        let (width, height) = extent.split_once('x').map_or((extent, None), |(width, height)| (width, Some(height)));
        let width = finite(width).filter(|width| *width > 0.)?.clamp(MIN_WIDTH, MAX_WIDTH);
        let mut read = Self::new(colour, size, at, width);
        if let Some(height) = height {
            read.least_height = finite(height).filter(|height| *height > 0.)?.min(MAX_WIDTH);
        }
        let mut marks = Marks::default();
        for word in words {
            if let Some(align) = TextAlign::ALL.into_iter().find(|align| align.name() == word) {
                read.align = align;
            } else if let Some(place) = TextPlace::ALL.into_iter().find(|place| place.name() == word) {
                read.place = place;
            } else if !marks.read(word) {
                return None;
            }
        }
        // Each Part of the Text Is Quoted, With Its Marks Before It.
        loop {
            let end = closing_quote(rest)?;
            let start = read.text.len();
            read.text.push_str(&unescape(&rest[..end])?);
            push_span(&mut read.spans, start..read.text.len(), marks);
            let Some((between, next)) = rest[end + 1..].split_once('"') else {
                return rest[end + 1..].trim().is_empty().then_some(read);
            };
            marks = Marks::default();
            if !between.split_whitespace().all(|word| marks.read(word)) {
                return None;
            }
            rest = next;
        }
    }

    fn used_size(&self) -> f32 {
        within(self.size, MIN_SIZE, MAX_SIZE)
    }

    fn used_width(&self) -> f32 {
        within(self.width, MIN_WIDTH, MAX_WIDTH)
    }

    fn line_height(&self) -> f32 {
        self.used_size() * Self::LINE_HEIGHT
    }

    fn layout(&self) -> Arc<Layout> {
        if let Some(layout) = layouts().find(self) {
            return layout;
        }
        let layout = Arc::new(Layout::new(&mut fonts(), self));
        layouts().keep(layout.clone());
        layout
    }
}

impl Layout {
    fn new(fonts: &mut Fonts, text_box: &TextBox) -> Self {
        let (size, width) = (text_box.used_size(), text_box.used_width());
        let (text, spans) = shown(&text_box.text, &text_box.spans);
        let (mut lines, mut widths, mut start) = (Vec::new(), (0_f32, f32::INFINITY), 0);
        for line in text.split('\n') {
            let (least, most) = fonts.wrap(line, start, &spans, width / size, &mut lines);
            widths = (widths.0.max(least), widths.1.min(most));
            start += line.len() + 1;
        }
        Self {
            text: text_box.text.clone(),
            spans: text_box.spans.clone(),
            size,
            width,
            align: text_box.align,
            lines,
            widths,
            outlines: OnceLock::new(),
        }
    }

    fn outline(&self, fonts: &mut Fonts) -> Contours {
        let mut contours = Vec::new();
        let first = first_baseline(self.size);
        for (index, line) in self.lines.iter().enumerate() {
            let baseline = first + index as f32 * self.size * TextBox::LINE_HEIGHT;
            let left = (self.width - line.width * self.size).max(0.) * self.align.part();
            let placed = fonts.place(&line.text, 0, &line.spans);
            for glyph in placed.glyphs {
                let face = &fonts.faces[glyph.face];
                let mut flatten = Flatten {
                    contours: &mut contours,
                    origin: (left + glyph.x * self.size, baseline - glyph.y * self.size),
                    scale: self.size / face.units_per_em() as f32,
                    tolerance: self.size * TOLERANCE,
                    at: (0., 0.),
                };
                face.outline_glyph(glyph.id, &mut flatten);
            }
            for rule in placed.rules {
                let (from, to) = (left + rule.from * self.size, left + rule.to * self.size);
                let top = baseline + if rule.mark == Mark::Strike { STRIKE } else { UNDERLINE } * self.size;
                let bottom = top + TextBox::RULE * self.size;
                let mut corners = vec![(from, bottom), (from, top), (to, top), (to, bottom)];
                if rule.turned {
                    corners.reverse();
                }
                contours.push(corners);
            }
        }
        contours
    }

    fn is_of(&self, text_box: &TextBox) -> bool {
        self.text == text_box.text
            && self.spans == text_box.spans
            && self.size == text_box.used_size()
            && self.width == text_box.used_width()
            && self.align == text_box.align
    }

    fn key(text: &str, spans: &[Span], size: f32, width: f32, align: TextAlign) -> u64 {
        let mut hasher = DefaultHasher::new();
        (text, spans, size.to_bits(), width.to_bits(), align).hash(&mut hasher);
        hasher.finish()
    }
}

impl Layouts {
    fn find(&mut self, text_box: &TextBox) -> Option<Arc<Layout>> {
        let key = Layout::key(&text_box.text, &text_box.spans, text_box.used_size(), text_box.used_width(), text_box.align);
        let same = |layout: &&Arc<Layout>| layout.is_of(text_box);
        if let Some(layout) = self.newer.get(&key).filter(same) {
            return Some(layout.clone());
        }
        let layout = self.older.get(&key).filter(same)?.clone();
        self.keep(layout.clone());
        Some(layout)
    }

    fn keep(&mut self, layout: Arc<Layout>) {
        // An Empty Text Takes Room as Well.
        let bytes = layout.text.len() + 64;
        if self.bytes + bytes > KEPT_BYTES {
            self.older = mem::take(&mut self.newer);
            self.bytes = 0;
        }
        self.bytes += bytes;
        self.newer.insert(Layout::key(&layout.text, &layout.spans, layout.size, layout.width, layout.align), layout);
    }
}

impl Fonts {
    /// Roboto, with `installed` to stand in for it, or the machine's own fonts.
    fn new(installed: Option<Database>) -> Self {
        Self {
            faces: (0..OWN_FACES).filter_map(own_face).collect(),
            loaded: HashMap::new(),
            installed: installed.map(in_order),
            characters: HashMap::new(),
            chosen: HashMap::new(),
        }
    }

    /// Breaks `line`, which starts at the byte `at` of the text `spans` format, into lines no wider than
    /// `width` parts of the text size and adds them to `lines`. Gives the widths that break it the same
    /// way: the least, and the first that is too wide.
    fn wrap(&mut self, line: &str, at: usize, spans: &[Span], width: f32, lines: &mut Vec<Line>) -> (f32, f32) {
        let ends = line.grapheme_indices(true).map(|(start, grapheme)| start + grapheme.len()).collect::<Vec<_>>();
        let breaks = unicode_linebreak::linebreaks(line)
            .map(|(index, _)| index)
            .filter(|index| ends.binary_search(index).is_ok())
            .collect::<Vec<_>>();
        let (mut start, mut least, mut most) = (0, 0_f32, f32::INFINITY);
        let mut measure = |range: Range<usize>| self.place(&line[range.clone()], at + range.start, spans).width;
        let cut = |range: Range<usize>, measure: &mut dyn FnMut(Range<usize>) -> f32| Line {
            text: line[range.clone()].to_owned(),
            start: at + range.start,
            spans: spans_in(spans, at + range.start..at + range.end),
            width: measure(range.start..range.start + line[range].trim_end().len()),
        };
        loop {
            let ends = &ends[ends.partition_point(|&end| end <= start)..];
            let count = leading(ends.len(), |index| measure(start..ends[index]) <= width);
            if count == ends.len() {
                lines.push(cut(start..line.len(), &mut measure));
                return (least.max(measure(start..line.len())), most);
            }
            // One Character Is Shown Even Where None Fits.
            let fitting = ends[count.max(1) - 1];
            let allowed = breaks[..breaks.partition_point(|&index| index <= fitting)].last().copied();
            let allowed = allowed.filter(|&index| index > start);
            let end = allowed.unwrap_or(fitting);
            if end == line.len() {
                lines.push(cut(start..line.len(), &mut measure));
                return (least, most);
            }
            // The Line Stays the Same Until It Is Too Narrow or the Next Word, or Character, Fits as Well.
            if count > 0 {
                least = least.max(measure(start..end));
            }
            let next = match allowed {
                Some(_) => breaks[breaks.partition_point(|&index| index <= end)],
                None => ends[count.max(1)],
            };
            most = most.min(measure(start..next));
            lines.push(cut(start..start + line[start..end].trim_end().len(), &mut measure));
            start = end;
        }
    }

    /// `line` laid out from left to right. It starts at the byte `at` of the text `spans` format.
    fn place(&mut self, line: &str, at: usize, spans: &[Span]) -> Placed {
        let mut placed = Placed::default();
        for (run, direction) in directions(line) {
            let mut pieces = self.pieces(line, run, at, spans);
            if direction == Direction::RightToLeft {
                pieces.reverse();
            }
            for (face, piece) in pieces {
                let mut buffer = UnicodeBuffer::new();
                buffer.push_str(&line[piece.clone()]);
                buffer.set_direction(direction);
                let unit = 1. / self.faces[face].units_per_em() as f32;
                let turned = self.faces[face].tables().glyf.is_none();
                let shaped = rustybuzz::shape(&self.faces[face], &[], buffer);
                for (info, position) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
                    // Glyph 0 Stands for a Missing Character.
                    let Some(id) = u16::try_from(info.glyph_id).ok().filter(|id| *id != 0) else { continue };
                    placed.glyphs.push(Glyph {
                        face,
                        id: GlyphId(id),
                        x: placed.width + position.x_offset as f32 * unit,
                        y: position.y_offset as f32 * unit,
                    });
                    let from = placed.width;
                    placed.width += position.x_advance as f32 * unit;
                    let marks = marks_at(spans, at + piece.start + info.cluster as usize);
                    for mark in [Mark::Underline, Mark::Strike].into_iter().filter(|mark| marks.has(*mark)) {
                        let to = placed.width;
                        match placed.rules.iter_mut().rev().find(|rule| rule.mark == mark) {
                            Some(rule) if rule.to == from && rule.turned == turned => rule.to = to,
                            _ => placed.rules.push(Rule { from, to, mark, turned }),
                        }
                    }
                }
            }
        }
        placed
    }

    /// The part `run` of `line` in pieces drawn with one face each, without the characters no font has.
    fn pieces(&mut self, line: &str, run: Range<usize>, at: usize, spans: &[Span]) -> Vec<(usize, Range<usize>)> {
        let mut pieces: Vec<(usize, Range<usize>)> = Vec::new();
        for (index, grapheme) in line[run.clone()].grapheme_indices(true) {
            let start = run.start + index;
            let marks = marks_at(spans, at + start);
            let own = usize::from(marks.has(Mark::Bold)) + 2 * usize::from(marks.has(Mark::Italic));
            let Some(face) = self.face_for(grapheme, own) else { continue };
            let end = start + grapheme.len();
            match pieces.last_mut() {
                Some((last, range)) if *last == face && range.end == start => range.end = end,
                _ => pieces.push((face, start..end)),
            }
        }
        pieces
    }

    /// The face that draws `grapheme`: Roboto's `own` one, else the first installed font with all of it,
    /// else the first with the character it starts with.
    fn face_for(&mut self, grapheme: &str, own: usize) -> Option<usize> {
        if self.faces.get(own).is_some_and(|roboto| covers(roboto, grapheme)) {
            return Some(own);
        }
        let key = (own, grapheme.to_owned());
        if let Some(chosen) = self.chosen.get(&key) {
            return *chosen;
        }
        let first = &grapheme[..grapheme.chars().next()?.len_utf8()];
        let chosen = match self.installed_with(grapheme) {
            Some(id) => self.load_like(id, grapheme, own),
            None if first == grapheme => None,
            None if self.faces.get(own).is_some_and(|roboto| covers(roboto, first)) => Some(own),
            None => self.installed_with(first).and_then(|id| self.load_like(id, first, own)),
        };
        if self.chosen.len() >= KEPT_CHOICES {
            self.chosen.clear();
        }
        self.chosen.insert(key, chosen);
        chosen
    }

    /// Loads the bold or italic face of the font `id`, as Roboto's face `own` is, when it has one that
    /// draws `text`; else the font itself.
    fn load_like(&mut self, id: ID, text: &str, own: usize) -> Option<usize> {
        let like = self.installed.as_ref().filter(|_| own != 0).and_then(|(fonts, _)| {
            let (family, _) = fonts.face(id)?.families.first()?;
            let found = fonts.query(&Query {
                families: &[Family::Name(family)],
                weight: if own % 2 == 1 { Weight::BOLD } else { Weight::NORMAL },
                stretch: Stretch::Normal,
                style: if own >= 2 { Style::Italic } else { Style::Normal },
            })?;
            let drawn =
                fonts.with_face_data(found, |data, index| ttf_parser::Face::parse(data, index).is_ok_and(|face| draws(&face, text)));
            drawn.unwrap_or(false).then_some(found)
        });
        self.load(like.unwrap_or(id))
    }

    fn installed_with(&mut self, text: &str) -> Option<ID> {
        let (fonts, order) = self.installed.get_or_insert_with(|| {
            let mut fonts = Database::new();
            fonts.load_system_fonts();
            in_order(fonts)
        });
        let characters = &mut self.characters;
        order.iter().copied().find(|&id| {
            // Looking Into Every Font Again for Each New Character Would Hold Up the App.
            let ranges = characters.entry(id).or_insert_with(|| {
                let ranges =
                    |data: &[u8], index| ttf_parser::Face::parse(data, index).map(|face| character_ranges(&face)).unwrap_or_default();
                fonts.with_face_data(id, ranges).unwrap_or_default()
            });
            let has = |character: char| {
                let code = character as u32;
                ranges[..ranges.partition_point(|&(start, _)| start <= code)].last().is_some_and(|&(_, end)| code <= end)
            };
            text.chars().all(|character| invisible(character) || has(character))
                && fonts.with_face_data(id, |data, index| ttf_parser::Face::parse(data, index).is_ok_and(|face| draws(&face, text)))
                    == Some(true)
        })
    }

    fn load(&mut self, id: ID) -> Option<usize> {
        if let Some(&index) = self.loaded.get(&id) {
            return Some(index);
        }
        let (fonts, _) = self.installed.as_ref()?;
        let (data, index) = fonts.with_face_data(id, |data, index| (data.to_vec(), index))?;
        // Kept for as Long as the App Runs, Like Roboto. Each Font Is Loaded Once and Few Ever Are.
        self.faces.push(Face::from_slice(data.leak(), index)?);
        self.loaded.insert(id, self.faces.len() - 1);
        Some(self.faces.len() - 1)
    }
}

impl Flatten<'_> {
    fn place(&self, x: f32, y: f32) -> (f32, f32) {
        (self.origin.0 + x * self.scale, self.origin.1 - y * self.scale)
    }

    fn add(&mut self, point: (f32, f32)) {
        if let Some(polygon) = self.contours.last_mut() {
            polygon.push(point);
        }
        self.at = point;
    }

    /// Adds the points of a curve whose second differences are at most `bend` long. A chord over
    /// one of n equal steps lies within `bend` / 8n² of it.
    fn curve(&mut self, bend: f32, at: impl Fn(f32) -> (f32, f32)) {
        let steps = (bend / (8. * self.tolerance)).sqrt().ceil().clamp(1., 64.) as usize;
        for step in 1..=steps {
            self.add(at(step as f32 / steps as f32));
        }
    }
}

impl OutlineBuilder for Flatten<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.contours.push(Vec::new());
        self.add(self.place(x, y));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.add(self.place(x, y));
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (a, b, c) = (self.at, self.place(x1, y1), self.place(x, y));
        self.curve(2. * bend(a, b, c), |t| {
            let mix = |a: f32, b: f32, c: f32| (1. - t).powi(2) * a + 2. * t * (1. - t) * b + t * t * c;
            (mix(a.0, b.0, c.0), mix(a.1, b.1, c.1))
        });
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (a, b, c, d) = (self.at, self.place(x1, y1), self.place(x2, y2), self.place(x, y));
        self.curve(6. * bend(a, b, c).max(bend(b, c, d)), |t| {
            let mix = |a: f32, b: f32, c: f32, d: f32| {
                let s = 1. - t;
                s.powi(3) * a + 3. * s * s * t * b + 3. * s * t * t * c + t.powi(3) * d
            };
            (mix(a.0, b.0, c.0, d.0), mix(a.1, b.1, c.1, d.1))
        });
    }

    fn close(&mut self) {}
}

/* === Public Functions === */

/* === Private Functions === */

fn fonts() -> MutexGuard<'static, Fonts> {
    FONTS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn layouts() -> MutexGuard<'static, Layouts> {
    LAYOUTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `value` between `min` and `max`; one that is no number counts as `min`.
fn within(value: f32, min: f32, max: f32) -> f32 {
    if value.is_nan() { min } else { value.clamp(min, max) }
}

/// How far below the top of its box the first baseline of text of `size` lies.
fn first_baseline(size: f32) -> f32 {
    static PARTS: LazyLock<f32> = LazyLock::new(|| {
        let Ok(roboto) = ttf_parser::Face::parse(ROBOTO, 0) else { return 1. };
        let unit = 1. / roboto.units_per_em() as f32;
        let (ascent, descent) = (roboto.ascender() as f32 * unit, -roboto.descender() as f32 * unit);
        (TextBox::LINE_HEIGHT - ascent - descent) / 2. + ascent
    });
    *PARTS * size
}

/// Roboto's face at `index` of `Fonts::faces`: bold when it is odd, and italic from 2 on.
fn own_face(index: usize) -> Option<Face<'static>> {
    let mut face = Face::from_slice(if index >= 2 { ROBOTO_ITALIC } else { ROBOTO }, 0)?;
    if index % 2 == 1 {
        face.set_variations(&[Variation {
            tag: ttf_parser::Tag::from_bytes(b"wght"),
            value: BOLD,
        }]);
    }
    Some(face)
}

/// The text as it is drawn: line breaks of every kind as `\n`, tabs as spaces, and no other control
/// characters; and the parts of it `spans` format.
fn shown(text: &str, spans: &[Span]) -> (String, Vec<Span>) {
    let (mut out, mut moved) = (String::with_capacity(text.len()), Vec::new());
    let mut characters = text.char_indices().peekable();
    while let Some((at, character)) = characters.next() {
        let start = out.len();
        match character {
            '\r' if characters.peek().is_some_and(|(_, next)| *next == '\n') => {}
            '\n' | '\r' | '\u{2028}' | '\u{2029}' => out.push('\n'),
            '\t' => out.push_str(TextBox::TAB),
            control if control.is_control() => {}
            plain => out.push(plain),
        }
        push_span(&mut moved, start..out.len(), marks_at(spans, at));
    }
    (out, moved)
}

/// Adds a part of a text to `spans`, joined to the last one when they touch and are alike. Plain and
/// empty parts are left out.
fn push_span(spans: &mut Vec<Span>, range: Range<usize>, marks: Marks) {
    if range.is_empty() || marks.is_plain() {
        return;
    }
    match spans.last_mut() {
        Some(last) if last.range.end == range.start && last.marks == marks => last.range.end = range.end,
        _ => spans.push(Span { range, marks }),
    }
}

/// The marks `spans` put on the character at the byte `at`.
fn marks_at(spans: &[Span], at: usize) -> Marks {
    let next = spans.partition_point(|span| span.range.end <= at);
    spans.get(next).filter(|span| span.range.start <= at).map_or(Marks::default(), |span| span.marks)
}

/// The parts of `range` that `spans` format alike, in order.
fn runs(spans: &[Span], range: Range<usize>) -> Vec<(Range<usize>, Marks)> {
    let (mut runs, mut at) = (Vec::new(), range.start);
    for span in spans {
        let (start, end) = (span.range.start.clamp(at, range.end), span.range.end.clamp(at, range.end));
        if start == end {
            continue;
        }
        if at < start {
            runs.push((at..start, Marks::default()));
        }
        runs.push((start..end, span.marks));
        at = end;
    }
    if at < range.end {
        runs.push((at..range.end, Marks::default()));
    }
    runs
}

/// The parts of `spans` in `range`, counted from its start.
fn spans_in(spans: &[Span], range: Range<usize>) -> Vec<Span> {
    let mut inside = Vec::new();
    for (run, marks) in runs(spans, range.clone()) {
        push_span(&mut inside, run.start - range.start..run.end - range.start, marks);
    }
    inside
}

/// Writes `text` so that it reads back between quotes on one line.
fn escape(text: &str, out: &mut String) {
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '`' | '\u{2028}' | '\u{2029}' => {
                let _ = write!(out, "\\u{:04x}", character as u32);
            }
            control if control.is_control() => {
                let _ = write!(out, "\\u{:04x}", control as u32);
            }
            plain => out.push(plain),
        }
    }
}

/// Where the quote that ends a quoted text lies in `quoted`, which starts after the first one.
fn closing_quote(quoted: &str) -> Option<usize> {
    let mut escaped = false;
    quoted.bytes().position(|byte| {
        let ends = byte == b'"' && !escaped;
        escaped = byte == b'\\' && !escaped;
        ends
    })
}

/// Reads what `escape` writes; `None` for a bare quote, an escape that does not read or one cut short.
fn unescape(quoted: &str) -> Option<String> {
    let mut text = String::with_capacity(quoted.len());
    let mut rest = quoted.chars();
    while let Some(character) = rest.next() {
        match character {
            '"' => return None,
            '\\' => text.push(match rest.next()? {
                'n' => '\n',
                't' => '\t',
                'u' => {
                    let code = rest.as_str().get(..4).filter(|code| code.bytes().all(|byte| byte.is_ascii_hexdigit()))?;
                    rest = rest.as_str()[4..].chars();
                    char::from_u32(u32::from_str_radix(code, 16).ok()?)?
                }
                plain @ ('"' | '\\' | '`') => plain,
                _ => return None,
            }),
            plain => text.push(plain),
        }
    }
    Some(text)
}

/// How many of the first `count` indices fit, when each after one that does not fit is too far as
/// well. Looks no further than twice as far as fits, so a long text is not measured whole each line.
fn leading(count: usize, mut fits: impl FnMut(usize) -> bool) -> usize {
    let (mut fitting, mut probe) = (0, 1.min(count));
    while probe > fitting && fits(probe - 1) {
        fitting = probe;
        probe = (probe * 2).min(count);
    }
    // Everything up to `fitting` Fits, and `probe` Does Not.
    while fitting + 1 < probe {
        let middle = fitting.midpoint(probe);
        if fits(middle - 1) {
            fitting = middle;
        } else {
            probe = middle;
        }
    }
    fitting
}

/// The parts of `line` that read in one direction, from left to right.
fn directions(line: &str) -> Vec<(Range<usize>, Direction)> {
    let bidi = BidiInfo::new(line, Some(Level::ltr()));
    if !bidi.has_rtl() {
        return vec![(0..line.len(), Direction::LeftToRight)];
    }
    let mut parts = Vec::new();
    for paragraph in &bidi.paragraphs {
        let (levels, runs) = bidi.visual_runs(paragraph, paragraph.range.clone());
        for run in runs {
            let direction = if levels[run.start].is_rtl() { Direction::RightToLeft } else { Direction::LeftToRight };
            parts.push((run, direction));
        }
    }
    parts
}

/// Whether `face` has every character of `text` that shows.
fn covers(face: &ttf_parser::Face, text: &str) -> bool {
    text.chars().all(|character| invisible(character) || face.glyph_index(character).is_some_and(|glyph| glyph.0 != 0))
}

/// Whether `face` has every character of `text` that shows, as an outline: some fonts draw emoji only
/// as pictures, which no export could fill.
fn draws(face: &ttf_parser::Face, text: &str) -> bool {
    covers(face, text)
        && text
            .chars()
            .filter(|character| !character.is_whitespace() && !invisible(*character))
            .all(|character| face.glyph_index(character).is_some_and(|glyph| face.glyph_bounding_box(glyph).is_some()))
}

/// The characters `face` maps, as ranges in rising order that do not touch.
fn character_ranges(face: &ttf_parser::Face) -> Vec<(u32, u32)> {
    let mut codes = Vec::new();
    for subtable in face.tables().cmap.iter().flat_map(|cmap| cmap.subtables).filter(|subtable| subtable.is_unicode()) {
        subtable.codepoints(|code| codes.push(code));
    }
    codes.sort_unstable();
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for code in codes {
        match ranges.last_mut() {
            Some((_, end)) if code <= *end + 1 => *end = code,
            _ => ranges.push((code, code)),
        }
    }
    ranges
}

/// Joiners, direction marks and variation selectors, which shaping hides when a font lacks them.
fn invisible(character: char) -> bool {
    matches!(character, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}')
}

/// `fonts` with its faces in the order they are asked for a character: the regular ones first, the
/// familiar ones before the others, then by name, so the choice does not depend on the disk.
fn in_order(fonts: Database) -> (Database, Vec<ID>) {
    let family = |face: &FaceInfo| face.families.first().map(|(name, _)| name.clone()).unwrap_or_default();
    let mut faces = fonts.faces().filter(|face| !PLACEHOLDERS.iter().any(|name| family(face).starts_with(name))).collect::<Vec<_>>();
    faces.sort_by_cached_key(|face| {
        let family = family(face);
        let regular = face.style == Style::Normal && face.weight == Weight::NORMAL && face.stretch == Stretch::Normal;
        let familiar = FALLBACKS.iter().position(|name| *name == family).unwrap_or(FALLBACKS.len());
        (!regular, familiar, face.weight.0.abs_diff(Weight::NORMAL.0), face.monospaced, family, face.post_script_name.clone())
    });
    let order = faces.into_iter().map(|face| face.id).collect();
    (fonts, order)
}

/// The length of the second difference of three points: how far the middle one lies off the even way
/// from the first to the last, twice over.
fn bend(a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> f32 {
    (a.0 - 2. * b.0 + c.0).hypot(a.1 - 2. * b.1 + c.1)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Arrange, Drawing, Item, png, svg, svg_document};

    fn text_box(text: &str, size: f32, width: f32) -> TextBox {
        TextBox {
            text: text.to_owned(),
            ..TextBox::new(Colour::Red, size, (10., 20.), width)
        }
    }

    fn drawing(items: Vec<Item>) -> Drawing {
        Drawing { items, ..Drawing::new() }
    }

    /// Roboto with the bundled math font, which has Greek, as the only installed one.
    fn with_greek() -> Fonts {
        let mut installed = Database::new();
        installed.load_font_data(include_bytes!("../../../assets/fonts/newcm-math.otf").to_vec());
        Fonts::new(Some(installed))
    }

    fn without_others() -> Fonts {
        Fonts::new(Some(Database::new()))
    }

    fn wrapped(text: &str, size: f32, width: f32) -> Vec<String> {
        shown_lines(&Layout::new(&mut without_others(), &text_box(text, size, width)))
    }

    fn shown_lines(layout: &Layout) -> Vec<String> {
        layout.lines.iter().map(|line| line.text.clone()).collect()
    }

    /// `text` with the part of it that reads `part` marked.
    fn marked(mut text: TextBox, part: &str, marks: &[Mark]) -> TextBox {
        let start = text.text.find(part).unwrap();
        for mark in marks {
            text.set_mark(start..start + part.len(), *mark, true);
        }
        text
    }

    fn extent(contours: &[Vec<(f32, f32)>]) -> (f32, f32, f32, f32) {
        contours
            .iter()
            .flatten()
            .fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |(l, t, r, b), (x, y)| (l.min(*x), t.min(*y), r.max(*x), b.max(*y)))
    }

    #[::core::prelude::v1::test]
    fn text_reads_back_and_never_closes_the_fence() {
        for text in [
            "The spring",
            "",
            " kept  spaces ",
            "\"quoted\" and \\ back\\nslash",
            "```\nfence\n```",
            "one\ntwo\r\n\tthree\u{2028}four\u{7}",
            "Caffè, déjà vu, Δελφοί, 泉, 🏛️",
        ] {
            let drawing = drawing(vec![Item::Text(text_box(text, 16.5, 200.)), Item::Text(text_box("after", 8., 40.))]);
            let body = drawing.body();
            assert_eq!(body.lines().count(), 3, "{body}");
            assert!(!body.contains('`'), "{body}");
            assert_eq!(Drawing::read(&body), (drawing, vec![]), "{body}");
        }
        assert_eq!(
            drawing(vec![Item::Text(text_box("the \"text\"", 16., 200.))]).body(),
            "size 720 240\ntext red 16 10,20 200 \"the \\\"text\\\"\""
        );
    }

    #[::core::prelude::v1::test]
    fn malformed_text_lines_are_skipped_and_reported() {
        let bad = [
            "text",
            "text red 16 10,20 200",
            "text pink 16 10,20 200 \"a\"",
            "text red big 10,20 200 \"a\"",
            "text red NaN 10,20 200 \"a\"",
            "text red 16 10 200 \"a\"",
            "text red 16 inf,20 200 \"a\"",
            "text red 16 10,20 0 \"a\"",
            "text red 16 10,20 -5 \"a\"",
            "text red 16 10,20 200 9 \"a\"",
            "text red 16 10,20 200 \"a",
            "text red 16 10,20 200 \"a\" b",
            "text red 16 10,20 200 \"a\"b\"",
            "text red 16 10,20 200 \"a\\\"",
            "text red 16 10,20 200 \"\\q\"",
            "text red 16 10,20 200 \"\\u00\"",
            "text red 16 10,20 200 \"\\ud800\"",
            "text red 16 10,20 200 \"\\u00é0\"",
            "text red 16 10,20 200x \"a\"",
            "text red 16 10,20 200x-4 \"a\"",
            "text red 16 10,20 200 heavy \"a\"",
            "text red 16 10,20 200 \"a\" center \"b\"",
            "text red 16 10,20 200 \"a\" bold",
            "text red 16 10,20 200 \"a\" bold \"b",
            "textual red 16 10,20 200 \"a\"",
        ];
        let (drawing, unread) = Drawing::read(&format!("{}\n  text red 16 10,20 200 \"\\u0060\\`\"  ", bad.join("\n")));
        assert_eq!(unread, (1..=bad.len()).collect::<Vec<_>>());
        assert_eq!(drawing.items, [Item::Text(text_box("``", 16., 200.))]);
    }

    #[::core::prelude::v1::test]
    fn formatting_reads_back_and_plain_text_is_written_as_before() {
        let mut text = marked(text_box("the clear `spring`", 16., 200.), "clear", &[Mark::Bold, Mark::Italic]);
        text = marked(text, "`spring`", &[Mark::Underline]);
        text = marked(text, "ring", &[Mark::Strike]);
        assert_eq!(text.spans.len(), 4);
        (text.align, text.place, text.least_height) = (TextAlign::Center, TextPlace::Bottom, 80.5);
        let whole = drawing(vec![Item::Text(text.clone())]);
        let body = whole.body();
        assert_eq!(
            body.lines().nth(1).unwrap(),
            "text red 16 10,20 200x80.5 center bottom \"the \" bold italic \"clear\" \" \" underline \"\\u0060sp\" underline strike \"ring\" underline \"\\u0060\""
        );
        assert_eq!(Drawing::read(&body), (whole, vec![]));

        // The First Part Can Be Formatted Too, and Parts Alike Are One.
        let read = TextBox::parse("text red 16 10,20 200 left bold \"a\" bold \"b\" \"\" \"c\"").unwrap();
        assert_eq!((read.text.as_str(), read.align), ("abc", TextAlign::Left));
        assert_eq!(
            read.spans,
            [Span {
                range: 0..2,
                marks: Marks::default().with(Mark::Bold, true)
            }]
        );

        // Taken Off Again, Nothing of It Is Written.
        for mark in Mark::ALL {
            text.set_mark(0..text.text.len(), mark, false);
        }
        (text.align, text.place, text.least_height) = (TextAlign::Left, TextPlace::Top, 0.);
        assert_eq!(text, text_box("the clear `spring`", 16., 200.));
    }

    #[::core::prelude::v1::test]
    fn marks_follow_the_text_as_it_is_typed() {
        let bold = Marks::default().with(Mark::Bold, true);
        let parts = |text: &TextBox| text.spans.iter().map(|span| text.text[span.range.clone()].to_owned()).collect::<Vec<_>>();
        let start = marked(text_box("one two three", 16., 200.), "two", &[Mark::Bold]);
        let typed = |text: &str, caret: usize, marks: Option<Marks>| {
            let mut changed = start.clone();
            changed.retype(text, caret, marks);
            assert_eq!(changed.text, text);
            changed
        };
        // Typing Goes On as the Character Before the Caret Is.
        assert_eq!(parts(&typed("one twos three", 8, None)), ["twos"]);
        assert_eq!(parts(&typed("one xtwo three", 5, None)), ["two"]);
        assert_eq!(parts(&typed("one twos three", 8, Some(Marks::default()))), ["two"]);
        assert_eq!(parts(&typed("one two threes", 14, Some(bold))), ["two", "s"]);
        // Of Two Equal Letters the One Before the Caret Is New.
        assert_eq!(parts(&typed("oone two three", 1, Some(bold))), ["o", "two"]);
        assert_eq!(typed("oone two three", 1, Some(bold)).spans[0].range, 0..1);
        // What Replaces a Part Looks Like It, and What Is Deleted Takes Its Marks Along.
        assert_eq!(parts(&typed("one six three", 7, None)), ["six"]);
        assert_eq!(parts(&typed("one three", 4, None)), Vec::<String>::new());
        assert_eq!(parts(&typed("", 0, None)), Vec::<String>::new());
        assert_eq!(parts(&typed("one two é three", 10, None)), ["two é"]);

        assert_eq!(start.marks_in(4..7), bold);
        assert_eq!(start.marks_in(4..8), Marks::default());
        assert_eq!((start.marks_in(7..7), start.marks_in(4..4)), (bold, Marks::default()));

        // Tabs Become the Spaces They Show As, and the Marks Stay on Their Words.
        let tabbed = marked(text_box("a\tb\r\nc", 16., 200.), "b", &[Mark::Bold]).as_shown();
        assert_eq!((tabbed.text.as_str(), parts(&tabbed)), ("a    b\nc", vec!["b".to_owned()]));
    }

    #[::core::prelude::v1::test]
    fn bold_text_is_wider_and_wraps_where_it_is_drawn() {
        let mut fonts = without_others();
        let plain = text_box("the spring under the rocks", 16., 200.);
        let whole = 0..plain.text.len();
        let mut width = |marks: &[Mark]| {
            let mut text = plain.clone();
            marks.iter().for_each(|mark| text.set_mark(whole.clone(), *mark, true));
            fonts.place(&text.text, 0, &text.spans).width
        };
        let regular = width(&[]);
        assert!(width(&[Mark::Bold]) > regular * 1.01);
        assert!(width(&[Mark::Italic]) != regular && width(&[Mark::Bold, Mark::Italic]) > width(&[Mark::Italic]));
        assert_eq!(width(&[Mark::Underline, Mark::Strike]), regular);

        // A Line That Just Fits Breaks Once It Is Bold, and Each Line Knows Its Own Marks.
        let mut text = TextBox {
            width: regular * 16. + 0.1,
            ..plain.clone()
        };
        assert_eq!(text.lines().len(), 1);
        text.set_mark(whole.clone(), Mark::Bold, true);
        let lines = text.lines();
        assert_eq!(lines.len(), 2);
        for line in &lines {
            assert_eq!(
                line.spans,
                [Span {
                    range: 0..line.text.len(),
                    marks: Marks::default().with(Mark::Bold, true)
                }]
            );
        }

        // A Bold Letter Is Drawn Heavier.
        let area = |text: &TextBox| {
            let (contours, ..) = Item::Text(text.clone()).contours().unwrap();
            let (left, _, right, _) = extent(&contours);
            right - left
        };
        let letter = text_box("l", 100., 200.);
        assert!(area(&marked(letter.clone(), "l", &[Mark::Bold])) > area(&letter) * 1.2);
    }

    #[::core::prelude::v1::test]
    fn lines_lie_where_the_text_is_aligned() {
        let mut text = TextBox {
            least_height: 100.,
            ..text_box("HHH\nH", 20., 200.)
        };
        let sides = |text: &TextBox| {
            let contours = text.contours();
            let (left, top, right, bottom) = extent(&contours);
            (left - 10., 210. - right, top - 20., 120. - bottom)
        };
        let (left, right, top, bottom) = sides(&text);
        assert!(left < 3. && right > 100. && top < 10. && bottom > 40.);
        (text.align, text.place) = (TextAlign::Center, TextPlace::Middle);
        let (left, right, top, bottom) = sides(&text);
        assert!((left - right).abs() < 0.1, "{left} and {right}");
        assert!((top - bottom).abs() < 3., "{top} and {bottom}");
        assert!((text.text_top() - 20. - 24.).abs() < 0.01);
        (text.align, text.place) = (TextAlign::Right, TextPlace::Bottom);
        let (left, right, top, bottom) = sides(&text);
        assert!(left > 100. && right < 3. && top > 40. && bottom < 10.);
        // The Short Line Is Aligned by Its Own Width.
        let lines = text.lines();
        assert!(text.indent(&lines[1]) > text.indent(&lines[0]) + 20.);

        // What the Lines Fill Follows Them, and a Box Too Short for Its Text Grows.
        let (left, top, right, bottom) = text.filled();
        assert!((right - 210.).abs() < 0.01 && left > 150. && (bottom - 120.).abs() < 0.01 && (top - 68.).abs() < 0.01);
        text.least_height = 10.;
        assert_eq!((text.height(), text.text_top()), (52., 20.));
    }

    #[::core::prelude::v1::test]
    fn lines_under_and_through_text_run_along_the_marked_part() {
        let text = marked(text_box("a gym b", 100., 1000.), "gym", &[Mark::Underline, Mark::Strike]);
        let mut fonts = without_others();
        let placed = fonts.place(&text.text, 0, &text.spans);
        assert_eq!(placed.rules.len(), 2, "one line for the whole word each");
        let (from, to) = (fonts.place("a ", 0, &[]).width, fonts.place("a gym", 0, &[]).width);
        for rule in &placed.rules {
            assert!((rule.from - from).abs() < 0.01 && (rule.to - to).abs() < 0.01 && !rule.turned);
        }
        // Where a Line Meets the Letters It Leaves No Hole: Both Wind the Same Way.
        let turn = |polygon: &[(f32, f32)]| {
            let ends = polygon.iter().zip(polygon.iter().cycle().skip(1));
            ends.map(|((x, y), (next_x, next_y))| x * next_y - next_x * y).sum::<f32>()
        };
        let contours = marked(text_box("l", 100., 200.), "l", &[Mark::Underline]).contours();
        assert_eq!(contours.len(), 2);
        assert_eq!(turn(&contours[0]) > 0., turn(&contours[1]) > 0.);
    }

    #[::core::prelude::v1::test]
    fn sizes_stay_within_reason() {
        let read = |size: &str| TextBox::parse(&format!("text red {size} 0,0 200 \"a\"")).unwrap().size;
        assert_eq!((read("0.2"), read("-3"), read("1e9")), (1., 1., 2000.));
        assert_eq!(text_box("a", 0., 200.).height(), TextBox::LINE_HEIGHT);
        assert_eq!(text_box("a", f32::NAN, f32::NAN).height(), TextBox::LINE_HEIGHT);
        assert_eq!(text_box("a", 1e9, 1e9).height(), 2000. * TextBox::LINE_HEIGHT);
    }

    #[::core::prelude::v1::test]
    fn lines_break_between_words() {
        assert_eq!(wrapped("the spring under the rocks", 16., 90.), ["the spring", "under the", "rocks"]);
        assert_eq!(wrapped("one\n\ntwo\r\nthree\n", 16., 500.), ["one", "", "two", "three", ""]);
        assert_eq!(wrapped("", 16., 500.), [""]);
        assert_eq!(wrapped("a\tb\u{7}", 16., 500.), ["a    b"]);
        // As in the App's Text Fields, a Line May End at a Hyphen.
        assert_eq!(wrapped("well-known", 16., 50.), ["well-", "known"]);
    }

    #[::core::prelude::v1::test]
    fn only_a_word_too_wide_alone_is_broken_inside() {
        let lines = wrapped("so incomprehensibilities end", 16., 60.);
        assert_eq!(lines[0], "so");
        assert!(lines.len() > 3);
        assert_eq!(lines[1..].concat().replace(' ', ""), "incomprehensibilitiesend");
        // A Letter and Its Accent Stay Together, and One Character Shows However Narrow the Box.
        assert_eq!(wrapped("e\u{301}e\u{301}", 16., 1.), ["e\u{301}", "e\u{301}"]);
    }

    #[::core::prelude::v1::test]
    fn no_line_is_wider_than_its_box() {
        let text = "Water from the Castalian spring, clear and cold; Αλφειός-well-known, AVAVAV To. ".repeat(8);
        let mut fonts = with_greek();
        for width in [30., 77.7, 160., 431.] {
            let layout = Layout::new(&mut fonts, &text_box(&text, 16., width));
            for line in &layout.lines {
                assert!(fonts.place(&line.text, 0, &line.spans).width * 16. <= width + 0.01, "{line:?} at {width}");
            }
            let kept = |text: &str| text.chars().filter(|character| *character != ' ').collect::<String>();
            assert_eq!(kept(&shown_lines(&layout).concat()), kept(&text));
        }
    }

    #[::core::prelude::v1::test]
    fn glyphs_stand_on_the_baseline_with_kerning() {
        let text = text_box("H\nH", 20., 200.);
        let contours = text.contours();
        // Roboto Draws an H as Bars That Overlap.
        for (index, letter) in contours.chunks(contours.len() / 2).enumerate() {
            let (left, top, _, bottom) = extent(letter);
            assert!((bottom - text.baseline(index)).abs() < 0.01);
            assert!((bottom - top - 20. * 0.711).abs() < 0.05, "Roboto's capitals are 0.711 of its size");
            assert!(left > text.x && top > text.y + index as f32 * 26.);
        }
        assert!((text.baseline(1) - text.baseline(0) - 26.).abs() < 0.001);
        assert_eq!(text.height(), 52.);
        let mut fonts = without_others();
        let mut width = |text: &str| fonts.place(text, 0, &[]).width;
        assert!(width("AV") < width("A") + width("V") - 0.01);
    }

    #[::core::prelude::v1::test]
    fn curves_are_smooth_at_every_size() {
        for size in [8., 64., 2000.] {
            let layout = Layout::new(&mut without_others(), &text_box("o", size, 5000.));
            let contours = layout.outline(&mut without_others());
            assert_eq!(contours.len(), 2);
            assert!((16..200).contains(&contours[0].len()), "{} points at {size}", contours[0].len());
        }
    }

    #[::core::prelude::v1::test]
    fn characters_roboto_lacks_come_from_a_font_that_has_them() {
        let mut fonts = with_greek();
        let Placed { glyphs, width, .. } = fonts.place("aλb", 0, &[]);
        assert_eq!(glyphs.iter().map(|glyph| glyph.face).collect::<Vec<_>>(), [0, OWN_FACES, 0]);
        assert!(!Layout::new(&mut fonts, &text_box("λ", 16., 100.)).outline(&mut fonts).is_empty());

        // With No Such Font They Are Left Out, and the Text Around Them Stays.
        let mut fonts = without_others();
        let Placed { glyphs, width: narrower, .. } = fonts.place("aλb", 0, &[]);
        assert_eq!(glyphs.len(), 2);
        assert!(narrower < width);
        assert_eq!(fonts.chosen[&(0, "λ".to_owned())], None);
    }

    #[::core::prelude::v1::test]
    fn a_steady_width_keeps_the_lines() {
        let texts = [
            "To and fro the pilgrims washed before they asked their question",
            "well-known AVATAR waters\nrun  down past the olive trees",
            "anunbrokenwordthatiswiderthanthebox and more",
            "short",
            "",
        ];
        for text in texts {
            for step in 0..16 {
                let mut text_box = text_box(text, 14., 60. + step as f32 * 9.37);
                let lines = text_box.lines();
                let (least, most) = text_box.layout().widths;
                assert!(least * 14. <= text_box.width + 0.001 && text_box.width < most * 14. + 0.001);
                let steady = text_box.steady_width(0.7);
                if (most - least) * 14. > 1.5 {
                    for width in [steady - 0.69, steady, steady + 0.69] {
                        text_box.width = width;
                        assert_eq!(text_box.lines(), lines, "{text:?} at {width}");
                    }
                }
                // Outside the Range the Lines Do Change.
                if most.is_finite() {
                    text_box.width = most * 14. + 0.01;
                    assert_ne!(text_box.lines(), lines, "{text:?} at {}", text_box.width);
                }
            }
        }
    }

    #[::core::prelude::v1::test]
    fn installed_fonts_are_looked_into_once() {
        let mut fonts = with_greek();
        assert!(fonts.characters.is_empty(), "Roboto alone needs no other font");
        assert_eq!((fonts.face_for("λ", 0), fonts.face_for("泉", 0), fonts.face_for("ω", 0)), (Some(OWN_FACES), None, Some(OWN_FACES)));
        assert_eq!(fonts.characters.len(), 1);
        let ranges = fonts.characters.values().next().unwrap();
        assert!(ranges.windows(2).all(|pair| pair[0].1 + 1 < pair[1].0), "in order and apart");
        let greek = ttf_parser::Face::parse(include_bytes!("../../../assets/fonts/newcm-math.otf"), 0).unwrap();
        assert!(draws(&greek, "λ ω\u{200d}") && !draws(&greek, "泉"));
    }

    #[::core::prelude::v1::test]
    fn text_from_right_to_left_is_placed_so() {
        let parts = |line: &'static str| directions(line).into_iter().map(|(run, direction)| (&line[run], direction)).collect::<Vec<_>>();
        assert_eq!(parts("ab אבג cd"), [("ab ", Direction::LeftToRight), ("אבג", Direction::RightToLeft), (" cd", Direction::LeftToRight)]);
        assert_eq!(parts("אב 12").iter().map(|(part, _)| *part).collect::<Vec<_>>(), ["12", "אב "]);
    }

    #[::core::prelude::v1::test]
    fn a_text_is_laid_out_and_outlined_once_wherever_it_lies() {
        let text = text_box("Laid out once for this test", 17., 123.);
        let contours = text.contours();
        let layout = text.layout();
        assert!(layout.outlines.get().is_some());
        let mut moved = text.clone();
        moved.translate(5., 7.);
        assert!(Arc::ptr_eq(&layout, &moved.layout()));
        let ((x, y), (moved_x, moved_y)) = (contours[0][0], moved.contours()[0][0]);
        assert!((moved_x - x - 5.).abs() < 0.001 && (moved_y - y - 7.).abs() < 0.001);
        assert!(!Arc::ptr_eq(&layout, &TextBox { width: 124., ..text }.layout()));
    }

    #[::core::prelude::v1::test]
    fn layouts_no_longer_asked_for_are_dropped() {
        let layout = |text: String| Arc::new(Layout::new(&mut without_others(), &text_box(&text, 16., 1e5)));
        let mut layouts = Layouts::default();
        layouts.keep(layout("used".into()));
        layouts.keep(layout("unused".into()));
        for index in 0..5 {
            layouts.keep(layout(format!("{index}").repeat(KEPT_BYTES / 2)));
            assert!(layouts.find(&text_box("used", 16., 1e5)).is_some());
        }
        assert!(layouts.find(&text_box("unused", 16., 1e5)).is_none());
        assert!(layouts.newer.len() + layouts.older.len() <= 5);
    }

    #[::core::prelude::v1::test]
    fn the_whole_box_is_the_item() {
        // The Box Is 200 Wide and 20.8 High; the Text Fills Little of It.
        let text = text_box("i", 16., 200.);
        let mut drawing = drawing(vec![Item::Text(text.clone())]);
        let at = |x: f32, y: f32| Point { x, y, pressure: 0.5 };
        let (left, top, right, bottom) = drawing.items[0].bounds();
        assert_eq!((left, top, right), (10., 20., 210.));
        assert!((bottom - 40.8).abs() < 0.001);
        assert_eq!(drawing.item_at(205., 38., 0.), Some(0));
        assert_eq!((drawing.item_at(214., 30., 3.), drawing.item_at(214., 30., 5.)), (None, Some(0)));
        assert!(!drawing.erase(at(230., 30.), 8.));
        assert!(drawing.erase(at(205., 30.), 1.));

        // Growing the Canvas Moves It, and It Is Stacked With What It Overlaps.
        let below = TextBox { x: 500., y: 236., ..text.clone() };
        drawing.items = vec![Item::Text(TextBox { x: -10., ..text.clone() }), Item::Text(text), Item::Text(below)];
        assert_eq!(drawing.arrange(0, Arrange::Forward), Some(1));
        assert_eq!(drawing.arrange(0, Arrange::Back), None);
        assert_eq!(drawing.grow_to_fit(8.), (18., 0.));
        assert_eq!((drawing.width, drawing.height), (738., 265.));
        assert_eq!(drawing.items[0].bounds().0, 28.);
    }

    #[::core::prelude::v1::test]
    fn exports_draw_text_without_fonts() {
        let text = |text: &str| {
            Item::Text(TextBox {
                x: 0.,
                y: 0.,
                ..text_box(text, 100., 700.)
            })
        };
        let filled = drawing(vec![text("■I")]);
        let pixels = |drawing: &Drawing| {
            let bytes = png(drawing, 1., Colour::light, None, |_| None).expect("a drawing with text exports");
            image::load_from_memory(&bytes).unwrap().into_rgba8()
        };
        let drawn = pixels(&drawing(vec![text("I")]));
        let red = drawn.enumerate_pixels().filter(|(.., pixel)| pixel.0 == [0xc2, 0x3b, 0x22, 255]).map(|(_, y, _)| y).collect::<Vec<_>>();
        let baseline = first_baseline(100.);
        assert!(red.len() > 300);
        assert!((*red.iter().max().unwrap() as f32 + 1. - baseline).abs() <= 1.);

        let ink = |out: &str| out.matches("<path").count() == 1 && out.contains("#c23b22") && !out.contains("<text");
        assert!(ink(&svg(&filled, &filled.items.iter().collect::<Vec<_>>())));
        assert!(ink(&svg_document(&filled, Colour::light, None, |_| None)));
        assert_eq!(filled.layers().len(), 1);

        // Text That Draws Nothing Does Not Stop the Rest.
        let empty = drawing(vec![text(""), text("  "), text("I")]);
        assert_eq!(pixels(&empty), drawn);
        assert!(ink(&svg_document(&empty, Colour::light, None, |_| None)));
        assert!(Item::contours(&text("")).is_some());

        // Over an Image It Is an Annotation Like Any Other.
        let overlay = Drawing::overlay("size 1600 1000\ntext red 40 10,20 300 \"Here\"").unwrap();
        assert_eq!((overlay.items.len(), overlay.over(&"0".repeat(64)).layers().len()), (1, 2));
    }
}
