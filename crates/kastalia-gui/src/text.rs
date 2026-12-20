/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Renders block markup as one styled text run, so it wraps like the editor's text, and maps clicks on
// it back to references and to caret offsets in the source. Strike, underline, highlight, coloured
// text, sub and superscripts and links are run styles. A block with typeset formulas or Typst
// snippets becomes a row of words and images instead, since a text run cannot hold an image; a
// formula that does not typeset stays in the text as its source, and a snippet that fails shows its
// source underlined in red with Typst's message on hover. A block reference, `@label` or an older
// `((id))`, shows the referenced block's text, which the caller resolves, or the text it was given,
// `@label[text]`; a click on it reports the block.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::ops::Range;

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::math::{Math, Shown};
use crate::snippet::{self, Snippets};
use crate::theme::{MONO, Palette, SANS};
use kastalia_domain::markup::{Color, Inline, InlineKind, PrefixKind, ReferenceKind, Script, Target, parse, script};
use kastalia_domain::{Graph, Index, NodeId};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/// The block a reference names, by label or id, with the text a reference to it shows; `None` when
/// no live block answers to it.
pub type Resolve<'a> = &'a dyn Fn(&Target) -> Option<(NodeId, String)>;

/* === Structs === */

/// The [`Resolve`] of a graph and its index: a label names the block the index has for it.
pub fn resolver<'a>(graph: &'a Graph, index: &'a Index) -> impl Fn(&Target) -> Option<(NodeId, String)> + 'a {
    move |target| {
        let id = match target {
            Target::Id(id) => *id,
            Target::Label(name) => index.labelled(name)?,
        };
        Some((id, graph.ref_text_by(id, &|name| index.labelled(name))?))
    }
}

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
    block: Option<NodeId>,
    #[cfg(feature = "media")]
    timestamp: Option<(u64, Option<NodeId>)>,

    /// Bytes of source before the displayed text starts, such as an opening backtick.
    lead: usize,
}

/// A block's rendered text: one run, or words and formulas when it has formulas that typeset.
#[derive(Clone, Debug)]
pub enum Body {
    Text(Rendered),
    Segments(Vec<Segment>),
}

/// One piece of a block with formulas: a word with its trailing space, or a typeset formula or snippet.
#[derive(Clone, Debug)]
pub enum Segment {
    Text(Rendered),
    Formula {
        shown: Shown,

        /// Where the caret lands when the formula is clicked: just inside its opening dollar sign.
        caret: usize,
    },

    /// A snippet that does not typeset, shown as its source, with Typst's message.
    Failed {
        source: Rendered,
        message: String,
    },
}

/// What a click on rendered text hit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hit {
    Reference(String),
    Block(NodeId),
    Url(String),
    #[cfg(feature = "media")]
    Timestamp(u64, Option<NodeId>),
    Caret(usize),
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Rendered {
    pub fn new(source: &str, palette: &Palette, resolve: Resolve) -> Self {
        Self::from_inlines(&parse(source), palette, resolve)
    }

    fn from_inlines(inlines: &[Inline], palette: &Palette, resolve: Resolve) -> Self {
        let mut out = Self::default();
        for inline in inlines {
            let start = out.text.len();
            // A Reference Goes to the Block It Resolves To; an Older `((id))` Names Its Block Even When Gone.
            let (block, custom) = match &inline.kind {
                InlineKind::BlockRef(id) => (Some((Some(*id), resolve(&Target::Id(*id)).map(|(_, text)| text))), false),
                InlineKind::Label { name, custom } => {
                    let found = resolve(&Target::Label(name.clone()));
                    (Some((found.as_ref().map(|(id, _)| *id), found.map(|(_, text)| text))), *custom)
                }
                _ => (None, false),
            };
            let style = inline.style;
            match &block {
                Some((Some(_), _)) if custom => out.text.push_str(&inline.text),
                Some((_, Some(text))) if !text.trim().is_empty() => out.text.push_str(text),
                Some((_, Some(_))) => out.text.push_str("Empty Block"),
                Some((_, None)) if custom => out.text.push_str(&inline.text),
                Some((_, None)) => match &inline.kind {
                    InlineKind::Label { name, .. } => out.text.push_str(&format!("@{name}")),
                    _ => out.text.push_str("Missing Block"),
                },
                // A Link Named by Its Namespaced Title Shows Its Divider Spaced, as Everywhere Else.
                None if matches!(&inline.kind, InlineKind::Reference { title, kind: ReferenceKind::Link } if *title == inline.text) => {
                    out.text.push_str(&kastalia_domain::namespace::display(&inline.text))
                }
                None => match style.script.and_then(|kind| script::map(&inline.text, kind == Script::Super)) {
                    Some(raised) => out.text.push_str(&raised),
                    None => out.text.push_str(&inline.text),
                },
            }
            let typst = matches!(inline.kind, InlineKind::Typst | InlineKind::Variable(_));
            let mut font = font(if style.raw || style.math || typst { MONO } else { SANS });
            if style.strong {
                font.weight = FontWeight::BOLD;
            }
            if style.emph || style.math {
                font.style = FontStyle::Italic;
            }
            let url = match &inline.kind {
                InlineKind::Url(url) | InlineKind::Link(url) => Some(url.clone()),
                _ => None,
            };
            let (mut color, mut background, reference) = match &inline.kind {
                InlineKind::Reference { title, kind } => {
                    let color = match kind {
                        ReferenceKind::Link => palette.link,
                        ReferenceKind::Tag => palette.bronze,
                    };
                    (color, None, Some(title.clone()))
                }
                InlineKind::Url(_) | InlineKind::Link(_) | InlineKind::Timestamp { .. } => (palette.link, None, None),
                InlineKind::BlockRef(_) | InlineKind::Label { .. } if matches!(block, Some((_, Some(_)))) => (palette.ink, None, None),
                InlineKind::BlockRef(_) | InlineKind::Label { .. } => (palette.faint, None, None),
                InlineKind::Typst => (palette.muted, Some(palette.plate), None),
                // A Template Variable Reads as Code Waiting to Be Filled In.
                InlineKind::Variable(_) => (palette.accent, Some(palette.plate), None),
                InlineKind::Plain if style.raw => (palette.ink, Some(palette.plate), None),
                InlineKind::Plain if style.math => (palette.accent, None, None),
                InlineKind::Plain => (palette.ink, None, None),
            };
            if let Some(fill) = style.fill.filter(|_| matches!(inline.kind, InlineKind::Plain)) {
                color = hsla_of(fill);
            }
            if let Some(mark) = style.highlight {
                background = Some(highlight(mark, palette));
            }
            let lead = usize::from(style.raw || style.math);
            // A Block Reference Is Underlined in the Accent, So Quoted Text Reads Apart From the Block's Own.
            let underline = match (&url, &block) {
                _ if style.underline => Some(color),
                (Some(_), _) => Some(palette.link.opacity(0.5)),
                (_, Some(_)) => Some(palette.accent.opacity(0.6)),
                _ => None,
            }
            .map(|color| UnderlineStyle {
                thickness: px(1.),
                color: Some(color),
                wavy: false,
            });
            out.runs.push(TextRun {
                len: out.text.len() - start,
                font,
                color,
                background_color: background,
                underline,
                strikethrough: style.strike.then(|| StrikethroughStyle { thickness: px(1.), color: Some(color) }),
            });
            out.pieces.push(Piece {
                display: start..out.text.len(),
                source: inline.source.clone(),
                reference,
                url,
                #[cfg(feature = "media")]
                timestamp: match &inline.kind {
                    InlineKind::Timestamp { millis, target } => Some((
                        *millis,
                        target.as_ref().and_then(|target| match target {
                            Target::Id(id) => Some(*id),
                            Target::Label(_) => resolve(target).map(|(id, _)| id),
                        }),
                    )),
                    _ => None,
                },
                block: block.and_then(|(id, _)| id),
                lead,
            });
        }
        out
    }

    /// The same text marked as a snippet that failed: a wavy red underline under its source.
    fn failed(mut self, palette: &Palette) -> Self {
        for run in &mut self.runs {
            run.underline = Some(UnderlineStyle {
                thickness: px(1.),
                color: Some(palette.danger),
                wavy: true,
            });
        }
        self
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
                    block: piece.block,
                    #[cfg(feature = "media")]
                    timestamp: piece.timestamp,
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
                let display = if piece.reference.is_some() || piece.block.is_some() {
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
        #[cfg(feature = "media")]
        if let Some((millis, target)) = piece.timestamp {
            return if piece.display.contains(&display) { Hit::Timestamp(millis, target) } else { Hit::Caret(piece.source.end) };
        }
        if let Some(title) = &piece.reference {
            if piece.display.contains(&display) {
                return Hit::Reference(title.clone());
            }
            return Hit::Caret(piece.source.end);
        }
        if let Some(block) = piece.block {
            if piece.display.contains(&display) {
                return Hit::Block(block);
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

/// The rendered text of the block `source`, with snippets set at `scale` times the text size.
/// A heading's runs are set bold.
pub fn body(source: &str, palette: &Palette, math: &Math, snippets: &Snippets, scale: f32, resolve: Resolve) -> Body {
    let heading = matches!(kastalia_domain::markup::prefix(source).map(|prefix| prefix.kind), Some(PrefixKind::Heading(_)));
    let bold = |mut rendered: Rendered| {
        if heading {
            for run in &mut rendered.runs {
                run.font.weight = FontWeight::BOLD;
            }
        }
        rendered
    };
    match segments(source, palette, math, snippets, scale, resolve) {
        Some(segments) => Body::Segments(
            segments
                .into_iter()
                .map(|segment| match segment {
                    Segment::Text(rendered) => Segment::Text(bold(rendered)),
                    other => other,
                })
                .collect(),
        ),
        None => Body::Text(bold(Rendered::new(source, palette, resolve))),
    }
}

/// The words, formulas and snippets of a block with at least one formula that typesets or one
/// snippet, or `None` when the block is plain text and renders as one run.
pub fn segments(source: &str, palette: &Palette, math: &Math, snippets: &Snippets, scale: f32, resolve: Resolve) -> Option<Vec<Segment>> {
    let inlines = parse(source);
    if !inlines.iter().any(|inline| inline.style.math || inline.kind == InlineKind::Typst) {
        return None;
    }
    let mut segments = Vec::new();
    let mut pending: Vec<Inline> = Vec::new();
    let mut typeset = false;
    for inline in inlines {
        // A Snippet Runs Typst Code, So Only the Sandboxed Worker Typesets It.
        let snippet = match (inline.kind == InlineKind::Typst, inline.style.math) {
            (true, _) => Some(inline.text.clone()),
            (false, true) if kastalia_math::has_code(&inline.text) => Some(format!("${}$", inline.text)),
            _ => None,
        };
        if let Some(snippet) = snippet {
            typeset = true;
            match snippets.state(&snippet, palette.ink, scale) {
                snippet::State::Ready(mut shown) => {
                    shown.display = inline.style.math && kastalia_math::is_display(&inline.text);
                    flush(&mut pending, palette, resolve, &mut segments);
                    segments.push(Segment::Formula { shown, caret: inline.source.start + 1 });
                }
                snippet::State::Pending => pending.push(inline),
                snippet::State::Failed(message) => {
                    flush(&mut pending, palette, resolve, &mut segments);
                    let source = Rendered::from_inlines(std::slice::from_ref(&inline), palette, resolve).failed(palette);
                    segments.push(Segment::Failed { source, message });
                }
            }
            continue;
        }
        let shown = inline.style.math.then(|| math.shown(&inline.text, palette.ink)).flatten();
        let Some(shown) = shown else {
            pending.push(inline);
            continue;
        };
        typeset = true;
        flush(&mut pending, palette, resolve, &mut segments);
        segments.push(Segment::Formula { shown, caret: inline.source.start + 1 });
    }
    flush(&mut pending, palette, resolve, &mut segments);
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

fn hsla_of(color: Color) -> Hsla {
    let [red, green, blue, alpha] = color.0.map(|channel| f32::from(channel) / 255.);
    Rgba { r: red, g: green, b: blue, a: alpha }.into()
}

/// The background of highlighted text; on a dark ground it is fainter, so light text stays legible.
fn highlight(color: Color, palette: &Palette) -> Hsla {
    let shown = hsla_of(color);
    if palette.dark { shown.opacity(0.45) } else { shown }
}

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

fn flush(pending: &mut Vec<Inline>, palette: &Palette, resolve: Resolve, segments: &mut Vec<Segment>) {
    if pending.is_empty() {
        return;
    }
    segments.extend(Rendered::from_inlines(pending, palette, resolve).words().into_iter().map(Segment::Text));
    pending.clear();
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn no_worker() -> Snippets {
        Snippets::with_service(kastalia_math::snippet::Snippets::with_worker(vec![std::path::PathBuf::from("/no/such/worker")]))
    }

    #[::core::prelude::v1::test]
    fn timestamps_round_trip_as_markdown_and_hit_their_label() {
        let palette = Palette::light();
        let source = format!("#time(12:34) and #time( 00:42.5 , (({})) )/#time(1:02)", NodeId(17));
        let markdown = kastalia_export::markdown::to_markdown(&source);
        assert_eq!(kastalia_import::markup::from_markdown(&markdown), source);
        let rendered = Rendered::new(&source, &palette, &|_| None);
        assert_eq!(rendered.text, "12:34 and 0:42.500/1:02");
        assert_eq!(rendered.runs[0].color, palette.link);
        #[cfg(feature = "media")]
        {
            assert_eq!(rendered.hit(12), Hit::Timestamp(42500, Some(NodeId(17))));
            assert_eq!(rendered.hit(20), Hit::Timestamp(62000, None));
            assert_eq!(rendered.hit(rendered.text.len()), Hit::Caret(source.len()));
        }
        #[cfg(not(feature = "media"))]
        assert!(matches!(rendered.hit(12), Hit::Caret(_)));
        assert!(segments(&source, &palette, &Math::new(), &no_worker(), 1., &|_| None).is_none());
    }

    #[::core::prelude::v1::test]
    fn typst_calls_draw_as_run_styles() {
        let palette = Palette::light();
        let rendered =
            Rendered::new(r#"#strike[a] #highlight[b] #underline[c] #link("https://x.y")[d] H#sub[2]O #quote[q]"#, &palette, &|_| None);
        assert_eq!(rendered.text, "a b c d H₂O \u{201c}q\u{201d}");
        assert!(rendered.runs[0].strikethrough.is_some());
        assert!(rendered.runs[2].background_color.is_some());
        assert!(rendered.runs[4].underline.is_some());
        assert_eq!(rendered.hit(6), Hit::Url("https://x.y".into()));
        assert_eq!(rendered.runs.iter().map(|run| run.len).sum::<usize>(), rendered.text.len());
    }

    #[::core::prelude::v1::test]
    fn snippets_wait_for_the_worker_and_failures_keep_their_message() {
        let (palette, math, snippets) = (Palette::light(), Math::new(), no_worker());
        let pending = segments("a #box[x] b", &palette, &math, &snippets, 1., &|_| None).unwrap();
        assert!(pending.iter().any(|segment| matches!(segment, Segment::Text(word) if word.text.contains("#box[x]"))));
        // The Frame Notes the Request; Once It Is Answered (Here With an Error) the Next Frame Shows It.
        snippets.service().get(&kastalia_math::snippet::Request {
            source: "#box[x]".into(),
            size: crate::theme::TEXT_SIZE,
            scale: 1.,
            ink: {
                let rgba = Rgba::from(palette.ink);
                [rgba.r, rgba.g, rgba.b, rgba.a].map(|channel| (channel.clamp(0., 1.) * 255.).round() as u8)
            },
        });
        let failed = segments("a #box[x] b", &palette, &math, &snippets, 1., &|_| None).unwrap();
        assert!(failed.iter().any(|segment| matches!(segment, Segment::Failed { message, .. } if message.contains("Typst"))));
    }

    #[::core::prelude::v1::test]
    fn marks_paint_source_ranges_on_the_shown_text() {
        let palette = Palette::light();
        let color = palette.accent;
        // Shown as "a bold word": the Mark on the Source's "bold" Falls Inside the Asterisks.
        let rendered = Rendered::new("a *bold* word", &palette, &|_| None).mark(&[(3..7, color)]);
        let painted: Vec<(usize, bool)> = rendered.runs.iter().map(|run| (run.len, run.background_color == Some(color))).collect();
        assert_eq!(painted, [(2, false), (4, true), (5, false)]);
    }

    #[::core::prelude::v1::test]
    fn hits_map_display_offsets_back_to_source() {
        let source = "see *bold* and [[Rust]] `raw`";
        let rendered = Rendered::new(source, &Palette::light(), &|_| None);
        assert_eq!(rendered.text, "see bold and Rust raw");
        assert_eq!(rendered.hit(5), Hit::Caret(6));
        assert_eq!(rendered.hit(14), Hit::Reference("Rust".into()));
        assert_eq!(rendered.hit(19), Hit::Caret(26));
    }

    #[::core::prelude::v1::test]
    fn block_references_show_the_resolved_text_and_hit_the_block() {
        let id = NodeId::generate();
        let source = format!("as said (({id})) ok");
        let quoted = Rendered::new(&source, &Palette::light(), &|found| (*found == Target::Id(id)).then(|| (id, "Use SQLite".to_owned())));
        assert_eq!(quoted.text, "as said Use SQLite ok");
        assert_eq!(quoted.hit(10), Hit::Block(id));
        assert_eq!(quoted.hit(20), Hit::Caret(source.len() - 1));
        let missing = Rendered::new(&source, &Palette::light(), &|_| None);
        assert_eq!(missing.text, "as said Missing Block ok");
        let labelled = |found: &Target| (*found == Target::Label("sqlite".into())).then(|| (id, "Use SQLite".to_owned()));
        let by_label = Rendered::new("as said @sqlite ok", &Palette::light(), &labelled);
        assert_eq!(by_label.text, "as said Use SQLite ok");
        assert_eq!(by_label.hit(10), Hit::Block(id));
        let shown = Rendered::new("as said @sqlite[the call] ok", &Palette::light(), &labelled);
        assert_eq!(shown.text, "as said the call ok");
        assert_eq!(shown.hit(10), Hit::Block(id));
        let unknown = Rendered::new("as said @nobody ok", &Palette::light(), &|_| None);
        assert_eq!(unknown.text, "as said @nobody ok");
        assert!(matches!(unknown.hit(10), Hit::Caret(_)), "an unknown label is text");
    }

    #[::core::prelude::v1::test]
    fn words_keep_their_source_offsets() {
        let source = "see *bold text* and [[Rust]]";
        let words = Rendered::new(source, &Palette::light(), &|_| None).words();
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
        let snippets = no_worker();
        assert!(segments("no math here", &palette, &math, &snippets, 1., &|_| None).is_none());
        assert!(segments("broken $frac(1$ only", &palette, &math, &snippets, 1., &|_| None).is_none());
        let segments = segments("so $a^2$ holds", &palette, &math, &snippets, 1., &|_| None).unwrap();
        assert_eq!(segments.len(), 4);
        assert!(matches!(&segments[0], Segment::Text(word) if word.text == "so "));
        assert!(matches!(&segments[1], Segment::Formula { caret: 4, .. }));
        assert!(matches!(&segments[2], Segment::Text(word) if word.text == " "));
        assert!(matches!(&segments[3], Segment::Text(word) if word.text == "holds" && word.hit(1) == Hit::Caret(10)));
    }

    #[::core::prelude::v1::test]
    fn display_math_drops_the_spaces_around_it() {
        let math = Math::new();
        let segments = segments("so $ x^2 $ ends", &Palette::light(), &math, &no_worker(), 1., &|_| None).unwrap();
        let texts: Vec<_> = segments
            .iter()
            .map(|segment| match segment {
                Segment::Text(word) => word.text.as_str(),
                Segment::Formula { .. } | Segment::Failed { .. } => "$",
            })
            .collect();
        assert_eq!(texts, ["so ", "$", "ends"]);
    }
}
