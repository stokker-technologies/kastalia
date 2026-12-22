/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Convert XHTML to blocks before committing positions to the canonical text.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

use std::mem;

use roxmltree::Node;
use unicode_normalization::{UnicodeNormalization, is_nfc};

use crate::archive::{epub_type, parse};
use crate::error::invalid;
use crate::{Block, BlockKind, Chapter, Error, Run, Style};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Default)]
struct Builder {
    chapter: Chapter,
    // Positions in this block are local until trimming and normalization are complete.
    text: String,
    length: usize,
    runs: Vec<Run>,
    ids: Vec<(String, usize)>,
    pending: Vec<String>,
    lists: Vec<Option<i64>>,
    link_bytes: usize,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Builder {
    fn walk(&mut self, node: Node<'_, '_>, parent: &BlockKind, inherited: &Style) -> Result<(), Error> {
        if node.is_text() {
            return self.text(node.text().unwrap_or_default(), inherited, *parent == BlockKind::Preformatted);
        }
        let name = node.tag_name().name();
        if !node.is_element() || matches!(name, "head" | "style" | "script" | "nav") {
            return Ok(());
        }
        if let Some(id) = node.attribute("id").or_else(|| node.attribute(("http://www.w3.org/XML/1998/namespace", "id"))) {
            self.pending.push(id.to_owned());
        }
        match name {
            "a" if node.attribute("href").is_some_and(|href| href.len() > 8192) => return Err(Error::TooLarge),
            "br" => return self.push('\n', inherited),
            "hr" | "img" | "svg" => {
                if let Some(kind) = standalone(node) {
                    self.finish(parent);
                    self.mark();
                    self.emit(kind);
                }
                return Ok(());
            }
            "td" | "th" if *parent == BlockKind::TableRow => {
                self.trim();
                if self.length != 0 {
                    self.push(' ', inherited)?;
                    self.push(' ', inherited)?;
                }
            }
            _ => {}
        }
        let list = matches!(name, "ol" | "ul");
        if list {
            let start = node.attribute("start").and_then(|n| n.parse().ok()).unwrap_or(1);
            self.lists.push((name == "ol").then_some(start));
        }
        let block = self.kind(node, parent);
        if block.is_some() {
            self.finish(parent);
        }
        let kind = block.as_ref().unwrap_or(parent);
        let style = inline(node, inherited);
        for child in node.children() {
            self.walk(child, kind, style.as_ref().unwrap_or(inherited))?;
        }
        if block.is_some() {
            self.finish(kind);
        }
        if list {
            self.lists.pop();
        }
        Ok(())
    }

    fn kind(&mut self, node: Node<'_, '_>, parent: &BlockKind) -> Option<BlockKind> {
        use BlockKind::*;
        let name = node.tag_name().name();
        if matches!(parent, TableRow | Preformatted) {
            return None;
        }
        Some(match name {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => Heading(name.as_bytes()[1] - b'0'),
            "blockquote" => Quote,
            "li" => {
                let marker = match self.lists.last_mut() {
                    Some(Some(next)) => {
                        let value = node.attribute("value").and_then(|s| s.parse().ok()).unwrap_or(*next);
                        *next = value.saturating_add(1);
                        format!("{value}.")
                    }
                    _ => "•".into(),
                };
                ListItem {
                    depth: self.lists.len().saturating_sub(1) as u8,
                    marker,
                }
            }
            "pre" => Preformatted,
            "figcaption" | "caption" => Caption,
            "tr" => TableRow,
            "aside" | "section" if epub_type(node).split_whitespace().any(|t| matches!(t, "footnote" | "endnote" | "rearnote")) => Footnote,
            "p" | "div" | "section" | "aside" | "article" | "figure" | "ol" | "ul" | "table" => parent.clone(),
            _ => return None,
        })
    }

    fn text(&mut self, text: &str, style: &Style, pre: bool) -> Result<(), Error> {
        for c in text.chars() {
            if whitespace(c) && !pre {
                if !self.text.ends_with(whitespace) {
                    self.push(' ', style)?;
                }
            } else {
                if !self.pending.is_empty() && !whitespace(c) {
                    self.mark();
                }
                self.push(c, style)?;
            }
        }
        Ok(())
    }

    fn mark(&mut self) {
        self.ids.extend(self.pending.drain(..).map(|id| (id, self.length)));
    }

    fn push(&mut self, ch: char, style: &Style) -> Result<(), Error> {
        if self.length == 0 && whitespace(ch) {
            return Ok(());
        }
        if let Some(last) = self.runs.last_mut().filter(|r| r.style == *style) {
            last.range.end += 1;
        } else {
            // A single long href could otherwise be copied into thousands of nested style runs.
            self.link_bytes += style.link.as_ref().map_or(0, String::len);
            if self.link_bytes > 32 * 1024 * 1024 {
                return Err(Error::TooLarge);
            }
            self.runs.push(Run {
                range: self.length..self.length + 1,
                style: style.clone(),
            });
        }
        self.text.push(ch);
        self.length += 1;
        Ok(())
    }

    fn trim(&mut self) {
        while self.text.ends_with(whitespace) {
            self.text.pop();
            self.length -= 1;
        }
        while self.runs.last().is_some_and(|r| r.range.start >= self.length) {
            self.runs.pop();
        }
        if let Some(last) = self.runs.last_mut() {
            last.range.end = self.length;
        }
    }

    fn finish(&mut self, kind: &BlockKind) {
        self.trim();
        if self.length != 0 {
            self.emit(kind.clone());
        }
    }

    fn emit(&mut self, kind: BlockKind) {
        let mut start = 0;
        if let Some(previous) = self.chapter.blocks.last() {
            self.chapter.text.push('\n');
            start = previous.range.end + 1;
        }
        if !is_nfc(&self.text) {
            self.normalize();
        }
        for (id, offset) in self.ids.drain(..) {
            self.chapter.anchors.entry(id).or_insert(start + offset);
        }
        for run in &mut self.runs {
            run.range = start + run.range.start..start + run.range.end;
        }
        self.chapter.text.push_str(&self.text);
        self.chapter.blocks.push(Block {
            kind,
            range: start..start + self.length,
            runs: mem::take(&mut self.runs),
        });
        self.text.clear();
        self.length = 0;
    }

    fn normalize(&mut self) {
        let normalized: String = self.text.nfc().collect();
        // Both strings have the same canonical decomposition. Align their boundaries
        // by decomposed length, assigning a composed scalar to its first source run.
        let mut output = normalized.chars();
        let mut remaining = 0;
        let mut count = 0u32;
        let mut offsets = Vec::with_capacity(self.length + 1);
        offsets.push(0);
        for ch in self.text.chars() {
            let width = std::iter::once(ch).nfd().count();
            while remaining < width {
                let next = output.next().expect("equal canonical decompositions");
                remaining += std::iter::once(next).nfd().count();
                count += 1;
            }
            remaining -= width;
            offsets.push(count);
        }
        for run in &mut self.runs {
            run.range = offsets[run.range.start] as usize..offsets[run.range.end] as usize;
        }
        self.runs.retain(|r| !r.range.is_empty());
        for (_, offset) in &mut self.ids {
            *offset = offsets[*offset] as usize;
        }
        self.text = normalized;
        self.length = count as usize;
    }
}

/* === Public Functions === */

/* === Private Functions === */

pub(crate) fn convert(bytes: &[u8]) -> Result<Chapter, Error> {
    let mut builder = Builder::default();
    let style = Style::default();
    let kind = BlockKind::Paragraph;
    match std::str::from_utf8(bytes).map_err(invalid).and_then(parse) {
        Ok(doc) => builder.walk(doc.root_element(), &kind, &style)?,
        Err(Error::Invalid(_)) => builder.text("This chapter could not be read.", &style, false)?,
        Err(error) => return Err(error),
    }
    builder.finish(&kind);
    let end = builder.chapter.blocks.last().map_or(0, |b| b.range.end);
    for id in builder.pending {
        builder.chapter.anchors.entry(id).or_insert(end);
    }
    Ok(builder.chapter)
}

fn whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

fn inline(node: Node<'_, '_>, inherited: &Style) -> Option<Style> {
    Some(match node.tag_name().name() {
        "em" | "i" | "cite" => Style { emphasis: true, ..inherited.clone() },
        "strong" | "b" => Style { strong: true, ..inherited.clone() },
        "code" | "kbd" | "samp" | "tt" => Style { code: true, ..inherited.clone() },
        "sup" => Style { superscript: true, ..inherited.clone() },
        "sub" => Style { subscript: true, ..inherited.clone() },
        "small" => Style { small: true, ..inherited.clone() },
        "a" => Style {
            link: Some(node.attribute("href")?.into()),
            ..inherited.clone()
        },
        _ => return None,
    })
}

fn standalone(node: Node<'_, '_>) -> Option<BlockKind> {
    let href = match node.tag_name().name() {
        "hr" => return Some(BlockKind::Rule),
        "img" => node.attribute("src")?,
        _ => {
            let image = node.descendants().find(|n| n.has_tag_name("image"))?;
            image.attribute(("http://www.w3.org/1999/xlink", "href")).or_else(|| image.attribute("href"))?
        }
    };
    let alt = node.attribute("alt").or_else(|| node.attribute("aria-label")).unwrap_or_default();
    Some(BlockKind::Image { href: href.into(), alt: alt.into() })
}

/* === Tests === */
