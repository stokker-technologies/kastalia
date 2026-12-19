/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Renders block markup as one styled text run, so it wraps like the editor's text, and maps clicks on
// it back to references and to caret offsets in the source. A block with typeset formulas becomes a
// row of words and formula images instead, since a text run cannot hold an image; a formula that
// does not typeset stays in the text as its source.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::ops::Range;

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::math::{Math, Shown};
use crate::theme::{MONO, Palette, SANS};
use kastalia_domain::markup::{Inline, InlineKind, ReferenceKind, parse};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Block text ready to paint, with what each displayed byte came from.
#[derive(Clone, Debug, Default)]
pub struct Rendered {
    pub text: String,
    pub runs: Vec<TextRun>,
    pieces: Vec<Piece>,
}

#[derive(Clone, Debug)]
struct Piece {
    display: Range<usize>,
    source: Range<usize>,
    reference: Option<String>,
    url: Option<String>,

    /// Bytes of source before the displayed text starts, such as an opening backtick.
    lead: usize,
}

/// A block's rendered text: one run, or words and formulas when it has formulas that typeset.
#[derive(Clone, Debug)]
pub enum Body {
    Text(Rendered),
    Segments(Vec<Segment>),
}

/// One piece of a block with formulas: a word with its trailing space, or a typeset formula.
#[derive(Clone, Debug)]
pub enum Segment {
    Text(Rendered),
    Formula {
        shown: Shown,

        /// Where the caret lands when the formula is clicked: just inside its opening dollar sign.
        caret: usize,
    },
}

/// What a click on rendered text hit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hit {
    Reference(String),
    Url(String),
    Caret(usize),
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Rendered {
    pub fn new(source: &str, palette: &Palette) -> Self {
        Self::from_inlines(&parse(source), palette)
    }

    fn from_inlines(inlines: &[Inline], palette: &Palette) -> Self {
        let mut out = Self::default();
        for inline in inlines {
            let start = out.text.len();
            out.text.push_str(&inline.text);
            let mut font = font(if inline.style.raw || inline.style.math { MONO } else { SANS });
            if inline.style.strong {
                font.weight = FontWeight::BOLD;
            }
            if inline.style.emph || inline.style.math {
                font.style = FontStyle::Italic;
            }
            let url = match &inline.kind {
                InlineKind::Url(url) => Some(url.clone()),
                _ => None,
            };
            let (color, background, reference) = match &inline.kind {
                InlineKind::Reference { title, kind } => {
                    let color = match kind {
                        ReferenceKind::Link => palette.link,
                        ReferenceKind::Tag => palette.bronze,
                    };
                    (color, None, Some(title.clone()))
                }
                InlineKind::Url(_) => (palette.link, None, None),
                InlineKind::Plain if inline.style.raw => (palette.ink, Some(palette.plate), None),
                InlineKind::Plain if inline.style.math => (palette.accent, None, None),
                InlineKind::Plain => (palette.ink, None, None),
            };
            let lead = usize::from(inline.style.raw || inline.style.math);
            out.runs.push(TextRun {
                len: inline.text.len(),
                font,
                color,
                background_color: background,
                underline: url.is_some().then(|| UnderlineStyle {
                    thickness: px(1.),
                    color: Some(palette.link.opacity(0.5)),
                    wavy: false,
                }),
                strikethrough: None,
            });
            out.pieces.push(Piece {
                display: start..out.text.len(),
                source: inline.source.clone(),
                reference,
                url,
                lead,
            });
        }
        out
    }

    /// The displayed bytes in `range`, keeping where each came from in the source.
    fn slice(&self, range: Range<usize>) -> Self {
        let mut out = Self {
            text: self.text[range.clone()].to_owned(),
            ..Self::default()
        };
        let mut start = 0;
        for run in &self.runs {
            let end = start + run.len;
            let (from, to) = (start.max(range.start), end.min(range.end));
            if from < to {
                out.runs.push(TextRun { len: to - from, ..run.clone() });
            }
            start = end;
        }
        for piece in &self.pieces {
            let (from, to) = (piece.display.start.max(range.start), piece.display.end.min(range.end));
            if from < to {
                out.pieces.push(Piece {
                    display: from - range.start..to - range.start,
                    source: piece.source.clone(),
                    reference: piece.reference.clone(),
                    url: piece.url.clone(),
                    lead: piece.lead + from - piece.display.start,
                });
            }
        }
        out
    }

    /// The text with the source byte ranges in `marks` painted on a background, such as find matches.
    /// A mark inside a link or tag paints the whole link, whose shown text differs from its source.
    pub fn mark(mut self, marks: &[(Range<usize>, Hsla)]) -> Self {
        for (source, color) in marks {
            for piece in &self.pieces {
                let start = piece.source.start + piece.lead;
                let display = if piece.reference.is_some() {
                    (source.start < piece.source.end && source.end > piece.source.start).then(|| piece.display.clone())
                } else {
                    let (from, to) = (source.start.max(start), source.end.min(start + piece.display.len()));
                    (from < to).then(|| piece.display.start + from - start..piece.display.start + to - start)
                };
                if let Some(display) = display.filter(|range| !range.is_empty()) {
                    self.runs = paint(&self.runs, display, *color);
                }
            }
        }
        self
    }

    /// The text split after each run of whitespace, so the words can wrap around formulas.
    fn words(&self) -> Vec<Self> {
        let mut words = Vec::new();
        let mut start = 0;
        let mut spacing = false;
        for (index, c) in self.text.char_indices() {
            if spacing && !c.is_whitespace() {
                words.push(self.slice(start..index));
                start = index;
            }
            spacing = c.is_whitespace();
        }
        if start < self.text.len() {
            words.push(self.slice(start..self.text.len()));
        }
        words
    }

    /// What lies under a displayed byte offset: a reference, or the matching caret in the source.
    pub fn hit(&self, display: usize) -> Hit {
        let Some(piece) = self.pieces.iter().find(|piece| piece.display.contains(&display)).or(self.pieces.last()) else {
            return Hit::Caret(0);
        };
        if let Some(title) = &piece.reference {
            if piece.display.contains(&display) {
                return Hit::Reference(title.clone());
            }
            return Hit::Caret(piece.source.end);
        }
        if let Some(url) = &piece.url
            && piece.display.contains(&display)
        {
            return Hit::Url(url.clone());
        }
        let offset = display.saturating_sub(piece.display.start);
        Hit::Caret((piece.source.start + piece.lead + offset).min(piece.source.end))
    }
}

impl Body {
    /// The body with source ranges painted, as [`Rendered::mark`] does.
    pub fn mark(self, marks: &[(Range<usize>, Hsla)]) -> Self {
        if marks.is_empty() {
            return self;
        }
        match self {
            Self::Text(rendered) => Self::Text(rendered.mark(marks)),
            Self::Segments(segments) => Self::Segments(
                segments
                    .into_iter()
                    .map(|segment| match segment {
                        Segment::Text(rendered) => Segment::Text(rendered.mark(marks)),
                        formula => formula,
                    })
                    .collect(),
            ),
        }
    }
}

/* === Public Functions === */

/// The rendered text of the block `source`.
pub fn body(source: &str, palette: &Palette, math: &Math) -> Body {
    match segments(source, palette, math) {
        Some(segments) => Body::Segments(segments),
        None => Body::Text(Rendered::new(source, palette)),
    }
}

/// The words and formulas of a block with at least one formula that typesets, or `None` when the
/// block is plain text and renders as one run.
pub fn segments(source: &str, palette: &Palette, math: &Math) -> Option<Vec<Segment>> {
    let inlines = parse(source);
    if !inlines.iter().any(|inline| inline.style.math) {
        return None;
    }
    let mut segments = Vec::new();
    let mut pending: Vec<Inline> = Vec::new();
    let mut typeset = false;
    for inline in inlines {
        let shown = inline.style.math.then(|| math.shown(&inline.text, palette.ink)).flatten();
        let Some(shown) = shown else {
            pending.push(inline);
            continue;
        };
        typeset = true;
        flush(&mut pending, palette, &mut segments);
        segments.push(Segment::Formula { shown, caret: inline.source.start + 1 });
    }
    flush(&mut pending, palette, &mut segments);
    // Display Math Breaks the Line Itself, So the Spaces Around It Would Only Indent the Next Line.
    let display = |segment: Option<&Segment>| matches!(segment, Some(Segment::Formula { shown, .. }) if shown.display);
    let keep: Vec<bool> = (0..segments.len())
        .map(|index| {
            let blank = matches!(&segments[index], Segment::Text(word) if word.text.trim().is_empty());
            !(blank && (display(index.checked_sub(1).and_then(|before| segments.get(before))) || display(segments.get(index + 1))))
        })
        .collect();
    let mut keep = keep.into_iter();
    segments.retain(|_| keep.next().unwrap_or(true));
    typeset.then_some(segments)
}

/// The element painting `rendered`, or an empty line that keeps the block's height.
/// A key for a rendered run, to tell runs apart between frames.
pub fn fingerprint(rendered: &Rendered) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    rendered.text.hash(&mut hasher);
    hasher.finish()
}

pub fn element(rendered: &Rendered) -> StyledText {
    if rendered.text.is_empty() {
        return StyledText::new(" ");
    }
    StyledText::new(rendered.text.clone()).with_runs(rendered.runs.clone())
}

/* === Private Functions === */

/// Moves the pending text runs into `segments`, one word each.
/// `runs` with the displayed bytes in `range` on `color`, splitting the runs it cuts.
fn paint(runs: &[TextRun], range: Range<usize>, color: Hsla) -> Vec<TextRun> {
    let mut out = Vec::with_capacity(runs.len() + 2);
    let mut start = 0;
    for run in runs {
        let end = start + run.len;
        let cuts = [start, range.start.clamp(start, end), range.end.clamp(start, end), end];
        for pair in cuts.windows(2) {
            if pair[0] < pair[1] {
                let inside = pair[0] >= range.start && pair[1] <= range.end;
                out.push(TextRun {
                    len: pair[1] - pair[0],
                    background_color: if inside { Some(color) } else { run.background_color },
                    ..run.clone()
                });
            }
        }
        start = end;
    }
    out
}

fn flush(pending: &mut Vec<Inline>, palette: &Palette, segments: &mut Vec<Segment>) {
    if pending.is_empty() {
        return;
    }
    segments.extend(Rendered::from_inlines(pending, palette).words().into_iter().map(Segment::Text));
    pending.clear();
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn marks_paint_source_ranges_on_the_shown_text() {
        let palette = Palette::light();
        let color = palette.accent;
        // Shown as "a bold word": the Mark on the Source's "bold" Falls Inside the Asterisks.
        let rendered = Rendered::new("a *bold* word", &palette).mark(&[(3..7, color)]);
        let painted: Vec<(usize, bool)> = rendered.runs.iter().map(|run| (run.len, run.background_color == Some(color))).collect();
        assert_eq!(painted, [(2, false), (4, true), (5, false)]);
    }

    #[::core::prelude::v1::test]
    fn hits_map_display_offsets_back_to_source() {
        let source = "see *bold* and [[Rust]] `raw`";
        let rendered = Rendered::new(source, &Palette::light());
        assert_eq!(rendered.text, "see bold and Rust raw");
        assert_eq!(rendered.hit(5), Hit::Caret(6));
        assert_eq!(rendered.hit(14), Hit::Reference("Rust".into()));
        assert_eq!(rendered.hit(19), Hit::Caret(26));
    }

    #[::core::prelude::v1::test]
    fn words_keep_their_source_offsets() {
        let source = "see *bold text* and [[Rust]]";
        let words = Rendered::new(source, &Palette::light()).words();
        let texts: Vec<_> = words.iter().map(|word| word.text.as_str()).collect();
        assert_eq!(texts, ["see ", "bold ", "text ", "and ", "Rust"]);
        assert_eq!(words[2].runs.iter().map(|run| run.len).sum::<usize>(), 5);
        assert_eq!(words[2].hit(1), Hit::Caret(11));
        assert_eq!(words[4].hit(0), Hit::Reference("Rust".into()));
    }

    #[::core::prelude::v1::test]
    fn blocks_with_formulas_split_into_words_and_images() {
        let math = Math::new();
        let palette = Palette::light();
        assert!(segments("no math here", &palette, &math).is_none());
        assert!(segments("broken $frac(1$ only", &palette, &math).is_none());
        let segments = segments("so $a^2$ holds", &palette, &math).unwrap();
        assert_eq!(segments.len(), 4);
        assert!(matches!(&segments[0], Segment::Text(word) if word.text == "so "));
        assert!(matches!(&segments[1], Segment::Formula { caret: 4, .. }));
        assert!(matches!(&segments[2], Segment::Text(word) if word.text == " "));
        assert!(matches!(&segments[3], Segment::Text(word) if word.text == "holds" && word.hit(1) == Hit::Caret(10)));
    }

    #[::core::prelude::v1::test]
    fn display_math_drops_the_spaces_around_it() {
        let math = Math::new();
        let segments = segments("so $ x^2 $ ends", &Palette::light(), &math).unwrap();
        let texts: Vec<_> = segments
            .iter()
            .map(|segment| match segment {
                Segment::Text(word) => word.text.as_str(),
                Segment::Formula { .. } => "$",
            })
            .collect();
        assert_eq!(texts, ["so ", "$", "ends"]);
    }
}
