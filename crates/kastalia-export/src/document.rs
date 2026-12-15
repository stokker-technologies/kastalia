/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Writes a page as a Typst document: the built-in helpers and the chosen template, the template
// applied to the title and the page's properties, then each block as a paragraph (nested blocks
// indented) with its inline markup, formulas and attached files.
//
// Block text is written as Typst string literals inside `#` expressions, never as markup, so no
// character a person typed can turn into Typst syntax. Formulas are the exception, written as
// Typst math, and attached images may still fail to load, so each records a fallback that the
// exporter swaps in when compiling reports an error inside it.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fmt::Write as _;
use std::ops::Range;

// Third Party Imports

// Local Imports
use kastalia_domain::graph::FAVORITE;
use kastalia_domain::markup::{Inline, InlineKind, ReferenceKind, fence, parse};
use kastalia_domain::{Graph, NodeId, PropertyKind};

/* === Constants === */

/// The start of every document: the built-in helpers, then the chosen template's, which win, then
/// the template applied to the page.
const PREAMBLE: &str = "#import \"/kastalia.typ\": *\n#import \"/template/template.typ\": *\n";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A page written as Typst, with what the exporter needs to compile it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Document {
    pub source: String,

    /// The attached images the document reads, by blob hash, served at `/files/<hash>`.
    pub images: Vec<String>,

    /// Parts that may fail to compile, with what replaces each.
    pub fallbacks: Vec<Fallback>,
}

/// A span of the source that may not compile, and the plain text that replaces it if it does not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fallback {
    pub range: Range<usize>,
    pub text: String,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Document {
    /// The document with the fallbacks at `failed` (indices into `fallbacks`) swapped in.
    pub fn with_fallbacks(&self, failed: &[usize]) -> Self {
        let mut chosen: Vec<&Fallback> = failed.iter().filter_map(|&index| self.fallbacks.get(index)).collect();
        chosen.sort_by_key(|fallback| std::cmp::Reverse(fallback.range.start));
        let mut source = self.source.clone();
        for fallback in &chosen {
            source.replace_range(fallback.range.clone(), &fallback.text);
        }
        // The Remaining Fallbacks Move With the Text Swapped in Before Them.
        let mut fallbacks = Vec::new();
        for (index, fallback) in self.fallbacks.iter().enumerate() {
            if failed.contains(&index) {
                continue;
            }
            let shift: isize = chosen
                .iter()
                .filter(|swapped| swapped.range.end <= fallback.range.start)
                .map(|swapped| swapped.text.len() as isize - swapped.range.len() as isize)
                .sum();
            let start = (fallback.range.start as isize + shift) as usize;
            fallbacks.push(Fallback {
                range: start..start + fallback.range.len(),
                text: fallback.text.clone(),
            });
        }
        Self {
            source,
            images: self.images.clone(),
            fallbacks,
        }
    }
}

/* === Public Functions === */

/// The Typst document for `page`, or `None` when the graph has no such page.
pub fn write(graph: &Graph, page: NodeId) -> Option<Document> {
    let node = graph.node(page)?;
    let mut out = Document {
        source: PREAMBLE.to_owned(),
        ..Document::default()
    };
    let _ = writeln!(out.source, "#set document(title: {})", string(&node.title));
    let _ = write!(out.source, "#show: template.with(title: {}, properties: (", string(&node.title));
    for (name, property) in node.properties.iter().filter(|(name, _)| name.as_str() != FAVORITE) {
        let value = match property.kind {
            PropertyKind::Checkbox if property.value == "true" => "Yes",
            PropertyKind::Checkbox => "No",
            _ => property.value.as_str(),
        };
        let _ = write!(out.source, "({}, {}), ", string(name), string(value));
    }
    out.source.push_str("))\n\n");
    for &child in &node.children {
        block(graph, child, 0, &mut out);
    }
    Some(out)
}

/* === Private Functions === */

/// One block as a paragraph, indented by `depth` when nested, then its files and children under it.
/// Blocks are a way of writing, not part of the text, so paper shows no bullets or guides.
fn block(graph: &Graph, id: NodeId, depth: usize, out: &mut Document) {
    let Some(node) = graph.node(id) else { return };
    let empty = node.content.trim().is_empty();
    // An Empty Block Is a Spacer in the App; on Paper the Paragraph Spacing Already Separates Blocks.
    if !empty || !node.files.is_empty() {
        if depth > 0 {
            let _ = writeln!(out.source, "#nested({depth})[");
        }
        if !empty {
            match fence(&node.content).filter(|fence| fence.language == kastalia_ink::LANGUAGE) {
                Some(fence) => drawing(fence.body, out),
                None => {
                    for inline in parse(&node.content) {
                        self::inline(&inline, out);
                    }
                }
            }
            out.source.push_str("\n\n");
        }
        for file in &node.files {
            let attachment = format!("#attachment({}, {:?})\n\n", string(&file.name), size_text(file.size));
            if is_image(&file.mime) {
                let start = out.source.len();
                // Written Out at the Call, Not in a Helper, So a Failure Points Here and Its Fallback Applies.
                let path = format!("\"/files/{}\"", file.hash);
                let _ = write!(
                    out.source,
                    "#layout(size => block(above: 0.6em, below: 0.6em, image({path}, width: calc.min(measure(image({path})).width, size.width * 0.8))))\n\n"
                );
                out.fallbacks.push(Fallback {
                    range: start..out.source.len(),
                    text: attachment,
                });
                if !out.images.contains(&file.hash) {
                    out.images.push(file.hash.clone());
                }
            } else {
                out.source.push_str(&attachment);
            }
        }
        if depth > 0 {
            out.source.push_str("]\n\n");
        }
    }
    for &child in &node.children {
        self::block(graph, child, depth + 1, out);
    }
}

/// A drawing block as vector SVG in the light theme's colours over its pictures, at its own size
/// or the column's width, whichever is smaller (a canvas pixel is 0.75 pt, as on screen at 96 dpi).
fn drawing(body: &str, out: &mut Document) {
    let drawing = kastalia_ink::Drawing::parse(body);
    let start = out.source.len();
    let pt = |pixels: f32| format!("{:.1}pt", pixels * 0.75);
    let _ = write!(
        out.source,
        "#layout(size => {{ let s = calc.min(1, size.width / {}); block(above: 0.6em, below: 0.6em, width: {} * s, height: {} * s, {{",
        pt(drawing.width),
        pt(drawing.width),
        pt(drawing.height)
    );
    for picture in &drawing.pictures {
        let _ = write!(
            out.source,
            "place(dx: {} * s, dy: {} * s, image(\"/files/{}\", width: {} * s, height: {} * s, fit: \"stretch\")); ",
            pt(picture.x),
            pt(picture.y),
            picture.hash,
            pt(picture.width),
            pt(picture.height)
        );
        if !out.images.contains(&picture.hash) {
            out.images.push(picture.hash.clone());
        }
    }
    let _ = write!(out.source, "place(image(bytes({}), format: \"svg\", width: 100%)) }}) }})", string(&kastalia_ink::svg(&drawing)));
    out.fallbacks.push(Fallback {
        range: start..out.source.len(),
        text: "#text(fill: muted)[Drawing]".to_owned(),
    });
}

/// One styled run of block text.
fn inline(inline: &Inline, out: &mut Document) {
    if inline.style.math {
        let raw = format!("#raw({})", string(&format!("${}$", inline.text)));
        if has_code(&inline.text) || inline.text.trim().is_empty() {
            out.source.push_str(&raw);
            return;
        }
        let start = out.source.len();
        let _ = write!(out.source, "${}$", inline.text);
        out.fallbacks.push(Fallback {
            range: start..out.source.len(),
            text: raw,
        });
        return;
    }
    if inline.style.raw {
        let _ = write!(out.source, "#raw({})", string(&inline.text));
        return;
    }
    let lines: Vec<&str> = inline.text.split('\n').collect();
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            out.source.push_str("#linebreak()");
        }
        if line.is_empty() {
            continue;
        }
        let mut expression = match &inline.kind {
            InlineKind::Reference { kind: ReferenceKind::Tag, .. } => format!("tag({})", string(line)),
            InlineKind::Reference { kind: ReferenceKind::Link, .. } => format!("reference({})", string(line)),
            InlineKind::Plain => string(line),
        };
        if inline.style.emph {
            expression = format!("emph({expression})");
        }
        if inline.style.strong {
            expression = format!("strong({expression})");
        }
        let _ = write!(out.source, "#{expression}");
    }
}

/// `text` as a Typst string literal.
fn string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{{{:x}}}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Whether a formula enters Typst code mode with an unescaped `#`.
fn has_code(source: &str) -> bool {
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

/// Whether Typst can place an image of this media type.
fn is_image(mime: &str) -> bool {
    matches!(mime, "image/png" | "image/jpeg" | "image/gif" | "image/svg+xml" | "image/webp")
}

fn size_text(size: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if size < 1024 {
        return format!("{size} B");
    }
    let mut value = size as f64 / 1024.;
    let mut unit = 0;
    while value >= 1024. && unit + 1 < UNITS.len() {
        value /= 1024.;
        unit += 1;
    }
    match value < 10. {
        true => format!("{value:.1} {}", UNITS[unit]),
        false => format!("{value:.0} {}", UNITS[unit]),
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn strings_cannot_escape_their_literal() {
        assert_eq!(string(r#"a "b" \ #c"#), r#""a \"b\" \\ #c""#);
        assert_eq!(string("x\u{7}"), "\"x\\u{7}\"");
    }

    #[::core::prelude::v1::test]
    fn fallbacks_swap_in_and_keep_the_rest_in_place() {
        let document = Document {
            source: "aa $x$ bb $y$ cc".into(),
            images: Vec::new(),
            fallbacks: vec![Fallback { range: 3..6, text: "#raw(\"x\")".into() }, Fallback { range: 10..13, text: "Y".into() }],
        };
        let swapped = document.with_fallbacks(&[0]);
        assert_eq!(swapped.source, "aa #raw(\"x\") bb $y$ cc");
        assert_eq!(&swapped.source[swapped.fallbacks[0].range.clone()], "$y$");
    }
}
