/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Interpret text with the page transform used for painting, at one pixel per point.

/* === Imports === */

use hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps, InterpreterCache, InterpreterSettings, SoftMask,
    font::{Glyph as Shape, GlyphRun},
    hayro_cmap::{BfString, WritingMode},
    interpret_page,
    util::TransformExt,
};
use hayro_syntax::page::Page;
use kurbo::{BezPath, Point, Rect, Vec2};
use unicode_bidi::BidiInfo;

use crate::{Glyph, PageText, Quad};

/* === Interpretation === */

#[derive(Default)]
struct Collector {
    marks: Vec<Mark>,
    fill: Option<usize>,
}

#[derive(PartialEq)]
struct Mark {
    text: Option<String>,
    origin: Vec2,
    axis: Vec2,
    em: f64,
    advance: f64,
    quad: Quad,
}

pub(super) fn read<'a>(page: &'a Page<'a>, cache: &InterpreterCache<'a>) -> PageText {
    let (width, height) = page.render_dimensions();
    let bounds = Rect::new(0., 0., width.into(), height.into());
    let mut context = Context::new(page.initial_transform(true).to_kurbo(), bounds, cache, page.xref(), InterpreterSettings::default());
    let mut collector = Collector::default();
    interpret_page(page, &mut context, &mut collector);
    let mut groups: Vec<Vec<Mark>> = Vec::new();
    for mark in collector.marks {
        if !bounds.contains((mark.origin + mark.axis * (mark.advance / 2.)).to_point()) {
            continue;
        }
        if let Some(group) = groups.iter_mut().find(|g| g[0].axis.dot(mark.axis) > 0.999) {
            group.push(mark);
        } else {
            groups.push(vec![mark]);
        }
    }
    let mut result = PageText::default();
    for group in groups {
        layout(group, &mut result);
    }
    result
}

impl Device<'_> for Collector {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'_>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_clip_rect(&mut self, _: &Rect) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'_>>, _: BlendMode, _: bool, _: bool) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
    fn draw_image(&mut self, _: Image<'_, '_>, _: ImageDrawProps<'_>) {}

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, '_>, props: DrawProps<'_>, paint: &DrawMode) {
        let start = self.marks.len();
        for glyph in run.glyphs() {
            let transform = props.transform * glyph.transform();
            let [a, b, c, d, _, _] = transform.as_coeffs();
            let origin = (transform * Point::ZERO).to_vec2();
            let width = match &**glyph {
                Shape::Outline(g) => g.advance_width(),
                Shape::Type3(g) => g.advance_width(),
            }
            .unwrap_or(500.) as f64;
            // The interpreter uses 1000 glyph units per em. Use advance cells so spaces
            // remain selectable and ascenders and descenders share a line height.
            let (along, down, units) = match run.writing_mode() {
                WritingMode::Horizontal => (Vec2::new(a, b), Vec2::new(-c, -d) * 1000., width),
                WritingMode::Vertical => (Vec2::new(-c, -d), Vec2::new(-a, -b) * 1000., 1000.),
            };
            let em = down.hypot();
            let advance = along.hypot() * units;
            if !em.is_finite() || !advance.is_finite() || em < 0.001 || along.hypot() < 1e-9 {
                continue;
            }
            let axis = along.normalize();
            let top = origin - down * 0.8;
            let end = top + axis * advance.max(em * 0.05);
            let quad = Quad([top, end, end + down, top + down].map(Into::into));
            let text = glyph
                .as_unicode()
                .map(|value| match value {
                    BfString::Char(c) => c.to_string(),
                    BfString::String(s) => s,
                })
                .filter(|s| !s.is_empty());
            self.marks.push(Mark { text, origin, axis, em, advance, quad });
        }
        // Fill-and-stroke text reaches the device in two consecutive passes.
        if matches!(paint, DrawMode::Stroke(_))
            && let Some(previous) = self.fill
            && self.marks[previous..start] == self.marks[start..]
        {
            self.marks.truncate(start);
        }
        self.fill = matches!(paint, DrawMode::Fill(_)).then_some(start);
    }
}

/* === Reading Order === */

struct Line {
    left: f64,
    right: f64,
    marks: Vec<Mark>,
}

fn gap(left: &Mark, right: &Mark) -> f64 {
    (left.axis.dot(right.origin - left.origin) - left.advance) / left.em.max(right.em)
}

fn layout(mut marks: Vec<Mark>, result: &mut PageText) {
    let axis = marks[0].axis;
    let baseline = |m: &Mark| axis.cross(m.origin);
    let x = |m: &Mark| axis.dot(m.origin);
    marks.sort_by(|a, b| baseline(a).total_cmp(&baseline(b)));
    let mut lines = Vec::new();
    let mut input = marks.into_iter().peekable();
    while let Some(first) = input.next() {
        let mut row = vec![first];
        while input.peek().is_some_and(|m| baseline(m) - baseline(&row[0]) < 0.32 * row[0].em.max(m.em)) {
            row.push(input.next().unwrap());
        }
        row.sort_by(|a, b| x(a).total_cmp(&x(b)));
        let mut words = row.into_iter().peekable();
        while let Some(first) = words.next() {
            let left = x(&first);
            let mut run = vec![first];
            while words.peek().is_some_and(|m| gap(run.last().unwrap(), m) < 1.5) {
                run.push(words.next().unwrap());
            }
            let last = run.last().unwrap();
            lines.push(Line {
                left,
                right: x(last) + last.advance.max(0.),
                marks: run,
            });
        }
    }

    // Sweep horizontal intervals for a gutter. A spanning heading can cross the
    // gutter, so split the page into bands at those lines before reading columns.
    let mut edges = Vec::new();
    for line in &lines {
        edges.push((line.left, false));
        edges.push((line.right, true));
    }
    edges.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut left, mut right) = (0usize, lines.len());
    let mut best = 0.;
    let mut gutter = None;
    for edge in edges.windows(2) {
        if edge[0].1 {
            left += 1;
        } else {
            right -= 1;
        }
        let crossing = lines.len() - left - right;
        let width = edge[1].0 - edge[0].0;
        let score = width * left.min(right) as f64 / (1 + crossing) as f64;
        if score > best && crossing < left.min(right) {
            gutter = Some(edge[0].0 + width / 2.);
            best = score;
        }
    }
    let mut second = Vec::new();
    for line in lines {
        if let Some(split) = gutter {
            if line.left > split {
                second.push(line);
                continue;
            }
            if line.right > split {
                for saved in second.drain(..) {
                    append(saved, result);
                }
            }
        }
        append(line, result);
    }
    for saved in second {
        append(saved, result);
    }
}

fn append(line: Line, result: &mut PageText) {
    let mut cells = Vec::new();
    let mut visual = String::new();
    let mut previous = None;
    for mark in &line.marks {
        let value = mark.text.as_deref().unwrap_or("\u{fffd}");
        if let Some(prev) = previous
            && gap(prev, mark) > 0.15
            && !visual.ends_with(char::is_whitespace)
            && !value.starts_with(char::is_whitespace)
        {
            cells.push((visual.len(), " ", None));
            visual.push(' ');
        }
        cells.push((visual.len(), value, Some(mark)));
        visual.push_str(value);
        previous = Some(mark);
    }
    if visual.trim().is_empty() {
        return;
    }
    let number = result.glyphs.last().map_or(0, |glyph| glyph.line + 1);
    if number != 0 {
        result.text.push('\n');
    }
    // Reorder whole cells, never the characters inside a multi-letter glyph.
    let bidi = BidiInfo::new(&visual, None);
    let levels: Vec<_> = cells.iter().map(|(i, _, _)| bidi.levels[*i]).collect();
    for index in BidiInfo::reorder_visual(&levels) {
        let (_, value, mark) = cells[index];
        let start = result.text.len();
        result.text.push_str(value);
        if let Some(mark) = mark {
            result.glyphs.push(Glyph {
                quad: mark.quad,
                line: number,
                has_unicode: mark.text.is_some(),
            });
            result.spans.push(start..result.text.len());
        }
    }
}
