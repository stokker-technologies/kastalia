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
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};

// Third Party Imports
use fontdb::{Database, FaceInfo, ID, Stretch, Style, Weight};
use rustybuzz::ttf_parser::{self, GlyphId, OutlineBuilder};
use rustybuzz::{Direction, Face, UnicodeBuffer};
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
    pub text: String,
}

/// Text broken into lines, and its outlines once something asks for them.
#[derive(Debug)]
struct Layout {
    text: String,
    size: f32,
    width: f32,
    lines: Vec<String>,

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
    /// Roboto first, then each fallback once a character needed it.
    faces: Vec<Face<'static>>,
    loaded: HashMap<ID, usize>,

    /// The machine's fonts in the order they are asked, listed when Roboto first lacks a character.
    installed: Option<(Database, Vec<ID>)>,

    /// The characters of each installed font looked into so far, as ranges in rising order.
    characters: HashMap<ID, Vec<(u32, u32)>>,

    /// The face each grapheme Roboto lacks is drawn with, if any has it.
    chosen: HashMap<String, Option<usize>>,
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

/* === Traits === */

/* === Implementations === */

impl TextBox {
    /// The height of a line, in parts of the text size.
    pub const LINE_HEIGHT: f32 = 1.3;

    /// What a tab in the text shows as.
    pub const TAB: &str = "    ";

    /// The text as it is shown: wrapped at the box's width, with its own line breaks kept. There is
    /// always at least one line, so an empty box has a height.
    pub fn lines(&self) -> Vec<String> {
        self.layout().lines.clone()
    }

    pub fn height(&self) -> f32 {
        self.layout().lines.len() as f32 * self.line_height()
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
        self.y + index as f32 * self.line_height() + first_baseline(self.used_size())
    }

    /// The closed polygons of the text's glyphs. The box at the origin is outlined once.
    pub(crate) fn contours(&self) -> Contours {
        let layout = self.layout();
        let outlines = layout.outlines.get_or_init(|| layout.outline(&mut fonts()));
        outlines.iter().map(|polygon| polygon.iter().map(|(x, y)| (x + self.x, y + self.y)).collect()).collect()
    }

    /// The left, top, right and bottom of the whole box, however little of it the text fills.
    pub(crate) fn bounds(&self) -> (f32, f32, f32, f32) {
        (self.x, self.y, self.x + self.used_width(), self.y + self.height())
    }

    /// The left, top, right and bottom of the lines in the box, which can be narrower than it.
    pub(crate) fn filled(&self) -> (f32, f32, f32, f32) {
        let (left, top, right, bottom) = self.bounds();
        (left, top, right.min(left + self.layout().widths.0 * self.used_size()), bottom)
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
            "text {} {} {},{} {} \"",
            self.colour.name(),
            number(self.used_size()),
            number(self.x),
            number(self.y),
            number(self.used_width())
        );
        for character in self.text.chars() {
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
        out.push('"');
    }

    /// Reads a whole `text` line, or nothing when any part of it does not read.
    pub(crate) fn parse(line: &str) -> Option<Self> {
        let (head, quoted) = line.split_once('"')?;
        let mut words = head.split_whitespace();
        let finite = |word: &str| word.parse::<f32>().ok().filter(|value| value.is_finite());
        if words.next()? != "text" {
            return None;
        }
        let colour = Colour::named(words.next()?)?;
        let size = finite(words.next()?)?.clamp(MIN_SIZE, MAX_SIZE);
        let (x, y) = words.next()?.split_once(',')?;
        let (x, y) = (finite(x)?, finite(y)?);
        let width = finite(words.next()?).filter(|width| *width > 0.)?.clamp(MIN_WIDTH, MAX_WIDTH);
        if words.next().is_some() {
            return None;
        }
        let text = unescape(quoted.trim_end().strip_suffix('"')?)?;
        Some(Self { colour, size, x, y, width, text })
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
        let (size, width) = (self.used_size(), self.used_width());
        if let Some(layout) = layouts().find(&self.text, size, width) {
            return layout;
        }
        let layout = Arc::new(Layout::new(&mut fonts(), &self.text, size, width));
        layouts().keep(layout.clone());
        layout
    }
}

impl Layout {
    fn new(fonts: &mut Fonts, text: &str, size: f32, width: f32) -> Self {
        let (mut lines, mut widths) = (Vec::new(), (0_f32, f32::INFINITY));
        for line in shown(text).split('\n') {
            let (least, most) = fonts.wrap(line, width / size, &mut lines);
            widths = (widths.0.max(least), widths.1.min(most));
        }
        Self {
            text: text.to_owned(),
            size,
            width,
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
            for glyph in fonts.place(line).0 {
                let face = &fonts.faces[glyph.face];
                let mut flatten = Flatten {
                    contours: &mut contours,
                    origin: (glyph.x * self.size, baseline - glyph.y * self.size),
                    scale: self.size / face.units_per_em() as f32,
                    tolerance: self.size * TOLERANCE,
                    at: (0., 0.),
                };
                face.outline_glyph(glyph.id, &mut flatten);
            }
        }
        contours
    }

    fn key(text: &str, size: f32, width: f32) -> u64 {
        let mut hasher = DefaultHasher::new();
        (text, size.to_bits(), width.to_bits()).hash(&mut hasher);
        hasher.finish()
    }
}

impl Layouts {
    fn find(&mut self, text: &str, size: f32, width: f32) -> Option<Arc<Layout>> {
        let key = Layout::key(text, size, width);
        let same = |layout: &&Arc<Layout>| layout.text == text && layout.size == size && layout.width == width;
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
        self.newer.insert(Layout::key(&layout.text, layout.size, layout.width), layout);
    }
}

impl Fonts {
    /// Roboto, with `installed` to stand in for it, or the machine's own fonts.
    fn new(installed: Option<Database>) -> Self {
        Self {
            faces: Face::from_slice(ROBOTO, 0).into_iter().collect(),
            loaded: HashMap::new(),
            installed: installed.map(in_order),
            characters: HashMap::new(),
            chosen: HashMap::new(),
        }
    }

    /// Breaks `line` into lines no wider than `width` parts of the text size and adds them to `lines`.
    /// Gives the widths that break it the same way: the least, and the first that is too wide.
    fn wrap(&mut self, line: &str, width: f32, lines: &mut Vec<String>) -> (f32, f32) {
        let ends = line.grapheme_indices(true).map(|(start, grapheme)| start + grapheme.len()).collect::<Vec<_>>();
        let breaks = unicode_linebreak::linebreaks(line)
            .map(|(index, _)| index)
            .filter(|index| ends.binary_search(index).is_ok())
            .collect::<Vec<_>>();
        let (mut start, mut least, mut most) = (0, 0_f32, f32::INFINITY);
        loop {
            let ends = &ends[ends.partition_point(|&end| end <= start)..];
            let count = leading(ends.len(), |index| self.place(&line[start..ends[index]]).1 <= width);
            if count == ends.len() {
                lines.push(line[start..].to_owned());
                return (least.max(self.place(&line[start..]).1), most);
            }
            // One Character Is Shown Even Where None Fits.
            let fitting = ends[count.max(1) - 1];
            let allowed = breaks[..breaks.partition_point(|&index| index <= fitting)].last().copied();
            let allowed = allowed.filter(|&index| index > start);
            let end = allowed.unwrap_or(fitting);
            if end == line.len() {
                lines.push(line[start..].to_owned());
                return (least, most);
            }
            // The Line Stays the Same Until It Is Too Narrow or the Next Word, or Character, Fits as Well.
            if count > 0 {
                least = least.max(self.place(&line[start..end]).1);
            }
            let next = match allowed {
                Some(_) => breaks[breaks.partition_point(|&index| index <= end)],
                None => ends[count.max(1)],
            };
            most = most.min(self.place(&line[start..next]).1);
            lines.push(line[start..end].trim_end().to_owned());
            start = end;
        }
    }

    /// The glyphs of `line` from left to right and its width, in parts of the text size.
    fn place(&mut self, line: &str) -> (Vec<Glyph>, f32) {
        let (mut glyphs, mut pen) = (Vec::new(), 0.);
        for (run, direction) in directions(line) {
            let mut pieces = self.pieces(run);
            if direction == Direction::RightToLeft {
                pieces.reverse();
            }
            for (face, piece) in pieces {
                let mut buffer = UnicodeBuffer::new();
                buffer.push_str(&run[piece]);
                buffer.set_direction(direction);
                let unit = 1. / self.faces[face].units_per_em() as f32;
                let shaped = rustybuzz::shape(&self.faces[face], &[], buffer);
                for (info, position) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
                    // Glyph 0 Stands for a Missing Character.
                    let Some(id) = u16::try_from(info.glyph_id).ok().filter(|id| *id != 0) else { continue };
                    glyphs.push(Glyph {
                        face,
                        id: GlyphId(id),
                        x: pen + position.x_offset as f32 * unit,
                        y: position.y_offset as f32 * unit,
                    });
                    pen += position.x_advance as f32 * unit;
                }
            }
        }
        (glyphs, pen)
    }

    /// `run` in pieces drawn with one face each, without the characters no font has.
    fn pieces(&mut self, run: &str) -> Vec<(usize, std::ops::Range<usize>)> {
        let mut pieces: Vec<(usize, std::ops::Range<usize>)> = Vec::new();
        for (start, grapheme) in run.grapheme_indices(true) {
            let Some(face) = self.face_for(grapheme) else { continue };
            let end = start + grapheme.len();
            match pieces.last_mut() {
                Some((last, range)) if *last == face && range.end == start => range.end = end,
                _ => pieces.push((face, start..end)),
            }
        }
        pieces
    }

    /// The face that draws `grapheme`: Roboto, else the first installed font with all of it, else the
    /// first with the character it starts with.
    fn face_for(&mut self, grapheme: &str) -> Option<usize> {
        if self.faces.first().is_some_and(|roboto| covers(roboto, grapheme)) {
            return Some(0);
        }
        if let Some(chosen) = self.chosen.get(grapheme) {
            return *chosen;
        }
        let first = &grapheme[..grapheme.chars().next()?.len_utf8()];
        let chosen = match self.installed_with(grapheme) {
            Some(id) => self.load(id),
            None if first == grapheme => None,
            None if self.faces.first().is_some_and(|roboto| covers(roboto, first)) => Some(0),
            None => self.installed_with(first).and_then(|id| self.load(id)),
        };
        if self.chosen.len() >= KEPT_CHOICES {
            self.chosen.clear();
        }
        self.chosen.insert(grapheme.to_owned(), chosen);
        chosen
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

/// The text as it is drawn: line breaks of every kind as `\n`, tabs as spaces, and no other control
/// characters.
fn shown(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for character in text.replace("\r\n", "\n").chars() {
        match character {
            '\n' | '\r' | '\u{2028}' | '\u{2029}' => shown.push('\n'),
            '\t' => shown.push_str(TextBox::TAB),
            control if control.is_control() => {}
            plain => shown.push(plain),
        }
    }
    shown
}

/// Reads what `TextBox::write` puts between the quotes; `None` for a bare quote, an escape that does
/// not read or one cut short.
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
fn directions(line: &str) -> Vec<(&str, Direction)> {
    let bidi = BidiInfo::new(line, Some(Level::ltr()));
    if !bidi.has_rtl() {
        return vec![(line, Direction::LeftToRight)];
    }
    let mut parts = Vec::new();
    for paragraph in &bidi.paragraphs {
        let (levels, runs) = bidi.visual_runs(paragraph, paragraph.range.clone());
        for run in runs {
            let direction = if levels[run.start].is_rtl() { Direction::RightToLeft } else { Direction::LeftToRight };
            parts.push((&line[run], direction));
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
            colour: Colour::Red,
            size,
            x: 10.,
            y: 20.,
            width,
            text: text.to_owned(),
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
        Layout::new(&mut without_others(), text, size, width).lines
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
            "textual red 16 10,20 200 \"a\"",
        ];
        let (drawing, unread) = Drawing::read(&format!("{}\n  text red 16 10,20 200 \"\\u0060\\`\"  ", bad.join("\n")));
        assert_eq!(unread, (1..=bad.len()).collect::<Vec<_>>());
        assert_eq!(drawing.items, [Item::Text(text_box("``", 16., 200.))]);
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
            let layout = Layout::new(&mut fonts, &text, 16., width);
            for line in &layout.lines {
                assert!(fonts.place(line).1 * 16. <= width + 0.01, "{line:?} at {width}");
            }
            let kept = |text: &str| text.chars().filter(|character| *character != ' ').collect::<String>();
            assert_eq!(kept(&layout.lines.concat()), kept(&text));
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
        let mut width = |text: &str| fonts.place(text).1;
        assert!(width("AV") < width("A") + width("V") - 0.01);
    }

    #[::core::prelude::v1::test]
    fn curves_are_smooth_at_every_size() {
        for size in [8., 64., 2000.] {
            let layout = Layout::new(&mut without_others(), "o", size, 5000.);
            let contours = layout.outline(&mut without_others());
            assert_eq!(contours.len(), 2);
            assert!((16..200).contains(&contours[0].len()), "{} points at {size}", contours[0].len());
        }
    }

    #[::core::prelude::v1::test]
    fn characters_roboto_lacks_come_from_a_font_that_has_them() {
        let mut fonts = with_greek();
        let (glyphs, width) = fonts.place("aλb");
        assert_eq!(glyphs.iter().map(|glyph| glyph.face).collect::<Vec<_>>(), [0, 1, 0]);
        assert!(!Layout::new(&mut fonts, "λ", 16., 100.).outline(&mut fonts).is_empty());

        // With No Such Font They Are Left Out, and the Text Around Them Stays.
        let mut fonts = without_others();
        let (glyphs, narrower) = fonts.place("aλb");
        assert_eq!(glyphs.len(), 2);
        assert!(narrower < width);
        assert_eq!(fonts.chosen["λ"], None);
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
                let mut text_box = TextBox {
                    colour: Colour::Ink,
                    size: 14.,
                    x: 0.,
                    y: 0.,
                    width: 60. + step as f32 * 9.37,
                    text: text.to_owned(),
                };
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
        assert_eq!((fonts.face_for("λ"), fonts.face_for("泉"), fonts.face_for("ω")), (Some(1), None, Some(1)));
        assert_eq!(fonts.characters.len(), 1);
        let ranges = fonts.characters.values().next().unwrap();
        assert!(ranges.windows(2).all(|pair| pair[0].1 + 1 < pair[1].0), "in order and apart");
        let greek = ttf_parser::Face::parse(include_bytes!("../../../assets/fonts/newcm-math.otf"), 0).unwrap();
        assert!(draws(&greek, "λ ω\u{200d}") && !draws(&greek, "泉"));
    }

    #[::core::prelude::v1::test]
    fn text_from_right_to_left_is_placed_so() {
        let parts = directions("ab אבג cd");
        assert_eq!(parts, [("ab ", Direction::LeftToRight), ("אבג", Direction::RightToLeft), (" cd", Direction::LeftToRight)]);
        assert_eq!(directions("אב 12").iter().map(|(part, _)| *part).collect::<Vec<_>>(), ["12", "אב "]);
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
        let layout = |text: String| Arc::new(Layout::new(&mut without_others(), &text, 16., 1e5));
        let mut layouts = Layouts::default();
        layouts.keep(layout("used".into()));
        layouts.keep(layout("unused".into()));
        for index in 0..5 {
            layouts.keep(layout(format!("{index}").repeat(KEPT_BYTES / 2)));
            assert!(layouts.find("used", 16., 1e5).is_some());
        }
        assert!(layouts.find("unused", 16., 1e5).is_none());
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
