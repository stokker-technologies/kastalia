/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Selection and search in displayed page coordinates.

/* === Imports === */

use std::ops::Range;

use kurbo::Vec2;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/* === Types === */

/// Text in reading order with geometry relative to the displayed page's top left.
#[derive(Debug, Default)]
pub struct PageText {
    /// Glyphs in logical order.
    pub glyphs: Vec<Glyph>,
    /// Words separated by spaces and lines by newlines.
    pub text: String,
    /// UTF-8 byte range per glyph. A ligature can span several characters.
    pub spans: Vec<Range<usize>>,
}

/// A positioned glyph.
#[derive(Debug, Clone, Copy)]
pub struct Glyph {
    /// Selection cell in displayed points.
    pub quad: Quad,
    /// Zero-based line in reading order.
    pub line: u32,
    /// Whether a Unicode mapping was available.
    pub has_unicode: bool,
}

/// Top left, top right, bottom right and bottom left in reading orientation.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Quad(pub [Point; 4]);

/// Position in displayed page points.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Point {
    /// Distance from the left.
    pub x: f32,
    /// Distance from the top.
    pub y: f32,
}

/// One search result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    /// Zero-based page.
    pub page: usize,
    /// Half-open glyph range on the page.
    pub glyphs: Range<usize>,
}

/* === Geometry === */

impl From<Vec2> for Point {
    fn from(p: Vec2) -> Self {
        Self { x: p.x as f32, y: p.y as f32 }
    }
}

impl Point {
    fn vector(self) -> Vec2 {
        Vec2::new(self.x.into(), self.y.into())
    }
}

impl Quad {
    fn axis(self) -> Vec2 {
        (self.0[1].vector() - self.0[0].vector()).normalize()
    }

    fn merged(line: &[Glyph]) -> Self {
        if line.len() == 1 {
            return line[0].quad;
        }
        let axis = line[0].quad.axis();
        let down = Vec2::new(-axis.y, axis.x);
        let mut left = f64::INFINITY;
        let mut right = f64::NEG_INFINITY;
        let mut top = f64::INFINITY;
        let mut bottom = f64::NEG_INFINITY;
        for point in line.iter().flat_map(|g| g.quad.0) {
            let x = point.vector().dot(axis);
            let y = point.vector().dot(down);
            left = left.min(x);
            right = right.max(x);
            top = top.min(y);
            bottom = bottom.max(y);
        }
        let point = |x, y| Point::from(axis * x + down * y);
        Self([point(left, top), point(right, top), point(right, bottom), point(left, bottom)])
    }
}

/* === Selection === */

impl PageText {
    /// Hits a glyph or the nearest glyph along the same line.
    pub fn hit(&self, at: Point) -> Option<usize> {
        self.glyphs
            .iter()
            .enumerate()
            .filter_map(|(i, g)| {
                let [start, end, _, bottom] = g.quad.0.map(Point::vector);
                let axis = g.quad.axis();
                let delta = at.vector() - start;
                let height = axis.cross(bottom - start);
                let across = axis.cross(delta) / height;
                if !(0.0..=1.0).contains(&across) {
                    return None;
                }
                let along = (delta - (bottom - start) * across).dot(axis);
                let width = (end - start).hypot();
                Some((i, (-along).max(along - width).max(0.), (across - 0.5).abs()))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.2.total_cmp(&b.2)))
            .map(|t| t.0)
    }

    /// Inclusive selection between two hits, expressed as a half-open glyph range.
    pub fn range(&self, from: usize, to: usize) -> Range<usize> {
        let len = self.glyphs.len();
        from.min(to).min(len)..from.max(to).saturating_add(1).min(len)
    }

    /// Word around a double-clicked glyph.
    pub fn word(&self, glyph: usize) -> Range<usize> {
        let mut range = self.range(glyph, glyph);
        if range.is_empty() {
            return range;
        }
        let class = |i: usize| {
            let s = &self.text[self.spans[i].clone()];
            if s.chars().all(char::is_whitespace) {
                0
            } else if s.chars().any(|c| c.is_alphanumeric() || is_combining_mark(c) || matches!(c, '_' | '\u{ad}' | '\'' | '’')) {
                1
            } else {
                2
            }
        };
        let kind = class(glyph);
        let joins = |i: usize| self.spans[i].end == self.spans[i + 1].start && class(i) == kind && class(i + 1) == kind;
        while range.start > 0 && joins(range.start - 1) {
            range.start -= 1;
        }
        while range.end < self.glyphs.len() && joins(range.end - 1) {
            range.end += 1;
        }
        range
    }

    /// Line around a triple-clicked glyph.
    pub fn line(&self, glyph: usize) -> Range<usize> {
        let Some(g) = self.glyphs.get(glyph) else { return self.glyphs.len()..self.glyphs.len() };
        self.glyphs.partition_point(|x| x.line < g.line)..self.glyphs.partition_point(|x| x.line <= g.line)
    }

    fn bytes(&self, glyphs: Range<usize>) -> Option<Range<usize>> {
        let spans = self.spans.get(glyphs)?;
        Some(spans.first()?.start..spans.last()?.end)
    }

    /// Quotes a selection as running text: each line break, with the spaces around it, is one space,
    /// and discretionary hyphens are removed.
    pub fn quote(&self, glyphs: Range<usize>) -> String {
        let Some(bytes) = self.bytes(glyphs) else { return String::new() };
        let text: String = joined(&self.text[bytes]).map(|(ch, _)| ch).collect();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// One merged quad for each selected line run.
    pub fn quads(&self, glyphs: Range<usize>) -> Vec<Quad> {
        self.glyphs.get(glyphs).unwrap_or_default().chunk_by(|a, b| a.line == b.line).map(Quad::merged).collect()
    }

    /// Up to the requested number of Unicode characters immediately before and after the selection.
    pub fn context(&self, glyphs: Range<usize>, chars: usize) -> (String, String) {
        let Some(bytes) = self.bytes(glyphs) else { return Default::default() };
        let before = &self.text[..bytes.start];
        let start = before.char_indices().rev().take(chars).last().map_or(before.len(), |t| t.0);
        (before[start..].to_owned(), self.text[bytes.end..].chars().take(chars).collect())
    }

    pub(super) fn find(&self, page: usize, query: &str, limit: usize, matches: &mut Vec<Match>) {
        let mut offsets = Vec::new();
        let text = folded(&self.text, |ch, offset| offsets.extend(std::iter::repeat_n(offset, ch.len_utf8())));
        let mut start = 0;
        while matches.len() < limit
            && let Some(found) = text[start..].find(query)
        {
            let pos = start + found;
            let first = offsets[pos];
            let last = offsets[pos + query.len() - 1];
            let from = self.spans.partition_point(|span| span.end <= first);
            let to = self.spans.partition_point(|span| span.start <= last);
            if from < to {
                matches.push(Match { page, glyphs: from..to });
            }
            // Advance one character to include overlapping occurrences.
            start = pos + query.chars().next().unwrap().len_utf8();
        }
    }
}

/* === Normalization === */

fn joined(text: &str) -> impl Iterator<Item = (char, usize)> + '_ {
    let mut soft = false;
    text.char_indices().filter_map(move |(offset, ch)| {
        if ch == '\u{ad}' {
            soft = true;
            return None;
        }
        if soft && ch.is_whitespace() {
            return None;
        }
        soft = false;
        Some((if ch == '\n' { ' ' } else { ch }, offset))
    })
}

pub(super) fn normalize(query: &str) -> String {
    folded(query, |_, _| {})
}

fn folded(text: &str, mut record: impl FnMut(char, usize)) -> String {
    let mut result = String::new();
    let mut space = None;
    for (ch, offset) in joined(text) {
        if ch.is_whitespace() {
            if !result.is_empty() {
                space = Some(offset);
            }
            continue;
        }
        for c in std::iter::once(ch).nfkd().filter(|&c| !is_combining_mark(c)).flat_map(char::to_lowercase) {
            if let Some(i) = space.take() {
                result.push(' ');
                record(' ', i);
            }
            let c = if c == 'ς' { 'σ' } else { c };
            if c == 'ß' {
                result.push_str("ss");
                record('s', offset);
                record('s', offset);
            } else {
                result.push(c);
                record(c, offset);
            }
        }
    }
    result
}
