/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Values shared between the archive reader, text conversion and layout.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

use std::collections::HashMap;
use std::ops::Range;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Package metadata, reading order and table of contents.
#[derive(Clone, Debug)]
pub struct Info {
    pub title: String,
    pub language: Option<String>,
    /// Whether the spine progresses from right to left.
    pub rtl: bool,
    /// Includes non-linear items, in spine order.
    pub chapters: Vec<ChapterInfo>,
    pub contents: Vec<NavItem>,
}

/// A spine item with its first navigation label, when available.
#[derive(Clone, Debug)]
pub struct ChapterInfo {
    /// Decoded path relative to the archive root.
    pub href: String,
    pub title: Option<String>,
}

/// A navigation target in canonical chapter coordinates.
#[derive(Clone, Debug)]
pub struct NavItem {
    pub label: String,
    pub chapter: usize,
    pub offset: usize,
    pub children: Vec<NavItem>,
}

/// Canonical text for layout, search and persisted highlights.
///
/// All offsets count Unicode scalars (`char`), starting at zero. Ranges are half-open.
/// XML entities are decoded. Sequences of space, tab, CR and LF collapse to one
/// space across inline boundaries except in `pre`. A `br` inserts LF and table
/// cells are separated by two spaces. Each block is trimmed of XML whitespace
/// and normalized to NFC as a whole, even across runs. Blocks are joined by one
/// LF, including empty image and rule blocks. Separators belong to neither block.
/// List markers and image descriptions are outside the text.
#[derive(Debug, Default)]
pub struct Chapter {
    pub text: String,
    pub blocks: Vec<Block>,
    /// Element IDs mapped to their first character or empty block position.
    pub anchors: HashMap<String, usize>,
}

/// One layout unit with contiguous, non-overlapping runs covering its range.
#[derive(Debug)]
pub struct Block {
    pub kind: BlockKind,
    pub range: Range<usize>,
    pub runs: Vec<Run>,
}

/// One uniformly styled span in chapter coordinates.
#[derive(Debug)]
pub struct Run {
    pub range: Range<usize>,
    pub style: Style,
}

/// Inline attributes inherited from enclosing elements.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub emphasis: bool,
    pub strong: bool,
    pub code: bool,
    pub superscript: bool,
    pub subscript: bool,
    /// Original href for use with [`crate::Book::resolve`].
    pub link: Option<String>,
    pub small: bool,
}

/// An archive member and its manifest media type.
#[derive(Debug)]
pub struct Resource {
    pub bytes: Vec<u8>,
    pub media_type: String,
}

/// A search hit in canonical chapter coordinates.
#[derive(Debug, PartialEq, Eq)]
pub struct Match {
    pub chapter: usize,
    pub range: Range<usize>,
}

/* === Enums === */

/// Structural role for layout. Heading levels start at one and list depths at zero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockKind {
    Heading(u8),
    Paragraph,
    Quote,
    ListItem { depth: u8, marker: String },
    Preformatted,
    Image { href: String, alt: String },
    Caption,
    Rule,
    TableRow,
    Footnote,
}

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
