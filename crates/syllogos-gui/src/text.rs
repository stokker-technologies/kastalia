/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Renders block markup as one styled text run, so it wraps like the editor's text, and maps clicks on
// it back to references and to caret offsets in the source.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::ops::Range;

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::theme::{MONO, Palette, SANS};
use syllogos_domain::markup::{InlineKind, ReferenceKind, parse};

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

    /// Bytes of source before the displayed text starts, such as an opening backtick.
    lead: usize,
}

/// What a click on rendered text hit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hit {
    Reference(String),
    Caret(usize),
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Rendered {
    pub fn new(source: &str, palette: &Palette) -> Self {
        let mut out = Self::default();
        for inline in parse(source) {
            let start = out.text.len();
            out.text.push_str(&inline.text);
            let mut font = font(if inline.style.raw || inline.style.math { MONO } else { SANS });
            if inline.style.strong {
                font.weight = FontWeight::BOLD;
            }
            if inline.style.emph || inline.style.math {
                font.style = FontStyle::Italic;
            }
            let (color, background, reference) = match &inline.kind {
                InlineKind::Reference { title, kind } => {
                    let color = match kind {
                        ReferenceKind::Link => palette.link,
                        ReferenceKind::Tag => palette.bronze,
                    };
                    (color, None, Some(title.clone()))
                }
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
                underline: None,
                strikethrough: None,
            });
            out.pieces.push(Piece {
                display: start..out.text.len(),
                source: inline.source,
                reference,
                lead,
            });
        }
        out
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
        let offset = display.saturating_sub(piece.display.start);
        Hit::Caret((piece.source.start + piece.lead + offset).min(piece.source.end))
    }
}

/* === Public Functions === */

/// The element painting `rendered`, or an empty line that keeps the block's height.
pub fn element(rendered: &Rendered) -> StyledText {
    if rendered.text.is_empty() {
        return StyledText::new(" ");
    }
    StyledText::new(rendered.text.clone()).with_runs(rendered.runs.clone())
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn hits_map_display_offsets_back_to_source() {
        let source = "see *bold* and [[Rust]] `raw`";
        let rendered = Rendered::new(source, &Palette::light());
        assert_eq!(rendered.text, "see bold and Rust raw");
        assert_eq!(rendered.hit(5), Hit::Caret(6));
        assert_eq!(rendered.hit(14), Hit::Reference("Rust".into()));
        assert_eq!(rendered.hit(19), Hit::Caret(26));
    }
}
