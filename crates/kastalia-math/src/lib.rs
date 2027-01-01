/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Typesets the math formulas in block text with Typst. A formula is laid out with the bundled New
// Computer Modern Math font, rasterized to a coverage mask at the display's scale and cached by its
// source, size and scale, so a block is typeset once and drawing it again costs a lookup. The mask
// carries no colour: the view tints it, so a theme change never typesets again.
//
// Formulas typeset here are math only. Typst's `#` code mode is refused in this process, so a formula
// cannot loop or allocate without end; one that uses code is typeset by a sandboxed worker instead,
// through [`snippet`], as are the Typst function calls written in block text. [`docs`] describes
// the functions a call can name, from Typst's own documentation.

/* === Modules === */

pub mod docs;
pub mod error;
pub mod snippet;

/* === Re-Exports === */

pub use error::{Error, Result};
pub use snippet::metadata;

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

// Third Party Imports
use typst::diag::{FileError, FileResult};
use typst::foundations::{Bytes, Datetime, Duration};
use typst::introspection::{MetadataElem, Tag};
use typst::layout::{Abs, Frame, FrameItem, Point};
use typst::syntax::{FileId, Source};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};
use typst_layout::PagedDocument;
use typst_render::RenderOptions;
use typst_svg::SvgOptions;

// Local Imports

/* === Constants === */

/// New Computer Modern Math, the font Typst itself sets math in.
const MATH_FONT: &[u8] = include_bytes!("../../../assets/fonts/newcm-math.otf");

/// Cached formulas kept before the cache starts over, far more than any open page shows.
const CACHE_LIMIT: usize = 4096;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// One formula to typeset.
#[derive(Clone, Debug, PartialEq)]
pub struct Request<'a> {
    /// The formula between its dollar signs, spaces included.
    pub source: &'a str,

    /// The text size in logical pixels; the formula is set at the same size.
    pub size: f32,

    /// Device pixels per logical pixel.
    pub scale: f32,
}

/// A typeset formula: its size in logical pixels and its coverage mask in device pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Formula {
    pub width: f32,
    pub height: f32,

    /// Distance from the top to the baseline, in logical pixels.
    pub baseline: f32,

    /// Whether this is display math, set on a line of its own.
    pub display: bool,

    pub pixel_width: u32,
    pub pixel_height: u32,

    /// One coverage byte per device pixel, row by row.
    pub mask: Vec<u8>,
}

/// A typeset formula as vector SVG, for a page that sets its own colours: its glyphs are filled with
/// `currentColor`. Lengths are in logical pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
    pub svg: String,
    pub width: f32,
    pub height: f32,

    /// Distance from the top to the baseline.
    pub baseline: f32,

    /// Whether this is display math, set on a line of its own.
    pub display: bool,
}

/// The fonts and standard library every formula is laid out with.
pub struct Typesetter {
    library: LazyHash<Library>,
    book: LazyHash<FontBook>,
    fonts: Vec<Font>,
}

/// Typesetting with a cache in front, shared across threads. The fonts load on first use, so
/// starting the app costs nothing until a formula is shown.
#[derive(Default)]
pub struct Formulas {
    typesetter: OnceLock<Typesetter>,
    cache: Mutex<HashMap<Key, Arc<Result<Formula>>>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    source: String,
    size: u32,
    scale: u32,
}

/// The one-file world a formula compiles in.
struct Sheet<'a> {
    typesetter: &'a Typesetter,
    source: Source,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Typesetter {
    pub fn new() -> Self {
        let fonts: Vec<Font> = Font::iter(Bytes::new(MATH_FONT)).collect();
        Self {
            library: LazyHash::new(Library::builder().build()),
            book: LazyHash::new(FontBook::from_fonts(&fonts)),
            fonts,
        }
    }

    /// Lays out and rasterizes one formula.
    pub fn typeset(&self, request: &Request) -> Result<Formula> {
        let document = self.lay_out(request.source, request.size)?;
        let page = document.pages().first().ok_or(Error::Empty)?;
        let size = page.frame.size();
        let pixmap = typst_render::render(
            page,
            &RenderOptions {
                pixel_per_pt: f64::from(request.scale).into(),
                render_bleed: false,
            },
        );
        Ok(Formula {
            width: size.x.to_pt() as f32,
            height: size.y.to_pt() as f32,
            baseline: line(&page.frame).to_pt() as f32,
            display: is_display(request.source),
            pixel_width: pixmap.width(),
            pixel_height: pixmap.height(),
            mask: pixmap.pixels().iter().map(|pixel| pixel.alpha()).collect(),
        })
    }

    /// Lays out one formula at `size` logical pixels as SVG.
    pub fn outline(&self, source: &str, size: f32) -> Result<Outline> {
        let document = self.lay_out(source, size)?;
        let page = document.pages().first().ok_or(Error::Empty)?;
        let extent = page.frame.size();
        // Without Code a Formula Cannot Set a Colour, So Every Fill and Stroke Is the Text's Black.
        let svg =
            typst_svg::svg(page, &SvgOptions::default()).replace("\"#000000\"", "\"currentColor\"").replace("\"#000\"", "\"currentColor\"");
        Ok(Outline {
            svg,
            width: extent.x.to_pt() as f32,
            height: extent.y.to_pt() as f32,
            baseline: line(&page.frame).to_pt() as f32,
            display: is_display(source),
        })
    }

    fn lay_out(&self, source: &str, size: f32) -> Result<PagedDocument> {
        if source.trim().is_empty() {
            return Err(Error::Empty);
        }
        if has_code(source) {
            return Err(Error::Code);
        }
        let sheet = Sheet {
            typesetter: self,
            source: Source::detached(document(source, size)),
        };
        typst::compile(&sheet)
            .output
            .map_err(|errors| Error::Typst(errors.iter().map(|error| error.message.to_string()).collect::<Vec<_>>().join("; ")))
    }
}

impl Default for Typesetter {
    fn default() -> Self {
        Self::new()
    }
}

impl Formulas {
    pub fn new() -> Self {
        Self::default()
    }

    /// The formula for `request`, typeset on the first call and read from the cache after it.
    /// Failures are cached too, so a broken formula is not compiled on every frame.
    pub fn get(&self, request: &Request) -> Arc<Result<Formula>> {
        let key = Key {
            source: request.source.to_owned(),
            size: request.size.to_bits(),
            scale: request.scale.to_bits(),
        };
        if let Some(formula) = self.cache.lock().unwrap_or_else(|poison| poison.into_inner()).get(&key) {
            return formula.clone();
        }
        // Typeset Outside the Lock, So Other Threads Can Read the Cache Meanwhile.
        let formula = Arc::new(self.typesetter.get_or_init(Typesetter::new).typeset(request));
        let mut cache = self.cache.lock().unwrap_or_else(|poison| poison.into_inner());
        if cache.len() >= CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(key, formula.clone());
        formula
    }

    /// The number of cached formulas.
    pub fn len(&self) -> usize {
        self.cache.lock().unwrap_or_else(|poison| poison.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Forgets every cached formula.
    pub fn clear(&self) {
        self.cache.lock().unwrap_or_else(|poison| poison.into_inner()).clear();
    }
}

impl World for Sheet<'_> {
    fn library(&self) -> &LazyHash<Library> {
        &self.typesetter.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        &self.typesetter.book
    }

    fn main(&self) -> FileId {
        self.source.id()
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.source.id() {
            return Ok(self.source.clone());
        }
        Err(FileError::AccessDenied)
    }

    fn file(&self, _id: FileId) -> FileResult<Bytes> {
        Err(FileError::AccessDenied)
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.typesetter.fonts.get(index).cloned()
    }

    fn today(&self, _offset: Option<Duration>) -> Option<Datetime> {
        None
    }
}

/* === Public Functions === */

/// Whether a formula is display math: as in Typst, a space after the opening and before the closing
/// dollar sign sets it on a line of its own.
pub fn is_display(source: &str) -> bool {
    source.len() >= 2 && source.starts_with(char::is_whitespace) && source.ends_with(char::is_whitespace)
}

/* === Private Functions === */

/// Whether a formula enters Typst code mode with an unescaped `#`.
pub fn has_code(source: &str) -> bool {
    let mut chars = source.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '#' => return true,
            _ => {}
        }
    }
    false
}

/// The Typst document for one formula: a page that fits the formula's ink, with no margin or fill.
/// The invisible mark after the formula sits on its line's baseline, which the page's size and a
/// lone glyph do not tell; the spaces of no width keep it in the line.
fn document(source: &str, size: f32) -> String {
    format!(
        "#set page(width: auto, height: auto, margin: 0pt, fill: none)\n\
         #set text(font: \"New Computer Modern Math\", size: {size}pt, top-edge: \"bounds\", bottom-edge: \"bounds\")\n\
         #set par(spacing: 0pt)\n\
         ${source}$#h(0pt)#metadata(none)#h(0pt)"
    )
}

/// The baseline of a formula laid out by [`document`], from the page's top.
fn line(frame: &Frame) -> Abs {
    marked(frame, Point::zero()).or_else(|| baseline(frame, Point::zero())).unwrap_or(frame.size().y)
}

/// Where [`document`]'s mark sits, from the page's top.
fn marked(frame: &Frame, offset: Point) -> Option<Abs> {
    frame.items().find_map(|(position, item)| match item {
        FrameItem::Tag(Tag::Start(element, _)) if element.is::<MetadataElem>() => Some((offset + *position).y),
        FrameItem::Group(group) => marked(&group.frame, offset + *position),
        _ => None,
    })
}

/// The baseline of the first line in `frame`, from the page's top.
pub(crate) fn baseline(frame: &Frame, offset: Point) -> Option<Abs> {
    for (position, item) in frame.items() {
        let at = offset + *position;
        let group = match item {
            FrameItem::Group(group) => group,
            // Text Is Placed by Its Baseline.
            FrameItem::Text(_) => return Some(at.y),
            _ => continue,
        };
        if group.frame.has_baseline() {
            return Some(at.y + group.frame.baseline());
        }
        if let Some(found) = baseline(&group.frame, at) {
            return Some(found);
        }
    }
    None
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn request(source: &str) -> Request<'_> {
        Request { source, size: 16., scale: 2. }
    }

    #[::core::prelude::v1::test]
    fn inline_formulas_sit_on_the_baseline() {
        let formula = Typesetter::new().typeset(&request("a^2 + b^2")).unwrap();
        assert!(!formula.display);
        assert!(formula.width > 30. && formula.height > 8.);
        assert!(formula.baseline > 0. && formula.baseline <= formula.height);
        assert_eq!(formula.pixel_width, (formula.width * 2.).round() as u32);
        assert_eq!(formula.mask.len(), (formula.pixel_width * formula.pixel_height) as usize);
        assert!(formula.mask.iter().any(|&alpha| alpha >= 250));
    }

    #[::core::prelude::v1::test]
    fn every_inline_formula_reaches_as_far_below_the_baseline_as_its_ink() {
        let typesetter = Typesetter::new();
        let depth = |source: &str| {
            let formula = typesetter.typeset(&request(source)).unwrap();
            formula.height - formula.baseline
        };
        // An `M` Stands on the Baseline and Adds No Depth, and With It the Line Is More Than One Glyph.
        for source in ["xi", "x", "p", "Q", "beta", "a/b", "x_1", "sqrt(y)", "integral", "a^2 + b^2"] {
            let (alone, beside) = (depth(source), depth(&format!("M {source}")));
            assert!((alone - beside).abs() < 0.01, "{source}: {alone} alone, {beside} beside a letter");
        }
        assert!(depth("xi") > 2., "a xi hangs below the line");
        assert!(depth("x") < 0.5, "an x stands on it");
    }

    #[::core::prelude::v1::test]
    fn spaces_inside_the_dollars_make_display_math() {
        let typesetter = Typesetter::new();
        let display = typesetter.typeset(&request(" sum_(i=1)^n i ")).unwrap();
        let inline = typesetter.typeset(&request("sum_(i=1)^n i")).unwrap();
        assert!(display.display);
        assert!(display.height > inline.height);
    }

    #[::core::prelude::v1::test]
    fn code_mode_and_errors_are_refused() {
        let typesetter = Typesetter::new();
        assert_eq!(typesetter.typeset(&request("#read(\"/etc/passwd\")")), Err(Error::Code));
        assert_eq!(typesetter.typeset(&request("  ")), Err(Error::Empty));
        assert!(typesetter.typeset(&request("\\# x")).is_ok());
        assert!(matches!(typesetter.typeset(&request("frac(1")), Err(Error::Typst(_))));
    }

    #[::core::prelude::v1::test]
    fn the_cache_typesets_once_per_source_and_scale() {
        let formulas = Formulas::new();
        let first = formulas.get(&request("x"));
        assert!(Arc::ptr_eq(&first, &formulas.get(&request("x"))));
        formulas.get(&Request { scale: 1., ..request("x") });
        formulas.get(&request("y"));
        assert_eq!(formulas.len(), 3);
    }
}
