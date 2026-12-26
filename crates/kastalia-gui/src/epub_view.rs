/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! The EPUB reader beside the outline. Kastalia lays a book out itself: each chapter is a list of
//! blocks of text with styled runs, set in the app's own fonts, so it follows the theme and the text
//! size. A selection becomes a highlight block on the book's page, as in the PDF reader.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

// Third Party Imports
use gpui_kit::*;
use image::Frame as Still;

// Local Imports
use crate::app::Outliner;
use crate::components::{ToolButton, h_stack};
use crate::menu::{DecreaseTextSize, IncreaseTextSize, ResetTextSize};
use crate::reader::{CONTEXT, Entry, MISSING, Menu, Place, Reader, ReaderView, entries, swatch};
use crate::theme::{Palette, mono_family, sans_family, serif_family, ui};
use kastalia_domain::highlight::{Anchor, Format};
use kastalia_domain::{File, NodeId};
use kastalia_epub::{Block, BlockKind, Book, Chapter, Info, Match, Style};
use kastalia_runtime::BlobStore;

/* === Constants === */

/// The book's smallest, starting and largest text size, in logical pixels.
const TEXT: (f32, f32, f32) = (12., 17., 30.);

/// The widest the column of text grows, in logical pixels.
const MEASURE: f32 = 680.;

/// The most distinct pictures a chapter shows, and the most pixels they hold together.
const PICTURES: (usize, u64) = (64, 32_000_000);

/// The widest a picture is kept, in pixels; wider ones are scaled down when decoded.
const PICTURE_WIDTH: u32 = 1600;

/// How far the pointer moves, in logical pixels, before a press becomes a drag.
const DRAG: f32 = 3.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A decoded picture of the open chapter, with its size in pixels.
#[derive(Clone)]
struct Picture {
    image: Arc<RenderImage>,
    width: f32,
    height: f32,
}

/// The open chapter: its blocks and the byte at which each of its characters starts.
struct Open {
    index: usize,
    chapter: Arc<Chapter>,
    bytes: Arc<Vec<usize>>,
}

/// What the list's items need to draw the open chapter and to answer the pointer.
struct Frame {
    view: WeakEntity<EpubView>,
    open: Option<(Arc<Chapter>, Arc<Vec<usize>>)>,
    marks: Vec<(Range<usize>, Hsla)>,
    pictures: HashMap<String, Picture>,
    palette: Palette,
    size: f32,
    next: Option<String>,
}

/// A press on the open chapter's text: the character under it, where it was and the chapter it
/// was in.
struct Pressed {
    hit: Option<usize>,
    position: Point<Pixels>,
    chapter: usize,
}

/// The EPUB reader: one EPUB file block's book, the chapter in view and its selection.
pub struct EpubView {
    reader: Reader<Match>,
    book: Option<Book>,
    open: Option<Open>,
    loading: Option<usize>,
    /// The chapter that failed to open, when the body shows its problem instead of text.
    failed: Option<usize>,
    /// Counts navigations, so a chapter that finishes loading after a newer one is asked for is dropped.
    nav: u64,
    list: ListState,
    pictures: HashMap<String, Picture>,
    /// Pictures of a closed chapter, to free on the next frame.
    retired: Vec<Arc<RenderImage>>,
    size: f32,
    /// The selection's anchor and focus, as offsets into the chapter's text.
    selection: Option<(usize, usize)>,
    /// What a drag extends by, and the range the press chose: a point, a word or a block.
    unit: Unit,
    origin: Range<usize>,
    pressed: Option<Pressed>,
    dragged: bool,
    /// A revealed highlight: its chapter and range.
    flash: Option<(usize, Range<usize>)>,
    /// The offset to bring into view once its chapter is open.
    pending: Option<usize>,
    /// The block and offset to scroll to within the block, once the block has been measured.
    fine: Option<(usize, usize, u8)>,
}

/* === Enums === */

#[derive(Clone, Copy, PartialEq, Eq)]
enum Unit {
    Character,
    Word,
    Block,
}

/* === Traits === */

/* === Implementations === */

impl EpubView {
    /// A reader for `file`, the file of the file block `block`; the book opens in the background.
    pub fn new(
        outliner: WeakEntity<Outliner>, block: NodeId, file: File, blobs: Arc<dyn BlobStore>, window: &mut Window, cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            reader: Reader::new(outliner, block, file, "Find in book", window, cx),
            book: None,
            open: None,
            loading: Some(0),
            failed: None,
            nav: 0,
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            pictures: HashMap::new(),
            retired: Vec::new(),
            size: TEXT.1,
            selection: None,
            unit: Unit::Character,
            origin: 0..0,
            pressed: None,
            dragged: false,
            flash: None,
            pending: None,
            fine: None,
        };
        view.load(blobs, cx);
        view
    }

    /// Opens chapter `chapter` with `offset` of its text in view.
    fn open_at(&mut self, chapter: usize, offset: usize, cx: &mut Context<Self>) {
        self.nav += 1;
        self.flash = None;
        self.pending = Some(offset);
        match self.open.as_ref().is_some_and(|open| open.index == chapter) && self.failed.is_none() {
            true => {
                // A Chapter Still Loading Is No Longer Wanted.
                self.loading = None;
                self.place_pending(cx);
            }
            false => self.open_chapter(chapter, cx),
        }
    }

    /// The chapter shown or being shown: the open one, or the one that failed to open.
    fn here(&self) -> Option<usize> {
        self.failed.or(self.open.as_ref().map(|open| open.index))
    }

    fn info(&self) -> Option<&Info> {
        self.book.as_ref().map(Book::info)
    }

    fn load(&mut self, blobs: Arc<dyn BlobStore>, cx: &mut Context<Self>) {
        let hash = self.reader.file.hash.clone();
        let opening = cx.background_spawn(async move {
            let bytes = blobs.get(&hash).map_err(|_| MISSING.to_owned())?;
            Book::open(bytes).map_err(|error| problem(&error))
        });
        cx.spawn(async move |this, cx| {
            let opened = opening.await;
            this.update(cx, |this, cx| {
                match opened {
                    Ok(book) => {
                        let count = book.info().chapters.len();
                        this.book = Some(book);
                        // A Place Asked For While the Book Opened Is Kept, When the Book Has It.
                        let first = match this.loading.take().unwrap_or(0) {
                            first if first < count => first,
                            _ => {
                                this.pending = None;
                                0
                            }
                        };
                        this.open_chapter(first, cx);
                    }
                    Err(error) => this.reader.problem = Some(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_chapter(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(book) = self.book.clone() else {
            // The Book Is Still Opening: It Opens This Chapter When Ready.
            self.loading = Some(index);
            return;
        };
        if index >= book.info().chapters.len() {
            return;
        }
        self.loading = Some(index);
        let nav = self.nav;
        let reading = cx.background_spawn(async move {
            let chapter = book.chapter(index)?;
            let bytes: Vec<usize> = chapter.text.char_indices().map(|(at, _)| at).chain([chapter.text.len()]).collect();
            Ok::<_, kastalia_epub::Error>((chapter, bytes))
        });
        cx.spawn(async move |this, cx| {
            let read = reading.await;
            this.update(cx, |this, cx| {
                if this.loading != Some(index) || this.nav != nav {
                    return;
                }
                this.loading = None;
                match read {
                    Ok((chapter, bytes)) => this.show_chapter(index, chapter, bytes, cx),
                    Err(error) => {
                        // The Reader Stays Open, so the Other Chapters Can Still Be Read.
                        this.failed = Some(index);
                        this.reader.problem = Some(problem(&error));
                        this.selection = None;
                        this.reader.menu = None;
                        this.pressed = None;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn show_chapter(&mut self, index: usize, chapter: Arc<Chapter>, bytes: Vec<usize>, cx: &mut Context<Self>) {
        // Each Picture Is Read Once, However Often the Chapter Shows It.
        let mut seen = HashSet::new();
        let pictures: Vec<String> = chapter
            .blocks
            .iter()
            .filter_map(|block| match &block.kind {
                BlockKind::Image { href, .. } if seen.insert(href.clone()) => Some(href.clone()),
                _ => None,
            })
            .take(PICTURES.0)
            .collect();
        let count = chapter.blocks.len() + 1;
        self.open = Some(Open { index, chapter, bytes: Arc::new(bytes) });
        self.failed = None;
        self.reader.problem = None;
        self.retired.extend(self.pictures.drain().map(|(_, picture)| picture.image));
        self.selection = None;
        self.reader.menu = None;
        self.pressed = None;
        self.dragged = false;
        self.fine = None;
        self.list.reset(count);
        self.refresh_highlights(cx);
        self.place_pending(cx);
        if let Some(book) = self.book.clone()
            && !pictures.is_empty()
        {
            let decoding = cx.background_spawn(async move {
                let mut budget = PICTURES.1;
                let mut decoded = Vec::new();
                for href in pictures {
                    let Some(picture) = book.resource(index, &href).and_then(|resource| picture(resource, budget)) else { continue };
                    budget = budget.saturating_sub(picture.width as u64 * picture.height as u64);
                    decoded.push((href, picture));
                }
                decoded
            });
            cx.spawn(async move |this, cx| {
                let decoded = decoding.await;
                this.update(cx, |this, cx| {
                    match this.open.as_ref().is_some_and(|open| open.index == index) && this.failed.is_none() {
                        true => {
                            this.pictures.extend(decoded);
                            this.list.remeasure();
                        }
                        false => this.retired.extend(decoded.into_iter().map(|(_, picture)| picture.image)),
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    /// Scrolls the block holding the pending offset to the top, then, once that block has been
    /// measured, down to the offset within it.
    fn place_pending(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.open.as_ref() else { return };
        let Some(offset) = self.pending.take() else { return };
        let blocks = &open.chapter.blocks;
        let item = blocks.partition_point(|block| block.range.end < offset).min(blocks.len().saturating_sub(1));
        self.list.scroll_to(ListOffset { item_ix: item, offset_in_item: px(0.) });
        self.fine = blocks.get(item).filter(|block| offset > block.range.start).map(|_| (item, offset, 0));
        cx.notify();
    }

    /// Scrolls within a long block to the offset `place_pending` asked for, by the share of the
    /// block's characters before it.
    fn place_fine(&mut self, cx: &mut Context<Self>) {
        let Some((item, offset, tries)) = self.fine.take() else { return };
        let Some(block) = self.open.as_ref().and_then(|open| open.chapter.blocks.get(item)) else { return };
        let line = px(self.size * 1.6);
        match self.list.bounds_for_item(item).filter(|bounds| bounds.size.height > px(0.)) {
            Some(bounds) => {
                let share = (offset - block.range.start) as f32 / block.range.len().max(1) as f32;
                let down = bounds.size.height * share - line * 2.;
                if down > line {
                    self.list.scroll_to(ListOffset { item_ix: item, offset_in_item: down });
                }
            }
            None if tries < 8 => {
                self.fine = Some((item, offset, tries + 1));
                cx.notify();
            }
            None => {}
        }
    }

    fn step_chapter(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(here) = self.here() else { return };
        let count = self.info().map_or(0, |info| info.chapters.len());
        let next = here as isize + by;
        if next >= 0 && (next as usize) < count {
            self.open_at(next as usize, 0, cx);
        }
    }

    fn set_size(&mut self, size: f32, cx: &mut Context<Self>) {
        self.size = size.clamp(TEXT.0, TEXT.2);
        self.list.remeasure();
        cx.notify();
    }

    /* --- Selection --- */

    fn selected(&self) -> Option<Range<usize>> {
        let (anchor, focus) = self.selection?;
        (anchor != focus).then(|| anchor.min(focus)..anchor.max(focus))
    }

    /// A press at caret `at` over character `hit`: a single click starts a selection, a double click
    /// selects a word and a triple click a block, which a drag then extends by the same unit.
    fn press(
        &mut self, at: usize, hit: Option<usize>, clicks: usize, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let Some(chapter) = self.open.as_ref().map(|open| open.index) else { return };
        window.focus(&self.reader.focus, cx);
        self.reader.menu = None;
        self.flash = None;
        self.pressed = Some(Pressed { hit, position, chapter });
        self.dragged = false;
        let target = hit.unwrap_or(at);
        let (unit, origin) = match clicks {
            2 => (Unit::Word, self.word_at(target)),
            3.. => (Unit::Block, self.block_at(target).map(|block| block.range.clone())),
            _ => (Unit::Character, None),
        };
        self.unit = if origin.is_some() { unit } else { Unit::Character };
        self.origin = origin.unwrap_or(at..at);
        self.selection = Some((self.origin.start, self.origin.end));
        cx.notify();
    }

    fn drag(&mut self, at: usize, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(pressed) = self.pressed.as_ref() else { return };
        if self.open.as_ref().is_none_or(|open| open.index != pressed.chapter) {
            return;
        }
        let moved = (position.x - pressed.position.x).abs() + (position.y - pressed.position.y).abs();
        if !self.dragged && moved < px(DRAG) {
            return;
        }
        self.dragged = true;
        let reach = match self.unit {
            Unit::Character => at..at,
            Unit::Word => self.word_at(at).unwrap_or(at..at),
            Unit::Block => self.block_at(at).map_or(at..at, |block| block.range.clone()),
        };
        let selection = match at < self.origin.start {
            true => (self.origin.end, reach.start),
            false => (self.origin.start, reach.end.max(self.origin.end)),
        };
        if self.selection != Some(selection) {
            self.selection = Some(selection);
            cx.notify();
        }
    }

    fn release(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(pressed) = self.pressed.take() else { return };
        // A Press From a Chapter That Has Since Closed Means Nothing Here.
        if self.open.as_ref().is_none_or(|open| open.index != pressed.chapter) {
            return;
        }
        if self.selected().is_some() {
            self.reader.menu = Some(Menu::Selection(position));
        } else if !self.dragged {
            self.selection = None;
            // Only a Click on a Character Acts; a Link Inside a Highlight Is Still Followed.
            if let Some(hit) = pressed.hit {
                if let Some(link) = self.link_at(hit) {
                    self.follow(&link, cx);
                } else if let Some(shown) =
                    self.reader.highlights.iter().find(|shown| (shown.anchor.start..shown.anchor.end).contains(&hit))
                {
                    self.reader.menu = Some(Menu::Highlight(shown.block, position));
                }
            }
        }
        cx.notify();
    }

    fn block_at(&self, at: usize) -> Option<&Block> {
        let blocks = &self.open.as_ref()?.chapter.blocks;
        blocks.iter().find(|block| !block.range.is_empty() && block.range.start <= at && at <= block.range.end)
    }

    /// The word around `at`: the run of letters and digits it touches.
    fn word_at(&self, at: usize) -> Option<Range<usize>> {
        let open = self.open.as_ref()?;
        let block = self.block_at(at)?;
        let chars: Vec<char> = slice(&open.chapter.text, &open.bytes, block.range.clone()).chars().collect();
        let local = (at - block.range.start).min(chars.len());
        let word = |ch: &char| ch.is_alphanumeric() || *ch == '\'' || *ch == '’';
        let start = chars[..local].iter().rposition(|ch| !word(ch)).map_or(0, |at| at + 1);
        let end = chars[local..].iter().position(|ch| !word(ch)).map_or(chars.len(), |at| local + at);
        (start < end).then(|| block.range.start + start..block.range.start + end)
    }

    fn link_at(&self, at: usize) -> Option<String> {
        let block = self.block_at(at)?;
        block.runs.iter().find(|run| run.range.start <= at && at < run.range.end).and_then(|run| run.style.link.clone())
    }

    fn follow(&mut self, link: &str, cx: &mut Context<Self>) {
        let (Some(book), Some(open)) = (self.book.as_ref(), self.open.as_ref()) else { return };
        match book.resolve(open.index, link) {
            Some((chapter, offset)) => self.open_at(chapter, offset, cx),
            None if link.starts_with("http://") || link.starts_with("https://") => cx.open_url(link),
            None => {}
        }
    }

    /* --- Keys --- */

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Keys Typed Into the Find Field Are Its Own.
        if !self.reader.focus.is_focused(window) {
            return;
        }
        let keystroke = &event.keystroke;
        let secondary = keystroke.modifiers.secondary(cx);
        let view = self.list.viewport_bounds().size.height;
        match keystroke.key.as_str() {
            "pagedown" | "space" if !secondary => self.list.scroll_by(view * 0.9),
            "pageup" => self.list.scroll_by(-view * 0.9),
            "down" => self.list.scroll_by(px(40.)),
            "up" => self.list.scroll_by(px(-40.)),
            "home" if !secondary => self.list.scroll_to(ListOffset::default()),
            "end" if !secondary => self.list.scroll_to_end(),
            "right" if !secondary => self.step_chapter(1, cx),
            "left" if !secondary => self.step_chapter(-1, cx),
            _ if self.shared_key(event, window, cx) => {}
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /* --- Rendering --- */

    /// The colours over the open chapter's text: highlights, then find matches, the flash and the
    /// selection, each later one painted over the earlier ones.
    fn marks(&self, palette: Palette) -> Vec<(Range<usize>, Hsla)> {
        let mut marks: Vec<(Range<usize>, Hsla)> =
            self.reader.highlights.iter().map(|shown| (shown.anchor.start..shown.anchor.end, swatch(shown.color).opacity(0.38))).collect();
        if let Some(open) = self.open.as_ref() {
            for (index, found) in self.reader.find.matches.iter().enumerate().filter(|(_, found)| found.chapter == open.index) {
                let current = self.reader.find.current == Some(index);
                marks.push((found.range.clone(), palette.accent.opacity(if current { 0.45 } else { 0.2 })));
            }
        }
        if let (Some((chapter, flash)), Some(open)) = (self.flash.clone(), self.open.as_ref())
            && chapter == open.index
        {
            marks.push((flash, palette.bronze.opacity(0.45)));
        }
        if let Some(selected) = self.selected() {
            marks.push((selected, palette.link.opacity(0.3)));
        }
        marks
    }

    /// The toolbar's own controls: the chapter and the text size.
    fn controls(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let count = self.info().map_or(0, |info| info.chapters.len());
        let at = self.here();
        let place = at.map_or_else(String::new, |at| format!("{} / {count}", at + 1));
        vec![
            ToolButton::new("epub-previous", "chevron-left")
                .tooltip("Previous Chapter")
                .enabled(at.is_some_and(|at| at > 0))
                .on_click(cx.listener(|this, _, _, cx| this.step_chapter(-1, cx)))
                .into_any_element(),
            div().text_size(ui(12.)).text_color(palette.muted).whitespace_nowrap().child(place).into_any_element(),
            ToolButton::new("epub-next", "chevron-right")
                .tooltip("Next Chapter")
                .enabled(at.is_some_and(|at| at + 1 < count))
                .on_click(cx.listener(|this, _, _, cx| this.step_chapter(1, cx)))
                .into_any_element(),
            ToolButton::new("epub-smaller", "a-arrow-down")
                .tooltip("Smaller Text")
                .on_click(cx.listener(|this, _, _, cx| this.set_size(this.size - 1., cx)))
                .into_any_element(),
            ToolButton::new("epub-larger", "a-arrow-up")
                .tooltip("Larger Text")
                .on_click(cx.listener(|this, _, _, cx| this.set_size(this.size + 1., cx)))
                .into_any_element(),
        ]
    }

    fn render_text(&self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let next = self.open.as_ref().and_then(|open| {
            let info = self.info()?;
            let next = info.chapters.get(open.index + 1)?;
            Some(next.title.clone().unwrap_or_else(|| format!("Part {}", open.index + 2)))
        });
        let frame = Rc::new(Frame {
            view: cx.entity().downgrade(),
            open: self.open.as_ref().map(|open| (open.chapter.clone(), open.bytes.clone())),
            marks: self.marks(palette),
            pictures: self.pictures.clone(),
            palette,
            size: self.size,
            next,
        });
        list(self.list.clone(), move |index, _, _| item(&frame, index)).size_full().into_any_element()
    }
}

impl ReaderView for EpubView {
    type Match = Match;

    const MATCHES: usize = 500;

    const NO_CONTENTS: &'static str = "This book has no contents.";

    fn reader(&self) -> &Reader<Match> {
        &self.reader
    }

    fn reader_mut(&mut self) -> &mut Reader<Match> {
        &mut self.reader
    }

    /// The book's title and the chapter's.
    fn title(&self) -> String {
        let Some(info) = self.info() else { return String::new() };
        let title = if info.title.trim().is_empty() { &self.reader.file.name } else { &info.title };
        match self.here().and_then(|at| info.chapters.get(at)?.title.as_ref()) {
            Some(chapter) if chapter != title => format!("{title} · {chapter}"),
            _ => title.clone(),
        }
    }

    fn contents(&self) -> Vec<Entry> {
        let Some(info) = self.info() else { return Vec::new() };
        entries(&info.contents, |item| (item.label.clone(), Some((item.chapter, item.offset as f64)), item.children.as_slice()))
    }

    /// The chapter in view and the offset of the block at the top of it.
    fn place(&self) -> Option<Place> {
        let open = self.open.as_ref()?;
        let top = self.list.logical_scroll_top().item_ix;
        Some((open.index, open.chapter.blocks.get(top).map_or(0, |block| block.range.start) as f64))
    }

    fn go_to(&mut self, (chapter, offset): Place, cx: &mut Context<Self>) {
        self.open_at(chapter, offset as usize, cx);
    }

    fn reveal(&mut self, anchor: &Anchor, cx: &mut Context<Self>) {
        self.open_at(anchor.page, anchor.start, cx);
        self.flash = Some((anchor.page, anchor.start..anchor.end));
    }

    fn paints(&self, anchor: &Anchor) -> bool {
        anchor.format == Format::Epub && self.open.as_ref().is_some_and(|open| open.index == anchor.page)
    }

    fn selected_text(&self) -> Option<String> {
        let open = self.open.as_ref()?;
        Some(slice(&open.chapter.text, &open.bytes, self.selected()?))
    }

    fn selected_anchor(&self) -> Option<Anchor> {
        let (open, range) = (self.open.as_ref()?, self.selected()?);
        let text = |range| slice(&open.chapter.text, &open.bytes, range);
        Some(Anchor {
            format: Format::Epub,
            hash: self.reader.file.hash.clone(),
            page: open.index,
            quads: Vec::new(),
            exact: text(range.clone()),
            prefix: text(range.start.saturating_sub(CONTEXT)..range.start),
            suffix: text(range.end..(range.end + CONTEXT).min(open.bytes.len() - 1)),
            start: range.start,
            end: range.end,
        })
    }

    fn holds(&self) -> bool {
        self.selection.is_some() || self.flash.is_some()
    }

    fn let_go(&mut self) {
        self.selection = None;
        self.flash = None;
        self.pressed = None;
    }

    fn search(&self, query: String, cx: &mut Context<Self>) -> Option<Task<Vec<Match>>> {
        let book = self.book.clone()?;
        Some(cx.background_spawn(async move { book.search(&query, Self::MATCHES) }))
    }

    fn ahead(&self, found: &Match) -> bool {
        found.chapter >= self.here().unwrap_or(0)
    }

    fn show_match(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(found) = self.reader.find.matches.get(index) else { return };
        let (chapter, start) = (found.chapter, found.range.start);
        self.open_at(chapter, start, cx);
    }

    fn moves(&self) -> u64 {
        self.nav
    }
}

impl Render for EpubView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::get(cx);
        if std::mem::take(&mut self.reader.highlights_stale) {
            self.refresh_highlights(cx);
        }
        for image in self.retired.drain(..) {
            window.drop_image(image).ok();
        }
        self.place_fine(cx);
        let controls = self.controls(palette, cx);
        let text = self
            .open
            .is_some()
            .then(|| div().id("epub-text").relative().flex_1().min_w_0().h_full().child(self.render_text(palette, cx)).into_any_element());
        self.frame(controls, text, palette, cx)
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(|this, _: &IncreaseTextSize, _, cx| this.set_size(this.size + 1., cx)))
            .on_action(cx.listener(|this, _: &DecreaseTextSize, _, cx| this.set_size(this.size - 1., cx)))
            .on_action(cx.listener(|this, _: &ResetTextSize, _, cx| this.set_size(TEXT.1, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, event: &MouseUpEvent, _, cx| this.release(event.position, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, event: &MouseUpEvent, _, cx| this.release(event.position, cx)))
    }
}

/* === Private Functions === */

/// Item `index` of the open chapter's list: a block, or the way on to the next chapter after the last.
fn item(frame: &Rc<Frame>, index: usize) -> AnyElement {
    let Some((chapter, bytes)) = frame.open.as_ref() else { return div().into_any_element() };
    let palette = frame.palette;
    let column = |inner: AnyElement| h_stack().w_full().justify_center().px_6().child(div().w_full().max_w(px(MEASURE)).child(inner));
    let Some(block) = chapter.blocks.get(index) else {
        // The Last Item: the Way On.
        let view = frame.view.clone();
        let next = match frame.next.clone() {
            Some(next) => div()
                .id("epub-next-chapter")
                .px_3()
                .py_1p5()
                .rounded_md()
                .border_1()
                .border_color(palette.rule)
                .cursor_pointer()
                .text_size(ui(13.))
                .text_color(palette.link)
                .hover(|button| button.bg(palette.plate))
                .child(format!("Next: {next}"))
                .on_click(move |_, _, cx| {
                    view.update(cx, |this, cx| this.step_chapter(1, cx)).ok();
                })
                .into_any_element(),
            None => div().text_size(ui(12.)).text_color(palette.faint).child("The end of the book.").into_any_element(),
        };
        return column(div().py_8().flex().justify_center().child(next).into_any_element()).into_any_element();
    };
    let size = frame.size;
    let content = match &block.kind {
        BlockKind::Rule => div().my_4().mx_auto().w(px(120.)).h(px(1.)).bg(palette.rule).into_any_element(),
        BlockKind::Image { href, alt } => match frame.pictures.get(href) {
            Some(picture) => {
                let width = picture.width.min(MEASURE);
                let height = picture.height * width / picture.width.max(1.);
                h_stack().w_full().justify_center().py_2().child(img(picture.image.clone()).w(px(width)).h(px(height))).into_any_element()
            }
            None => div()
                .py_2()
                .text_size(px(size * 0.8))
                .text_color(palette.faint)
                .italic()
                .child(if alt.is_empty() { "Picture".to_owned() } else { format!("Picture: {alt}") })
                .into_any_element(),
        },
        kind => text_block(frame, chapter, bytes, block, index, kind),
    };
    column(content).into_any_element()
}

/// A block of text: its styled runs with the marks over them, answering the pointer.
fn text_block(frame: &Rc<Frame>, chapter: &Chapter, bytes: &[usize], block: &Block, index: usize, kind: &BlockKind) -> AnyElement {
    let (palette, size) = (frame.palette, frame.size);
    let text: SharedString = slice(&chapter.text, bytes, block.range.clone()).into();
    let (family, scale, weight) = match kind {
        BlockKind::Heading(level) => (serif_family(), [1.7, 1.4, 1.2, 1.1, 1.0, 1.0][(*level).clamp(1, 6) as usize - 1], FontWeight::BOLD),
        BlockKind::Preformatted => (mono_family(), 0.85, FontWeight::NORMAL),
        BlockKind::Caption | BlockKind::Footnote => (sans_family(), 0.85, FontWeight::NORMAL),
        _ => (sans_family(), 1.0, FontWeight::NORMAL),
    };
    let color = match kind {
        BlockKind::Caption | BlockKind::Footnote => palette.muted,
        _ => palette.ink,
    };
    let styled = StyledText::new(text.clone()).with_runs(runs(block, bytes, &frame.marks, family, weight, color, palette));
    let layout = styled.layout().clone();
    let start = block.range.start;
    // The Caret Nearest the Pointer, and the Character Under It When the Pointer Is on One.
    let offset_at = move |position: Point<Pixels>| -> (usize, Option<usize>) {
        let to_char = |byte: usize| {
            let byte = (0..=byte.min(text.len())).rev().find(|at| text.is_char_boundary(*at)).unwrap_or(0);
            (byte, start + text[..byte].chars().count())
        };
        match layout.index_for_position(position) {
            Ok(byte) => {
                let (byte, hit) = to_char(byte);
                let next = text[byte..].chars().next().map_or(byte, |ch| byte + ch.len_utf8());
                // Past the Middle of a Glyph, the Caret Falls After It.
                let after = match (layout.position_for_index(byte), layout.position_for_index(next)) {
                    (Some(left), Some(right)) if right.y == left.y => position.x > (left.x + right.x) / 2.,
                    _ => false,
                };
                (if after { to_char(next).1 } else { hit }, Some(hit))
            }
            Err(byte) => (to_char(byte).1, None),
        }
    };
    let (down_view, move_view, down_at) = (frame.view.clone(), frame.view.clone(), offset_at.clone());
    let body = div()
        .id(("epub-block", index))
        .w_full()
        .cursor(CursorStyle::IBeam)
        .text_size(px(size * scale))
        .line_height(relative(if matches!(kind, BlockKind::Heading(_)) { 1.3 } else { 1.6 }))
        .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, window, cx| {
            let (at, hit) = down_at(event.position);
            down_view.update(cx, |this, cx| this.press(at, hit, event.click_count, event.position, window, cx)).ok();
        })
        .on_mouse_move(move |event: &MouseMoveEvent, _, cx| {
            if event.pressed_button == Some(MouseButton::Left) {
                let (at, _) = offset_at(event.position);
                move_view.update(cx, |this, cx| this.drag(at, event.position, cx)).ok();
            }
        })
        .child(styled);
    match kind {
        BlockKind::Heading(level) => {
            div().w_full().pt(px(size * if *level <= 2 { 1.6 } else { 1.0 })).pb(px(size * 0.5)).child(body).into_any_element()
        }
        BlockKind::Quote => div()
            .w_full()
            .py(px(size * 0.4))
            .child(div().border_l_2().border_color(palette.rule).pl(px(size)).text_color(palette.muted).child(body))
            .into_any_element(),
        BlockKind::ListItem { depth, marker } => h_stack()
            .w_full()
            .items_start()
            .py(px(size * 0.15))
            .pl(px(size * 1.4 * f32::from(*depth)))
            .child(
                div()
                    .flex_none()
                    .w(px(size * 1.6))
                    .text_size(px(size))
                    .line_height(relative(1.6))
                    .text_color(palette.muted)
                    .child(marker.clone()),
            )
            .child(div().flex_1().min_w_0().child(body))
            .into_any_element(),
        BlockKind::Preformatted => {
            div().w_full().my(px(size * 0.5)).p(px(size * 0.6)).rounded_md().bg(palette.plate).child(body).into_any_element()
        }
        BlockKind::Caption => div().w_full().pb(px(size * 0.6)).flex().justify_center().child(body).into_any_element(),
        BlockKind::Footnote => {
            div().w_full().mt(px(size * 0.6)).pt(px(size * 0.4)).border_t_1().border_color(palette.rule).child(body).into_any_element()
        }
        _ => div().w_full().py(px(size * 0.35)).child(body).into_any_element(),
    }
}

/// The text runs of `block`: its styles split wherever a mark starts or ends, each piece taking the
/// colour of the last mark over it.
fn runs(
    block: &Block, bytes: &[usize], marks: &[(Range<usize>, Hsla)], family: &'static str, weight: FontWeight, color: Hsla, palette: Palette,
) -> Vec<TextRun> {
    let range = block.range.clone();
    // Only the Marks Over This Block Count; a Chapter Has at Most a Few Hundred.
    let marks: Vec<&(Range<usize>, Hsla)> =
        marks.iter().filter(|(marked, _)| marked.start < range.end && range.start < marked.end).collect();
    let mut cuts: Vec<usize> = vec![range.start, range.end];
    cuts.extend(block.runs.iter().flat_map(|run| [run.range.start, run.range.end]));
    for (marked, _) in &marks {
        cuts.extend([marked.start, marked.end]);
    }
    cuts.retain(|at| range.start <= *at && *at <= range.end);
    cuts.sort_unstable();
    cuts.dedup();
    let plain = Style::default();
    let mut out = Vec::with_capacity(cuts.len());
    // The Runs Are Sorted and Do Not Overlap, so One Cursor Walks Them Beside the Cuts.
    let mut run = 0;
    for piece in cuts.windows(2) {
        let (from, to) = (piece[0], piece[1]);
        while block.runs.get(run).is_some_and(|each| each.range.end <= from) {
            run += 1;
        }
        let style = block.runs.get(run).filter(|each| each.range.start <= from).map_or(&plain, |each| &each.style);
        let background = marks.iter().rev().find(|(marked, _)| marked.start <= from && from < marked.end).map(|(_, color)| *color);
        let mut font = font(if style.code { mono_family() } else { family });
        font.weight = if style.strong { FontWeight::BOLD } else { weight };
        font.style = if style.emphasis { FontStyle::Italic } else { FontStyle::Normal };
        let link = style.link.is_some();
        out.push(TextRun {
            len: bytes[to] - bytes[from],
            font,
            color: match (link, style.small || style.superscript || style.subscript) {
                (true, _) => palette.link,
                (false, true) => palette.muted,
                (false, false) => color,
            },
            background_color: background,
            underline: link.then(|| UnderlineStyle {
                thickness: px(1.),
                color: Some(palette.link.opacity(0.5)),
                wavy: false,
            }),
            strikethrough: None,
        });
    }
    out
}

/// The characters `range` of `text`, whose characters start at `bytes`.
fn slice(text: &str, bytes: &[usize], range: Range<usize>) -> String {
    let last = bytes.len() - 1;
    let (from, to) = (range.start.min(last), range.end.min(last));
    text[bytes[from]..bytes[to.max(from)]].to_owned()
}

/// A picture to paint from a resource of the book, decoded here to one still frame no wider than
/// `PICTURE_WIDTH`, or None when it is not a picture, cannot be decoded or would hold more than
/// `budget` pixels.
fn picture(resource: kastalia_epub::Resource, budget: u64) -> Option<Picture> {
    if !matches!(resource.media_type.as_str(), "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp" | "image/bmp") {
        return None;
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(&resource.bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    // An Animated Picture Decodes to Its First Frame Alone.
    let mut decoded = reader.decode().ok()?;
    if decoded.width() > PICTURE_WIDTH {
        let height = (u64::from(decoded.height()) * u64::from(PICTURE_WIDTH) / u64::from(decoded.width())).max(1) as u32;
        decoded = decoded.resize_exact(PICTURE_WIDTH, height, image::imageops::FilterType::Triangle);
    }
    let (width, height) = (decoded.width(), decoded.height());
    if u64::from(width) * u64::from(height) > budget {
        return None;
    }
    // GPUI Paints BGRA.
    let mut pixels = decoded.into_rgba8();
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Picture {
        image: Arc::new(RenderImage::new([Still::new(pixels)])),
        width: width as f32,
        height: height as f32,
    })
}

fn problem(error: &kastalia_epub::Error) -> String {
    match error {
        kastalia_epub::Error::Protected => "This book is protected, which Kastalia cannot read. Open it externally.".into(),
        kastalia_epub::Error::FixedLayout => "This book has fixed pages, which Kastalia does not lay out yet. Open it externally.".into(),
        kastalia_epub::Error::TooLarge => "This book is too large to open here. Open it externally.".into(),
        other => format!("This book cannot be shown: {other}."),
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn slices_count_characters() {
        let text = "ça va? très bien";
        let bytes: Vec<usize> = text.char_indices().map(|(at, _)| at).chain([text.len()]).collect();
        assert_eq!(slice(text, &bytes, 0..5), "ça va");
        assert_eq!(slice(text, &bytes, 7..11), "très");
        assert_eq!(slice(text, &bytes, 14..99), "en");
    }
}
