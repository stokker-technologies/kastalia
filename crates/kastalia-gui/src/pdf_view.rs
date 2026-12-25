/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The PDF viewer: a pane beside the outline that shows a PDF file block's pages in one continuous
// column. The wheel scrolls and, with the secondary key, zooms around the pointer; the toolbar
// fits the width, steps the zoom, finds text, lists the contents and goes to a page. Dragging over
// text selects it, a double click selects a word and a triple click a line. A selection offers
// Copy and one swatch per highlight colour: a swatch adds a highlight block to the book's page
// (see `kastalia_domain::highlight`), and a click on a highlight offers its colours, Go to Note
// and Delete. The pages are drawn by `kastalia_pdf` on its worker thread: a page small enough is
// drawn whole, and when the zoom makes it larger only the visible part is drawn, in one pass, over
// a smaller drawing of the whole page that shows while it is on its way.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

// Third Party Imports
use gpui_kit::component::Sizable;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use image::{Frame, RgbaImage};

// Local Imports
use crate::app::Outliner;
use crate::components::{ToolButton, h_stack, reader_find, reader_toolbar, v_stack};
use crate::menu::{DecreaseTextSize, IncreaseTextSize, ResetTextSize};
use crate::theme::{Palette, ui};
use kastalia_domain::highlight::{self, Anchor, Color};
use kastalia_domain::{File, NodeId, file_block};
use kastalia_pdf::{Document, Info, Match, PageText, Point as PdfPoint, Quad, Raster, Window as Area};
use kastalia_runtime::BlobStore;

/* === Constants === */

/// The space around and between pages, in logical pixels.
const PAD: f32 = 16.;
const GAP: f32 = 12.;

/// The width of the scroll bar, in logical pixels.
const BAR: f32 = 8.;

/// How far the zoom goes out and in, in logical pixels per point.
const ZOOM: (f32, f32) = (0.1, 8.);

/// The zoom of one toolbar step.
const STEP: f32 = 1.2;

/// The most device pixels a page is drawn whole with; a larger page is drawn as its visible part
/// over a drawing of the whole page no larger than `BASE`.
const WHOLE: f32 = 12_000_000.;
const BASE: f32 = 3_000_000.;

/// The pages above and below the visible ones that are drawn ahead.
const AHEAD: usize = 1;

/// How many characters of text before and after a highlight anchor it.
const CONTEXT: usize = 48;

/// The most matches a search lists.
const MATCHES: usize = 2_000;

/// The width of the contents list.
const CONTENTS_WIDTH: f32 = 240.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// One drawing of a page, or of part of it: `area` in device pixels of the page drawn at `scale`
/// device pixels per point.
#[derive(Clone)]
struct Drawn {
    scale: f32,
    area: Area,
    image: Arc<RenderImage>,
}

/// The drawings a page has: the whole page, and the visible part when the page is too large to
/// draw whole at the zoom.
#[derive(Clone, Default)]
struct Drawings {
    whole: Option<Drawn>,
    part: Option<Drawn>,
}

/// A drawing on its way.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Wanted {
    page: usize,
    scale: u32,
    area: (u32, u32, u32, u32),
    part: bool,
}

/// Selected text: the glyphs from `anchor` to `focus` of a page, in reading order.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Selection {
    page: usize,
    anchor: usize,
    focus: usize,
}

/// A highlight shown on its page.
#[derive(Clone)]
struct Shown {
    block: NodeId,
    anchor: Anchor,
    color: Color,
}

/// What a press on a page started.
#[derive(Clone, Copy, PartialEq)]
enum Press {
    None,
    Selecting,
    Scrollbar { grab: f32 },
}

/// The floating menu over the pages, at a point from the pane's corner.
#[derive(Clone, Copy, PartialEq)]
enum Menu {
    Selection(Point<Pixels>),
    Highlight(NodeId, Point<Pixels>),
}

/// The find bar's state.
struct Find {
    /// Whether the find row is shown.
    open: bool,
    input: Entity<InputState>,
    query: String,
    matches: Vec<Match>,
    current: Option<usize>,
    searching: bool,
    /// Counts searches, so a search that finishes after a newer one or a clear is dropped.
    generation: u64,
}

/// The PDF viewer pane: one PDF file block's pages, its view and its selection.
pub struct PdfView {
    outliner: WeakEntity<Outliner>,
    focus: FocusHandle,
    block: NodeId,
    file: File,
    document: Option<Document>,
    problem: Option<String>,

    /// Logical pixels per point, and whether it follows the pane's width.
    zoom: f32,
    fit: bool,

    /// The scroll position, in logical pixels from the column's corner.
    scroll: (f32, f32),

    /// The pages' area as last painted: its corner in the window and its size.
    surface: Rc<Cell<Bounds<Pixels>>>,
    scale_factor: f32,

    drawings: HashMap<usize, Drawings>,
    pending: HashSet<Wanted>,
    retired: Vec<Arc<RenderImage>>,
    cancel: Arc<AtomicU64>,
    generation: u64,
    /// The drawing scale asked for last; a new one cancels drawings on their way.
    asked_scale: f32,

    texts: HashMap<usize, Arc<PageText>>,
    reading: HashSet<usize>,

    highlights: Vec<Shown>,
    /// True until the first render reads the highlights; the outliner is busy while it makes the view.
    highlights_stale: bool,
    selection: Option<Selection>,
    press: Press,
    pressed_at: Point<Pixels>,
    menu: Option<Menu>,

    find: Find,
    contents: bool,
    page_input: Entity<InputState>,

    /// A place to show once its page's text is read, and the quads to flash there.
    pending_reveal: Option<(usize, Vec<[f32; 8]>)>,
    pending_place: Option<(usize, f32)>,
    flash: Option<(usize, Vec<[f32; 8]>)>,

    _subscriptions: Vec<Subscription>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl PdfView {
    /// A viewer for `file`, the file of the file block `block`; the document opens in the background.
    pub fn new(
        outliner: WeakEntity<Outliner>, block: NodeId, file: File, blobs: Arc<dyn BlobStore>, window: &mut Window, cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in document"));
        let page_input = cx.new(|cx| InputState::new(window, cx).placeholder("Page"));
        let mut subscriptions = vec![
            cx.subscribe_in(&input, window, |this: &mut Self, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { shift, .. } = event {
                    this.find_next(!shift, window, cx);
                }
            }),
            cx.subscribe_in(&page_input, window, |this: &mut Self, input, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let typed = input.read(cx).value().trim().to_owned();
                    this.go_to_label(&typed, cx);
                    window.focus(&this.focus, cx);
                }
            }),
        ];
        if let Some(outliner) = outliner.upgrade() {
            subscriptions.push(cx.observe(&outliner, |this, _, cx| {
                this.refresh_highlights(cx);
                cx.notify();
            }));
        }
        let mut view = Self {
            outliner,
            focus: cx.focus_handle(),
            block,
            file,
            document: None,
            problem: None,
            zoom: 1.,
            fit: true,
            scroll: (0., 0.),
            surface: Rc::new(Cell::new(Bounds::default())),
            scale_factor: window.scale_factor(),
            drawings: HashMap::new(),
            pending: HashSet::new(),
            retired: Vec::new(),
            cancel: Arc::new(AtomicU64::new(0)),
            generation: 0,
            asked_scale: 0.,
            texts: HashMap::new(),
            reading: HashSet::new(),
            highlights: Vec::new(),
            highlights_stale: true,
            selection: None,
            press: Press::None,
            pressed_at: Point::default(),
            menu: None,
            find: Find {
                open: false,
                input,
                query: String::new(),
                matches: Vec::new(),
                current: None,
                searching: false,
                generation: 0,
            },
            contents: false,
            page_input,
            pending_reveal: None,
            pending_place: None,
            flash: None,
            _subscriptions: subscriptions,
        };
        view.open(blobs, cx);
        view
    }

    /// The file block this viewer shows.
    pub fn block(&self) -> NodeId {
        self.block
    }

    /// The file this viewer shows.
    pub fn file(&self) -> &File {
        &self.file
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Where the view is: the page at the top of the pane and how far down it, as a fraction.
    pub fn position(&self) -> Option<(usize, f32)> {
        let info = self.info()?;
        let tops = self.tops(info);
        let page = tops.iter().rposition(|top| *top <= self.scroll.1 + 1.).unwrap_or(0);
        let height = info.pages.get(page).map(|size| size.height * self.zoom).unwrap_or(1.).max(1.);
        Some((page, ((self.scroll.1 - tops[page]) / height).clamp(0., 1.)))
    }

    /// Scrolls to `page`, `fraction` of the way down it.
    pub fn restore(&mut self, page: usize, fraction: f32, cx: &mut Context<Self>) {
        let Some(info) = self.info() else { return };
        let Some(size) = info.pages.get(page) else { return };
        let top = self.tops(info)[page] + fraction * size.height * self.zoom;
        self.scroll.1 = top;
        self.clamp_scroll();
        cx.notify();
    }

    /// Scrolls to `page`, `fraction` of the way down it, once the document is open.
    pub fn pending_place(&mut self, page: usize, fraction: f32) {
        self.pending_place = Some((page, fraction));
    }

    /// Shows the highlight `anchor`: scrolls its first quad into the middle of the pane and flashes it.
    pub fn reveal(&mut self, anchor: &Anchor, cx: &mut Context<Self>) {
        self.show_quads(anchor.page, anchor.quads.clone(), cx);
    }

    fn open(&mut self, blobs: Arc<dyn BlobStore>, cx: &mut Context<Self>) {
        let hash = self.file.hash.clone();
        let opening = cx.background_spawn(async move {
            let bytes = blobs.get(&hash).map_err(|_| "This file is not on this device yet.".to_owned())?;
            Document::open(bytes).map_err(|error| problem(&error))
        });
        cx.spawn(async move |this, cx| {
            let opened = opening.await;
            this.update(cx, |this, cx| {
                match opened {
                    Ok(document) => this.document = Some(document),
                    Err(error) => this.problem = Some(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn info(&self) -> Option<&Info> {
        self.document.as_ref().map(Document::info)
    }

    /// The top of each page in the column at the zoom, in logical pixels.
    fn tops(&self, info: &Info) -> Vec<f32> {
        let mut top = PAD;
        info.pages
            .iter()
            .map(|size| {
                let at = top;
                top += size.height * self.zoom + GAP;
                at
            })
            .collect()
    }

    /// The column's size at the zoom, in logical pixels.
    fn extent(&self, info: &Info) -> (f32, f32) {
        let width = info.pages.iter().map(|size| size.width).fold(0., f32::max) * self.zoom + 2. * PAD;
        let height = info.pages.iter().map(|size| size.height * self.zoom + GAP).sum::<f32>() - GAP + 2. * PAD;
        (width, height.max(0.))
    }

    /// Page `page`'s corner in the column, in logical pixels.
    fn corner(&self, info: &Info, tops: &[f32], page: usize, view_width: f32) -> (f32, f32) {
        let width = info.pages[page].width * self.zoom;
        let column = self.extent(info).0.max(view_width);
        (((column - width) / 2.).max(PAD), tops[page])
    }

    /// The page and the point on it under `at`, a point from the pane's corner, if any.
    fn locate(&self, at: (f32, f32)) -> Option<(usize, PdfPoint)> {
        let info = self.info()?;
        let tops = self.tops(info);
        let view = self.surface.get().size;
        let (x, y) = (at.0 + self.scroll.0, at.1 + self.scroll.1);
        let page = tops.iter().rposition(|top| *top <= y)?;
        let (left, top) = self.corner(info, &tops, page, view.width.as_f32());
        let size = info.pages[page];
        let point = PdfPoint {
            x: (x - left) / self.zoom,
            y: (y - top) / self.zoom,
        };
        (point.x >= -GAP / self.zoom && point.x <= size.width + GAP / self.zoom && point.y <= size.height + GAP / self.zoom)
            .then_some((page, point))
    }

    /// The pages any part of which is in the pane.
    fn visible(&self) -> Range<usize> {
        let Some(info) = self.info() else { return 0..0 };
        let tops = self.tops(info);
        let height = self.surface.get().size.height.as_f32().max(1.);
        let (from, to) = (self.scroll.1, self.scroll.1 + height);
        let first = tops.iter().rposition(|top| *top <= from).unwrap_or(0);
        let last = tops.iter().rposition(|top| *top <= to).unwrap_or(first);
        first..last + 1
    }

    fn clamp_scroll(&mut self) {
        let Some(info) = self.info() else { return };
        let (width, height) = self.extent(info);
        let view = self.surface.get().size;
        self.scroll.0 = self.scroll.0.clamp(0., (width - view.width.as_f32()).max(0.));
        self.scroll.1 = self.scroll.1.clamp(0., (height - view.height.as_f32()).max(0.));
    }

    /// Sets the zoom, keeping the point under `at` (from the pane's corner) where it is.
    fn zoom_to(&mut self, zoom: f32, at: Option<(f32, f32)>, cx: &mut Context<Self>) {
        let zoom = zoom.clamp(ZOOM.0, ZOOM.1);
        if (zoom - self.zoom).abs() < f32::EPSILON {
            return;
        }
        let view = self.surface.get().size;
        let at = at.unwrap_or((view.width.as_f32() / 2., view.height.as_f32() / 2.));
        let kept = self.locate(at);
        let place = self.position();
        self.zoom = zoom;
        match (kept, self.info()) {
            (Some((page, point)), Some(info)) => {
                let tops = self.tops(info);
                let (left, top) = self.corner(info, &tops, page, view.width.as_f32());
                self.scroll = (left + point.x * zoom - at.0, top + point.y * zoom - at.1);
            }
            // Over a Margin or a Gap: the Page in View Stays in View.
            _ => {
                if let Some((page, fraction)) = place {
                    self.restore(page, fraction, cx);
                }
            }
        }
        self.clamp_scroll();
        cx.notify();
    }

    fn step_zoom(&mut self, factor: f32, cx: &mut Context<Self>) {
        self.fit = false;
        self.zoom_to(self.zoom * factor, None, cx);
    }

    /// Makes the widest page fill the pane's width, and keeps it so as the pane resizes.
    fn fit_width(&mut self, cx: &mut Context<Self>) {
        self.fit = true;
        let width = self.surface.get().size.width.as_f32();
        if let Some(info) = self.info() {
            let widest = info.pages.iter().map(|size| size.width).fold(1., f32::max);
            let zoom = ((width - 2. * PAD - BAR) / widest).clamp(ZOOM.0, ZOOM.1);
            if width > 0. {
                let page = self.position();
                self.zoom = zoom;
                if let Some((page, fraction)) = page {
                    self.restore(page, fraction, cx);
                }
            }
        }
        cx.notify();
    }

    /// Scrolls to the printed page `label`, or to page number `label`.
    fn go_to_label(&mut self, label: &str, cx: &mut Context<Self>) {
        let Some(info) = self.info() else { return };
        let page = info
            .labels
            .iter()
            .position(|each| each.as_deref().is_some_and(|each| each.eq_ignore_ascii_case(label)))
            .or_else(|| label.parse::<usize>().ok().and_then(|number| number.checked_sub(1)).filter(|page| *page < info.pages.len()));
        if let Some(page) = page {
            self.restore(page, 0., cx);
        }
    }

    /// Scrolls `quads` of `page` into the middle of the pane and flashes them until the next click.
    fn show_quads(&mut self, page: usize, quads: Vec<[f32; 8]>, cx: &mut Context<Self>) {
        let Some(info) = self.info() else {
            self.pending_reveal = Some((page, quads));
            return;
        };
        if page >= info.pages.len() {
            return;
        }
        let tops = self.tops(info);
        let view = self.surface.get().size;
        let (left, top) = self.corner(info, &tops, page, view.width.as_f32());
        // The Quads' Box Is Centred Across the Pane, or Starts at Its Left Edge When Wider.
        let xs = quads.iter().flat_map(|quad| [quad[0], quad[2], quad[4], quad[6]]);
        let ys = quads.iter().flat_map(|quad| [quad[1], quad[3], quad[5], quad[7]]);
        let (x0, x1) = xs.fold((f32::MAX, f32::MIN), |(low, high), x| (low.min(x), high.max(x)));
        let y0 = ys.fold(f32::MAX, f32::min);
        let (x0, x1, y0) = if quads.is_empty() { (0., 0., 0.) } else { (x0, x1, y0) };
        let (width, wide) = (view.width.as_f32(), (x1 - x0) * self.zoom);
        let x = match wide + 2. * PAD <= width {
            true => left + x0 * self.zoom - (width - wide) / 2.,
            false => left + x0 * self.zoom - PAD,
        };
        self.scroll = (x, top + y0 * self.zoom - view.height.as_f32() / 3.);
        self.clamp_scroll();
        self.flash = Some((page, quads));
        cx.notify();
    }

    fn refresh_highlights(&mut self, cx: &mut Context<Self>) {
        let Some(outliner) = self.outliner.upgrade() else { return };
        let block = self.block;
        let hash = self.file.hash.clone();
        self.highlights = outliner
            .read(cx)
            .workspace
            .read(|graph| highlight::highlights(graph, block))
            .into_iter()
            .filter(|(_, anchor, _)| anchor.hash.is_empty() || same_file(&anchor.hash, &hash))
            .map(|(block, anchor, color)| Shown { block, anchor, color })
            .collect();
    }

    /// Asks for the drawings and text the visible pages need.
    fn request(&mut self, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else { return };
        let info = document.info();
        let pages = info.pages.len();
        let visible = self.visible();
        let wanted = visible.start.saturating_sub(AHEAD)..(visible.end + AHEAD).min(pages);
        let scale = bucket(self.zoom * self.scale_factor);
        let view = self.surface.get().size;
        let tops = self.tops(info);
        let mut asks = Vec::new();
        for page in wanted.clone() {
            let size = info.pages[page];
            let pixels = size.width * scale * size.height * scale;
            let drawings = self.drawings.get(&page).cloned().unwrap_or_default();
            if pixels <= WHOLE {
                // The Whole Page Is Sharp Enough Now: a Detailed Part From a Deeper Zoom Goes.
                if let Some(part) = self.drawings.get_mut(&page).and_then(|drawings| drawings.part.take()) {
                    self.retired.push(part.image);
                }
                let fresh = drawings.whole.as_ref().is_some_and(|drawn| drawn.scale == scale);
                if !fresh {
                    asks.push((page, scale, whole(size.width, size.height, scale), false));
                }
                continue;
            }
            // Too Large to Draw Whole: a Smaller Whole Page, Then the Visible Part Over It.
            let base = (BASE / (size.width * size.height)).sqrt().min(scale);
            if drawings.whole.is_none() {
                asks.push((page, base, whole(size.width, size.height, base), false));
            }
            if !visible.contains(&page) {
                continue;
            }
            let (left, top) = self.corner(info, &tops, page, view.width.as_f32());
            let margin = 0.25;
            let (vw, vh) = (view.width.as_f32(), view.height.as_f32());
            let from = ((self.scroll.0 - left - vw * margin) / self.zoom, (self.scroll.1 - top - vh * margin) / self.zoom);
            let to = ((self.scroll.0 - left + vw * (1. + margin)) / self.zoom, (self.scroll.1 - top + vh * (1. + margin)) / self.zoom);
            let area = clip_area(from, to, size.width, size.height, scale);
            let needed = clip_area(
                ((self.scroll.0 - left) / self.zoom, (self.scroll.1 - top) / self.zoom),
                ((self.scroll.0 - left + vw) / self.zoom, (self.scroll.1 - top + vh) / self.zoom),
                size.width,
                size.height,
                scale,
            );
            let covered = drawings.part.as_ref().is_some_and(|drawn| drawn.scale == scale && covers(drawn.area, needed));
            if !covered && area.width > 0 && area.height > 0 {
                asks.push((page, scale, area, true));
            }
        }
        for (page, scale, area, part) in asks {
            let key = Wanted {
                page,
                scale: scale.to_bits(),
                area: (area.x, area.y, area.width, area.height),
                part,
            };
            if self.pending.iter().any(|pending| pending.page == page && pending.part == part && pending.scale == key.scale) {
                continue;
            }
            self.pending.insert(key);
            let (document, cancel, generation) = (document.clone(), self.cancel.clone(), self.generation);
            let drawing = cx.background_spawn(async move { document.render(page, scale, area, &cancel, generation) });
            cx.spawn(async move |this, cx| {
                let drawn = drawing.await;
                this.update(cx, |this, cx| this.drawn(key, generation, scale, area, drawn, cx)).ok();
            })
            .detach();
        }
        for page in wanted {
            if !self.texts.contains_key(&page) && self.reading.insert(page) {
                let document = document.clone();
                let reading = cx.background_spawn(async move { document.text(page) });
                cx.spawn(async move |this, cx| {
                    let text = reading.await;
                    this.update(cx, |this, cx| {
                        this.reading.remove(&page);
                        if let Ok(text) = text {
                            this.texts.insert(page, text);
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
            }
        }
        // Drawings Far From View Free Their Memory.
        let keep = visible.start.saturating_sub(AHEAD + 2)..visible.end + AHEAD + 2;
        let far: Vec<usize> = self.drawings.keys().copied().filter(|page| !keep.contains(page)).collect();
        for page in far {
            if let Some(drawings) = self.drawings.remove(&page) {
                self.retired.extend(drawings.whole.into_iter().chain(drawings.part).map(|drawn| drawn.image));
            }
        }
        if self.texts.len() > 48 {
            self.texts.retain(|page, _| keep.contains(page));
        }
    }

    fn drawn(
        &mut self, key: Wanted, generation: u64, scale: f32, area: Area, drawn: Result<Raster, kastalia_pdf::Error>, cx: &mut Context<Self>,
    ) {
        // A Drawing Asked Before the Last Restart Is Stale, and Its Key May Be a Newer Ask's.
        if generation != self.generation {
            return;
        }
        self.pending.remove(&key);
        let Ok(raster) = drawn else { return };
        let Some(image) = image(raster) else { return };
        let drawn = Drawn { scale, area, image };
        let drawings = self.drawings.entry(key.page).or_default();
        let old = match key.part {
            true => drawings.part.replace(drawn),
            false => drawings.whole.replace(drawn),
        };
        self.retired.extend(old.map(|drawn| drawn.image));
        cx.notify();
    }

    /// Starts over the drawings that a new zoom makes stale; ones on their way are cancelled.
    fn restart_drawing(&mut self) {
        self.generation += 1;
        self.cancel.store(self.generation, Ordering::SeqCst);
        self.pending.clear();
    }

    fn selected(&self) -> Option<(usize, Range<usize>, Arc<PageText>)> {
        let selection = self.selection?;
        let text = self.texts.get(&selection.page)?.clone();
        let range = text.range(selection.anchor, selection.focus);
        (!range.is_empty()).then_some((selection.page, range, text))
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some((_, range, text)) = self.selected() {
            cx.write_to_clipboard(ClipboardItem::new_string(text.quote(range)));
        }
        self.menu = None;
        cx.notify();
    }

    /// Adds the selection as a highlight of `color` to the book's page.
    fn highlight(&mut self, color: Color, cx: &mut Context<Self>) {
        let Some((page, range, text)) = self.selected() else { return };
        let (prefix, suffix) = text.context(range.clone(), CONTEXT);
        let anchor = Anchor {
            format: highlight::Format::Pdf,
            hash: self.file.hash.clone(),
            page,
            quads: text.quads(range.clone()).into_iter().map(corners).collect(),
            exact: text.quote(range),
            prefix,
            suffix,
            start: 0,
            end: 0,
        };
        let (block, name) = (self.block, self.file.name.clone());
        self.outliner.update(cx, |outliner, cx| outliner.add_highlight(block, &name, anchor, color, cx)).ok();
        self.selection = None;
        self.menu = None;
        self.refresh_highlights(cx);
        cx.notify();
    }

    fn recolor(&mut self, highlight: NodeId, color: Color, cx: &mut Context<Self>) {
        self.outliner.update(cx, |outliner, cx| outliner.recolor_highlight(highlight, color, cx)).ok();
        self.menu = None;
        self.refresh_highlights(cx);
        cx.notify();
    }

    fn delete(&mut self, highlight: NodeId, cx: &mut Context<Self>) {
        self.outliner.update(cx, |outliner, cx| outliner.delete_highlight(highlight, cx)).ok();
        self.menu = None;
        self.refresh_highlights(cx);
        cx.notify();
    }

    fn go_to_note(&mut self, highlight: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.outliner.update(cx, |outliner, cx| outliner.go_to_block(highlight, window, cx)).ok();
        cx.notify();
    }

    /// Runs the find bar's query, or steps to the next (or previous) match when it has not changed.
    fn find_next(&mut self, forward: bool, _: &mut Window, cx: &mut Context<Self>) {
        let query = self.find.input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            self.find.generation += 1;
            self.find.matches.clear();
            self.find.current = None;
            self.find.searching = false;
            return cx.notify();
        }
        if query == self.find.query && !self.find.matches.is_empty() {
            let count = self.find.matches.len();
            let current = self.find.current.map_or(0, |at| if forward { (at + 1) % count } else { (at + count - 1) % count });
            self.find.current = Some(current);
            self.show_match(current, cx);
            return;
        }
        let Some(document) = self.document.clone() else { return };
        self.find.query = query.clone();
        self.find.searching = true;
        self.find.generation += 1;
        self.find.matches.clear();
        self.find.current = None;
        let generation = self.find.generation;
        let searching = cx.background_spawn(async move { document.search(&query, MATCHES) });
        cx.spawn(async move |this, cx| {
            let found = searching.await;
            this.update(cx, |this, cx| {
                if this.find.generation != generation {
                    return;
                }
                this.find.searching = false;
                this.find.matches = found.unwrap_or_default();
                // The First Match at or After the Page in View.
                let top = this.position().map_or(0, |(page, _)| page);
                let first = this.find.matches.iter().position(|each| each.page >= top).or((!this.find.matches.is_empty()).then_some(0));
                this.find.current = first;
                match first {
                    Some(first) => this.show_match(first, cx),
                    None => cx.notify(),
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn show_match(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(found) = self.find.matches.get(index).cloned() else { return };
        match self.texts.get(&found.page).cloned() {
            Some(text) => {
                let quads = text.quads(found.glyphs).into_iter().map(corners).collect();
                self.show_quads(found.page, quads, cx);
                self.flash = None;
            }
            None => {
                // Its Text Is Read Once the Page Is in View; the Next Render Places the Match.
                self.restore(found.page, 0., cx);
                self.pending_reveal = None;
                let Some(document) = self.document.clone() else { return };
                let reading = cx.background_spawn(async move { document.text(found.page) });
                let generation = self.find.generation;
                cx.spawn(async move |this, cx| {
                    let text = reading.await;
                    this.update(cx, |this, cx| {
                        if let Ok(text) = text {
                            this.texts.insert(found.page, text);
                            if this.find.generation == generation && this.find.current == Some(index) {
                                this.show_match(index, cx);
                            }
                        }
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    /// Shows the find row with its text selected, ready to type over.
    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.open = true;
        self.find.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    /// Steps through the matches, or opens the find row first.
    fn step_find(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        match self.find.open {
            true => self.find_next(forward, window, cx),
            false => self.open_find(window, cx),
        }
    }

    /// Escape closes the find row, from the row itself or once nothing is selected, and otherwise lets go
    /// of what is selected.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let resting = self.selection.is_none() && self.menu.is_none() && self.flash.is_none();
        match self.focus.is_focused(window) {
            _ if self.find.open && (resting || self.find.input.focus_handle(cx).is_focused(window)) => self.close_find(window, cx),
            true => self.dismiss(),
            false => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.open = false;
        self.find.generation += 1;
        self.find.searching = false;
        self.find.matches.clear();
        self.find.current = None;
        self.find.query.clear();
        self.find.input.update(cx, |input, cx| input.set_value("", window, cx));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let bounds = self.surface.get();
        if !bounds.contains(&event.position) || event.button != MouseButton::Left {
            return;
        }
        window.focus(&self.focus, cx);
        self.flash = None;
        self.menu = None;
        let at = ((event.position.x - bounds.origin.x).as_f32(), (event.position.y - bounds.origin.y).as_f32());
        self.pressed_at = event.position;
        // The Scroll Bar.
        if let Some(info) = self.info() {
            let (_, height) = self.extent(info);
            let view = bounds.size.height.as_f32();
            if height > view && at.0 >= bounds.size.width.as_f32() - BAR - 4. {
                let (top, length) = thumb(self.scroll.1, height, view);
                let grab = if at.1 >= top && at.1 <= top + length { at.1 - top } else { length / 2. };
                self.press = Press::Scrollbar { grab };
                self.drag_scrollbar(at.1, grab, cx);
                return;
            }
        }
        let Some((page, point)) = self.locate(at) else {
            self.selection = None;
            return cx.notify();
        };
        let Some(text) = self.texts.get(&page).cloned() else {
            self.selection = None;
            return cx.notify();
        };
        let Some(glyph) = text.hit(point) else {
            self.selection = None;
            return cx.notify();
        };
        let (anchor, focus) = match event.click_count {
            2 => ends(text.word(glyph)),
            n if n >= 3 => ends(text.line(glyph)),
            _ => (glyph, glyph),
        };
        self.selection = Some(Selection { page, anchor, focus });
        self.press = Press::Selecting;
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let bounds = self.surface.get();
        let at = ((event.position.x - bounds.origin.x).as_f32(), (event.position.y - bounds.origin.y).as_f32());
        match self.press {
            Press::Scrollbar { grab } if event.pressed_button == Some(MouseButton::Left) => self.drag_scrollbar(at.1, grab, cx),
            Press::Selecting if event.pressed_button == Some(MouseButton::Left) => {
                let Some(mut selection) = self.selection else { return };
                // Past the Pane's Edge the View Follows the Selection.
                let height = bounds.size.height.as_f32();
                if at.1 < 0. || at.1 > height {
                    self.scroll.1 += if at.1 < 0. { at.1 } else { at.1 - height } / 4.;
                    self.clamp_scroll();
                }
                let Some(text) = self.texts.get(&selection.page).cloned() else { return };
                let Some(info) = self.info() else { return };
                let tops = self.tops(info);
                let (left, top) = self.corner(info, &tops, selection.page, bounds.size.width.as_f32());
                // A Selection Stays on the Page It Started On.
                let point = PdfPoint {
                    x: (at.0 + self.scroll.0 - left) / self.zoom,
                    y: ((at.1 + self.scroll.1 - top) / self.zoom).clamp(0., info.pages[selection.page].height),
                };
                if let Some(glyph) = text.hit(point)
                    && glyph != selection.focus
                {
                    selection.focus = glyph;
                    self.selection = Some(selection);
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let press = std::mem::replace(&mut self.press, Press::None);
        if press != Press::Selecting {
            return;
        }
        let origin = self.surface.get().origin;
        let at = point(event.position.x - origin.x, event.position.y - origin.y);
        let moved = (event.position.x - self.pressed_at.x).abs() + (event.position.y - self.pressed_at.y).abs();
        if self.selected().is_some() && (moved > px(2.) || event.click_count >= 2) {
            self.menu = Some(Menu::Selection(at));
        } else {
            self.selection = None;
            let pane = (at.x.as_f32(), at.y.as_f32());
            if let Some(hit) = self.highlight_at(pane) {
                self.menu = Some(Menu::Highlight(hit, at));
            }
        }
        cx.notify();
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let bounds = self.surface.get();
        if !bounds.contains(&event.position) {
            return;
        }
        cx.stop_propagation();
        let delta = event.delta.pixel_delta(px(40.));
        if event.modifiers.secondary(cx) {
            let at = ((event.position.x - bounds.origin.x).as_f32(), (event.position.y - bounds.origin.y).as_f32());
            self.fit = false;
            self.zoom_to(self.zoom * 1.002_f32.powf(delta.y.as_f32()), Some(at), cx);
            return;
        }
        // Shift Turns a Vertical Wheel Sideways, Unless the Platform Already Has.
        let (dx, dy) = match event.modifiers.shift && delta.x.as_f32() == 0. {
            true => (delta.y.as_f32(), 0.),
            false => (delta.x.as_f32(), delta.y.as_f32()),
        };
        self.scroll = (self.scroll.0 - dx, self.scroll.1 - dy);
        self.clamp_scroll();
        self.menu = None;
        cx.notify();
    }

    fn drag_scrollbar(&mut self, y: f32, grab: f32, cx: &mut Context<Self>) {
        let Some(info) = self.info() else { return };
        let (_, height) = self.extent(info);
        let view = self.surface.get().size.height.as_f32();
        let (_, length) = thumb(self.scroll.1, height, view);
        let travel = (view - length).max(1.);
        self.scroll.1 = ((y - grab) / travel).clamp(0., 1.) * (height - view).max(0.);
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Keys Typed Into the Page and Find Fields Are Theirs.
        if !self.focus.is_focused(window) {
            return;
        }
        let view = self.surface.get().size.height.as_f32();
        let keystroke = &event.keystroke;
        let secondary = keystroke.modifiers.secondary(cx);
        let scrolled = match keystroke.key.as_str() {
            "pagedown" | "space" if !secondary => Some(view * 0.9),
            "pageup" => Some(-view * 0.9),
            "down" => Some(40.),
            "up" => Some(-40.),
            "home" if !secondary => Some(-f32::INFINITY),
            "end" if !secondary => Some(f32::INFINITY),
            _ => None,
        };
        if let Some(by) = scrolled {
            self.scroll.1 = if by.is_infinite() { if by > 0. { f32::MAX } else { 0. } } else { self.scroll.1 + by };
            self.clamp_scroll();
            cx.stop_propagation();
            return cx.notify();
        }
        match keystroke.key.as_str() {
            "c" if secondary => {
                self.copy(cx);
                cx.stop_propagation();
            }
            "f" if secondary => {
                self.open_find(window, cx);
                cx.stop_propagation();
            }
            "escape" => {
                self.escape(window, cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    /// Clears the selection, its menu and a revealed place.
    fn dismiss(&mut self) {
        self.selection = None;
        self.menu = None;
        self.flash = None;
    }

    /// Keeps the page field on the page in view while no one types in it.
    fn sync_page_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.info().and(self.position()).map(|(page, _)| (page + 1).to_string()).unwrap_or_default();
        let input = self.page_input.clone();
        if !input.focus_handle(cx).is_focused(window) && input.read(cx).value().as_ref() != place {
            input.update(cx, |input, cx| input.set_value(place, window, cx));
        }
    }

    /// The highlight under `at`, a point from the pane's corner.
    fn highlight_at(&self, at: (f32, f32)) -> Option<NodeId> {
        let (page, point) = self.locate(at)?;
        self.highlights
            .iter()
            .filter(|shown| shown.anchor.page == page)
            .find(|shown| shown.anchor.quads.iter().any(|quad| contains(*quad, point)))
            .map(|shown| shown.block)
    }

    fn render_toolbar(&self, palette: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let pages = self.info().map_or(0, |info| info.pages.len());
        let at = self.position().map_or(0, |(page, _)| page);
        // The Document's Own Name for the Page, Such as `iv`, Where It Differs From Its Place.
        let label = self.info().and_then(|info| info.labels.get(at).cloned().flatten()).filter(|label| *label != (at + 1).to_string());
        let found = match (&self.find.current, self.find.matches.len(), self.find.searching) {
            (_, _, true) => Some("Finding…".to_owned()),
            (Some(at), count, _) => Some(format!("{} of {count}{}", at + 1, if count >= MATCHES { "+" } else { "" })),
            (None, 0, _) if !self.find.query.is_empty() => Some("No matches".to_owned()),
            _ => None,
        };
        let title =
            self.info().and_then(|info| info.title.clone()).filter(|title| !title.trim().is_empty()).unwrap_or(self.file.name.clone());
        let file = self.file.clone();
        let place = div()
            .id("pdf-place")
            .pr_1()
            .text_size(ui(12.))
            .text_color(palette.muted)
            .whitespace_nowrap()
            .child(format!("/ {pages}"))
            .when_some(label, |place, label| {
                place.tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(format!("Page {label}")).build(window, cx))
            });
        let controls = vec![
            div().w(ui(44.)).child(Input::new(&self.page_input).small()).into_any_element(),
            place.into_any_element(),
            ToolButton::new("pdf-zoom-out", "zoom-out")
                .tooltip("Zoom Out")
                .on_click(cx.listener(|this, _, _, cx| this.step_zoom(1. / STEP, cx)))
                .into_any_element(),
            div()
                .w(ui(40.))
                .text_center()
                .text_size(ui(12.))
                .text_color(palette.muted)
                .child(format!("{:.0}%", self.zoom * 100. / (96. / 72.)))
                .into_any_element(),
            ToolButton::new("pdf-zoom-in", "zoom-in")
                .tooltip("Zoom In")
                .on_click(cx.listener(|this, _, _, cx| this.step_zoom(STEP, cx)))
                .into_any_element(),
            ToolButton::new("pdf-fit", "move-horizontal")
                .tooltip("Fit Width")
                .active(self.fit)
                .on_click(cx.listener(|this, _, _, cx| this.fit_width(cx)))
                .into_any_element(),
            ToolButton::new("pdf-find", "search")
                .tooltip("Find")
                .active(self.find.open)
                .on_click(cx.listener(|this, _, window, cx| match this.find.open {
                    true => this.close_find(window, cx),
                    false => this.open_find(window, cx),
                }))
                .into_any_element(),
            ToolButton::new("pdf-open", "external-link")
                .tooltip("Open Externally")
                .on_click(cx.listener(move |this, _, _, cx| {
                    let file = file.clone();
                    this.outliner.update(cx, |outliner, cx| outliner.open_file(&file, cx)).ok();
                }))
                .into_any_element(),
            ToolButton::new("pdf-close", "x")
                .tooltip("Close")
                .on_click(cx.listener(|this, _, _, cx| {
                    // The Outliner Must Not Read This View While It Is Being Updated.
                    let (hash, place) = (this.file.hash.clone(), this.position());
                    this.outliner.update(cx, |outliner, cx| outliner.forget_pdf(hash, place, cx)).ok();
                }))
                .into_any_element(),
        ];
        let contents = ToolButton::new("pdf-contents", "list-tree").tooltip("Contents").active(self.contents).on_click(cx.listener(
            |this, _, _, cx| {
                this.contents = !this.contents;
                cx.notify();
            },
        ));
        v_stack().w_full().border_b_1().border_color(palette.rule).child(reader_toolbar(contents, title, controls)).when(
            self.find.open,
            |bar| {
                let steps = [
                    ToolButton::new("pdf-find-previous", "chevron-up")
                        .tooltip("Previous Match")
                        .enabled(!self.find.matches.is_empty())
                        .on_click(cx.listener(|this, _, window, cx| this.find_next(false, window, cx))),
                    ToolButton::new("pdf-find-next", "chevron-down")
                        .tooltip("Next Match")
                        .on_click(cx.listener(|this, _, window, cx| this.find_next(true, window, cx))),
                    ToolButton::new("pdf-find-close", "x")
                        .tooltip("Close")
                        .on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx))),
                ];
                bar.child(reader_find(Input::new(&self.find.input).small().into_any_element(), found, steps, &palette))
            },
        )
    }

    fn render_contents(&self, palette: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows = Vec::new();
        if let Some(info) = self.info() {
            let mut stack: Vec<(&kastalia_pdf::OutlineItem, usize)> = info.outline.iter().rev().map(|item| (item, 0)).collect();
            while let Some((item, depth)) = stack.pop() {
                let index = rows.len();
                let (page, top) = (item.page, item.top);
                rows.push(
                    div()
                        .id(("pdf-contents-item", index))
                        .pl(ui(8. + depth as f32 * 12.))
                        .pr_2()
                        .py_0p5()
                        .text_size(ui(12.))
                        .rounded_sm()
                        .cursor_pointer()
                        .hover(|row| row.bg(palette.plate))
                        .text_color(if page.is_some() { palette.ink } else { palette.faint })
                        .child(item.title.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(page) = page {
                                let height = this.info().and_then(|info| info.pages.get(page)).map_or(1., |size| size.height);
                                this.restore(page, top.map_or(0., |top| top / height.max(1.)), cx);
                            }
                        })),
                );
                stack.extend(item.children.iter().rev().map(|child| (child, depth + 1)));
            }
        }
        let empty = rows.is_empty();
        div()
            .id("pdf-contents")
            .w(ui(CONTENTS_WIDTH))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(palette.rule)
            .py_1()
            .when(empty, |list| {
                list.child(div().p_2().text_size(ui(12.)).text_color(palette.muted).child("This document has no contents."))
            })
            .children(rows)
    }

    fn render_menu(&self, palette: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu?;
        let (at, chosen) = match menu {
            Menu::Selection(at) => (at, None),
            Menu::Highlight(block, at) => (at, Some(block)),
        };
        let current = chosen.and_then(|block| self.highlights.iter().find(|shown| shown.block == block)).map(|shown| shown.color);
        let swatches = Color::ALL.map(|color| {
            let picked = current == Some(color);
            div()
                .id(SharedString::from(format!("pdf-swatch-{}", color.as_str())))
                .size(ui(18.))
                .rounded_full()
                .cursor_pointer()
                .bg(swatch(color))
                .border_2()
                .border_color(if picked { palette.ink } else { transparent_black() })
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(title_case(color.as_str())).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| match chosen {
                    Some(block) => this.recolor(block, color, cx),
                    None => this.highlight(color, cx),
                }))
        });
        let action = |id: &'static str, label: &'static str| {
            div().id(id).px_2().py_0p5().rounded_sm().text_size(ui(12.)).cursor_pointer().hover(|item| item.bg(palette.plate)).child(label)
        };
        // The Menu Occludes the Pages, so a Press on It Keeps the Selection It Acts On.
        let menu = h_stack()
            .occlude()
            .gap_1p5()
            .p_1p5()
            .rounded_md()
            .bg(palette.ground)
            .border_1()
            .border_color(palette.rule)
            .shadow_md()
            .children(swatches);
        let menu = match chosen {
            None => menu.child(action("pdf-copy", "Copy").on_click(cx.listener(|this, _, _, cx| this.copy(cx)))),
            Some(block) => menu
                .child(
                    action("pdf-note", "Go to Note").on_click(cx.listener(move |this, _, window, cx| this.go_to_note(block, window, cx))),
                )
                .child(
                    action("pdf-delete", "Delete")
                        .text_color(palette.danger)
                        .on_click(cx.listener(move |this, _, _, cx| this.delete(block, cx))),
                ),
        };
        // The Menu Is Kept Inside the Window, so It Shows Whole Near the Pane's Right Edge.
        let origin = self.surface.get().origin;
        let position = point(origin.x + at.x, origin.y + at.y + px(10.));
        Some(deferred(anchored().position(position).snap_to_window_with_margin(px(8.)).child(menu)).into_any_element())
    }

    fn render_pages(&self, palette: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let surface = self.surface.clone();
        let info = self.info().cloned();
        let zoom = self.zoom;
        let scroll = self.scroll;
        let drawings = self.drawings.clone();
        let texts = self.texts.clone();
        let selection = self.selected().map(|(page, range, text)| (page, text.quads(range).into_iter().map(corners).collect::<Vec<_>>()));
        let highlights: Vec<(usize, Vec<[f32; 8]>, Color)> =
            self.highlights.iter().map(|shown| (shown.anchor.page, shown.anchor.quads.clone(), shown.color)).collect();
        let matches: Vec<(usize, Vec<[f32; 8]>, bool)> = self
            .find
            .matches
            .iter()
            .enumerate()
            .filter_map(|(index, found)| {
                let text = texts.get(&found.page)?;
                Some((found.page, text.quads(found.glyphs.clone()).into_iter().map(corners).collect(), Some(index) == self.find.current))
            })
            .collect();
        let flash = self.flash.clone();
        let tops = info.as_ref().map(|info| self.tops(info)).unwrap_or_default();
        let extent = info.as_ref().map(|info| self.extent(info)).unwrap_or((0., 0.));
        let visible = self.visible();
        let selecting = texts.keys().copied().collect::<HashSet<_>>();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, cx| {
                let previous = surface.replace(bounds);
                if previous.size != bounds.size {
                    // The First Paint, or a Resize: the Fit and the Pages Wanted Follow the New Size.
                    let view = view.clone();
                    cx.defer(move |cx| {
                        view.update(cx, |this, cx| {
                            match this.fit {
                                true => this.fit_width(cx),
                                false => this.clamp_scroll(),
                            }
                            cx.notify();
                        })
                        .ok();
                    });
                }
                let Some(info) = &info else { return };
                let column = extent.0.max(bounds.size.width.as_f32());
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    for page in visible.clone() {
                        let size = info.pages[page];
                        let (width, height) = (size.width * zoom, size.height * zoom);
                        let left = ((column - width) / 2.).max(PAD);
                        let corner = point(bounds.origin.x + px(left - scroll.0), bounds.origin.y + px(tops[page] - scroll.1));
                        let rect = Bounds::new(corner, gpui_kit::size(px(width), px(height)));
                        window.paint_quad(fill(rect, gpui_kit::white()).border_color(palette.rule));
                        if let Some(drawings) = drawings.get(&page) {
                            for drawn in drawings.whole.iter().chain(drawings.part.iter()) {
                                let at = zoom / drawn.scale;
                                let area = Bounds::new(
                                    point(corner.x + px(drawn.area.x as f32 * at), corner.y + px(drawn.area.y as f32 * at)),
                                    gpui_kit::size(px(drawn.area.width as f32 * at), px(drawn.area.height as f32 * at)),
                                );
                                window.paint_image(bounds, area, Corners::default(), drawn.image.clone(), 0, false).ok();
                            }
                        }
                        let paint = |window: &mut Window, quads: &[[f32; 8]], color: Hsla| {
                            for quad in quads {
                                let (x0, y0, x1, y1) = extent_of(*quad);
                                if upright(*quad) {
                                    let shape = Bounds::new(
                                        point(corner.x + px(x0 * zoom), corner.y + px(y0 * zoom)),
                                        gpui_kit::size(px((x1 - x0) * zoom), px((y1 - y0) * zoom)),
                                    );
                                    window.paint_quad(fill(shape, color));
                                    continue;
                                }
                                // Turned or Slanted Text Is Painted as Its Own Four Corners.
                                let at = |index: usize| point(corner.x + px(quad[index] * zoom), corner.y + px(quad[index + 1] * zoom));
                                let mut path = PathBuilder::fill();
                                path.move_to(at(0));
                                for index in [2, 4, 6] {
                                    path.line_to(at(index));
                                }
                                path.close();
                                if let Ok(path) = path.build() {
                                    window.paint_path(path, color);
                                }
                            }
                        };
                        for (on, quads, color) in &highlights {
                            if *on == page {
                                paint(window, quads, swatch(*color).opacity(0.38));
                            }
                        }
                        for (on, quads, current) in &matches {
                            if *on == page {
                                paint(window, quads, palette.accent.opacity(if *current { 0.55 } else { 0.25 }));
                            }
                        }
                        if let Some((on, quads)) = &selection
                            && *on == page
                        {
                            paint(window, quads, palette.link.opacity(0.3));
                        }
                        if let Some((on, quads)) = &flash
                            && *on == page
                        {
                            paint(window, quads, palette.accent.opacity(0.35));
                        }
                    }
                    // The Scroll Bar.
                    let view_height = bounds.size.height.as_f32();
                    if extent.1 > view_height {
                        let (top, length) = thumb(scroll.1, extent.1, view_height);
                        let bar = Bounds::new(
                            point(bounds.origin.x + bounds.size.width - px(BAR + 2.), bounds.origin.y + px(top)),
                            gpui_kit::size(px(BAR), px(length)),
                        );
                        window.paint_quad(fill(bar, palette.faint.opacity(0.6)).corner_radii(px(BAR / 2.)));
                    }
                });
                let over_text = window.mouse_position();
                let (x, y) = ((over_text.x - bounds.origin.x).as_f32() + scroll.0, (over_text.y - bounds.origin.y).as_f32() + scroll.1);
                let on_text = tops.iter().rposition(|top| *top <= y).is_some_and(|page| {
                    let size = info.pages[page];
                    let left = ((column - size.width * zoom) / 2.).max(PAD);
                    selecting.contains(&page) && x >= left && x <= left + size.width * zoom && y <= tops[page] + size.height * zoom
                });
                window.set_cursor_style(if on_text { CursorStyle::IBeam } else { CursorStyle::Arrow }, &hitbox);
            },
        )
        .size_full()
    }
}

impl Render for PdfView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::get(cx);
        if (window.scale_factor() - self.scale_factor).abs() > f32::EPSILON {
            self.scale_factor = window.scale_factor();
        }
        if std::mem::take(&mut self.highlights_stale) {
            self.refresh_highlights(cx);
        }
        for image in self.retired.drain(..) {
            window.drop_image(image).ok();
        }
        let scale = bucket(self.zoom * self.scale_factor);
        if scale != self.asked_scale {
            self.asked_scale = scale;
            self.restart_drawing();
        }
        if self.document.is_some()
            && self.surface.get().size.height > px(0.)
            && let Some((page, fraction)) = self.pending_place.take()
        {
            self.restore(page, fraction, cx);
        }
        if let Some((page, quads)) = self.pending_reveal.clone()
            && self.document.is_some()
            && self.surface.get().size.height > px(0.)
        {
            self.pending_reveal = None;
            self.show_quads(page, quads, cx);
        }
        self.request(cx);
        self.sync_page_input(window, cx);
        let body = match (&self.problem, &self.document) {
            (Some(problem), _) => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .text_size(ui(13.))
                .text_color(palette.danger)
                .child(problem.clone())
                .into_any_element(),
            (None, None) => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(ui(13.))
                .text_color(palette.muted)
                .child("Opening…")
                .into_any_element(),
            (None, Some(_)) => h_stack()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .when(self.contents, |row| row.child(self.render_contents(palette, cx)))
                .child(
                    div()
                        .id("pdf-pages")
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .bg(palette.plate)
                        .child(self.render_pages(palette, cx))
                        .children(self.render_menu(palette, cx)),
                )
                .into_any_element(),
        };
        v_stack()
            .id("pdf-view")
            .key_context("PdfView")
            .track_focus(&self.focus)
            .size_full()
            .bg(palette.ground)
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(|this, _: &IncreaseTextSize, _, cx| this.step_zoom(STEP, cx)))
            .on_action(cx.listener(|this, _: &DecreaseTextSize, _, cx| this.step_zoom(1. / STEP, cx)))
            .on_action(cx.listener(|this, _: &ResetTextSize, _, cx| this.fit_width(cx)))
            .on_action(cx.listener(|this, _: &crate::find::Find, window, cx| this.open_find(window, cx)))
            .on_action(cx.listener(|this, _: &crate::find::FindNext, window, cx| this.step_find(true, window, cx)))
            .on_action(cx.listener(|this, _: &crate::find::FindPrevious, window, cx| this.step_find(false, window, cx)))
            .on_action(cx.listener(|this, _: &crate::app::StopEditing, window, cx| this.escape(window, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll))
            .child(self.render_toolbar(palette, cx))
            .child(body)
    }
}

/// The viewer's place in the window: the pane, its width while dragged, and where each PDF was left.
#[derive(Default)]
pub struct PdfPane {
    pub view: Option<Entity<PdfView>>,
    /// The open book, when the pane shows one; only one of it and `view` is open at a time.
    pub epub: Option<Entity<crate::epub_view::EpubView>>,
    /// Where each book was left this session, by file hash: its chapter and offset.
    pub epub_places: HashMap<String, (usize, usize)>,
    pub width: Option<f32>,
    pub resizing: Option<(Pixels, f32)>,
    pub places: HashMap<String, (usize, f32)>,
}

impl Outliner {
    /// Opens the PDF of the file block `block` in the viewer beside the outline, at the place it
    /// was left, or shows it when it is already open.
    pub(crate) fn open_pdf(&mut self, block: NodeId, file: File, window: &mut Window, cx: &mut Context<Self>) -> Entity<PdfView> {
        if let Some(view) = self.pdf.view.clone().filter(|view| view.read(cx).block() == block && view.read(cx).file().hash == file.hash) {
            let focus = view.read(cx).focus_handle().clone();
            window.focus(&focus, cx);
            return view;
        }
        self.close_pdf(cx);
        self.close_epub(cx);
        let blobs = self.workspace.blob_store();
        let place = self.pdf.places.get(&file.hash).copied();
        let outliner = cx.entity().downgrade();
        let view = cx.new(|cx| {
            let mut view = PdfView::new(outliner, block, file, blobs, window, cx);
            if let Some((page, fraction)) = place {
                view.pending_place(page, fraction);
            }
            view
        });
        let focus = view.read(cx).focus_handle().clone();
        window.focus(&focus, cx);
        self.pdf.view = Some(view.clone());
        cx.notify();
        view
    }

    /// Closes the viewer from inside it: `place` is where its PDF, `hash`, was left.
    pub(crate) fn forget_pdf(&mut self, hash: String, place: Option<(usize, f32)>, cx: &mut Context<Self>) {
        self.pdf.view = None;
        if let Some(place) = place {
            self.pdf.places.insert(hash, place);
        }
        cx.notify();
    }

    /// Closes the viewer, remembering where its PDF was left for this session.
    pub(crate) fn close_pdf(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = self.pdf.view.take() {
            let view = view.read(cx);
            if let Some(place) = view.position() {
                self.pdf.places.insert(view.file().hash.clone(), place);
            }
            cx.notify();
        }
    }

    /// Opens the PDF a highlight block marks and shows the highlight in it.
    pub(crate) fn open_highlight(&mut self, highlight: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let found = self.workspace.read(|graph| {
            let (anchor, _, source) = graph.node(highlight).and_then(highlight::of)?;
            // The File May Have Moved to Another Block Since, With the Text It Stands In.
            let source = file_block::holder(graph, anchor.hash.trim_start_matches("sha256:"), source).unwrap_or(source);
            let files = graph.node(source).map(file_block::files)?;
            let marked = files.iter().find(|file| same_file(&anchor.hash, &file.hash));
            let file = marked.or_else(|| files.iter().find(|file| readable(file))).cloned()?;
            Some((anchor, source, file))
        });
        let Some((anchor, source, file)) = found else {
            self.inform("The file this highlight marks is no longer in the graph.");
            return cx.notify();
        };
        let same = same_file(&anchor.hash, &file.hash);
        if anchor.format == highlight::Format::Epub {
            let view = self.open_epub(source, file, window, cx);
            match same {
                true => view.update(cx, |view, cx| view.reveal(&anchor, cx)),
                false => {
                    self.inform("The book has changed since this highlight was made, so its place is not shown.");
                    cx.notify();
                }
            }
            return;
        }
        let view = self.open_pdf(source, file, window, cx);
        match same {
            true => view.update(cx, |view, cx| view.reveal(&anchor, cx)),
            false => {
                self.inform("The PDF has changed since this highlight was made, so its place is not shown.");
                cx.notify();
            }
        }
    }

    /// Adds a highlight of `color` at `anchor` to the book page of the file block `block`.
    pub(crate) fn add_highlight(&mut self, block: NodeId, name: &str, anchor: Anchor, color: Color, cx: &mut Context<Self>) {
        let holder = self.workspace.read(|graph| file_block::holder(graph, anchor.hash.trim_start_matches("sha256:"), block));
        let Some(block) = holder else {
            self.inform("The file has changed since it was opened; open it again to highlight it.");
            return cx.notify();
        };
        let made = self.workspace.read(|graph| highlight::add(graph, block, name, anchor, color));
        if let Some((edit, _)) = self.report(made.map_err(Into::into)) {
            let applied = self.workspace.apply(edit);
            self.report(applied);
        }
        cx.notify();
    }

    pub(crate) fn recolor_highlight(&mut self, block: NodeId, color: Color, cx: &mut Context<Self>) {
        let made = self.workspace.read(|graph| highlight::recolor(graph, block, color));
        if let Some(edit) = self.report(made.map_err(Into::into)) {
            let applied = self.workspace.apply(edit);
            self.report(applied);
        }
        cx.notify();
    }

    pub(crate) fn delete_highlight(&mut self, block: NodeId, cx: &mut Context<Self>) {
        let applied = self.workspace.apply(kastalia_domain::DeleteBlock { block });
        self.report(applied);
        cx.notify();
    }

    /// Shows `block` on its page, selected.
    pub(crate) fn go_to_block(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.workspace.read(|graph| graph.page_of(block)) else { return };
        self.navigate(crate::app::Route::Page(page), window, cx);
        self.reveal(block, cx);
        self.select(block, window, cx);
    }

    /// Opens a file block's PDF or book in the reader beside the outline.
    pub(crate) fn open_reader(&mut self, block: NodeId, file: File, window: &mut Window, cx: &mut Context<Self>) {
        match crate::epub_view::is_epub(&file) {
            true => drop(self.open_epub(block, file, window, cx)),
            false => drop(self.open_pdf(block, file, window, cx)),
        }
    }

    /// The reader pane beside the main column with the handle that resizes it, when a PDF or a
    /// book is open.
    pub(crate) fn render_pdf_pane(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = match (self.pdf.view.clone(), self.pdf.epub.clone()) {
            (Some(view), _) => view.into_any_element(),
            (None, Some(view)) => view.into_any_element(),
            (None, None) => return None,
        };
        let palette = self.palette;
        let total = window.viewport_size().width.as_f32();
        let width = self.pdf.width.unwrap_or(total * 0.45).clamp(320., (total - 360.).max(320.));
        let handle = div()
            .id("pdf-resize")
            .w(px(5.))
            .h_full()
            .flex_none()
            .cursor(CursorStyle::ResizeLeftRight)
            .border_l_1()
            .border_color(palette.rule)
            .hover(|handle| handle.bg(palette.rule))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.pdf.resizing = Some((event.position.x, width));
                    cx.stop_propagation();
                }),
            );
        Some(h_stack().h_full().flex_none().child(handle).child(div().w(px(width)).h_full().child(view)).into_any_element())
    }

    /// Follows a drag of the viewer's handle; true while one is in progress.
    pub(crate) fn resize_pdf(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some((from, width)) = self.pdf.resizing else { return false };
        if event.pressed_button != Some(MouseButton::Left) {
            self.pdf.resizing = None;
            return false;
        }
        self.pdf.width = Some(width - (event.position.x - from).as_f32());
        cx.notify();
        true
    }
}

impl Focusable for PdfView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/* === Public Functions === */

/// Whether a highlight's file hash names the file `hash`; either may carry a `sha256:` prefix.
fn same_file(anchor: &str, hash: &str) -> bool {
    anchor.trim_start_matches("sha256:") == hash.trim_start_matches("sha256:")
}

/// Whether `file` opens in the reader beside the outline, as a PDF or a book.
pub fn readable(file: &File) -> bool {
    is_pdf(file) || crate::epub_view::is_epub(file)
}

/// Whether `file` opens in the PDF viewer.
pub fn is_pdf(file: &File) -> bool {
    file.media_type() == "application/pdf" || file.name.to_ascii_lowercase().ends_with(".pdf")
}

/// The colour a highlight of `color` is painted and listed in.
pub fn swatch(color: Color) -> Hsla {
    let rgb = match color {
        Color::Yellow => 0xfacc15,
        Color::Green => 0x4ade80,
        Color::Blue => 0x60a5fa,
        Color::Pink => 0xf472b6,
        Color::Purple => 0xc084fc,
    };
    gpui_kit::rgb(rgb).into()
}

/* === Private Functions === */

/// The message for a document that does not open.
fn problem(error: &kastalia_pdf::Error) -> String {
    match error {
        kastalia_pdf::Error::Encrypted => "This PDF is protected by a password, which Kastalia cannot open yet. Open it externally.".into(),
        kastalia_pdf::Error::Invalid => "This file does not read as a PDF. Open it externally to check it.".into(),
        other => format!("This PDF cannot be shown: {other}."),
    }
}

/// The drawing scale for `scale` device pixels per point: the next of a few steps per doubling, so
/// small zoom changes reuse drawings.
fn bucket(scale: f32) -> f32 {
    let steps = 4.;
    (2_f32.powf((scale.max(0.05).log2() * steps).ceil() / steps) * 1000.).round() / 1000.
}

fn whole(width: f32, height: f32, scale: f32) -> Area {
    Area {
        x: 0,
        y: 0,
        width: (width * scale).ceil().max(1.) as u32,
        height: (height * scale).ceil().max(1.) as u32,
    }
}

/// The device pixels of the page between two points (in points), at `scale`, inside the page.
fn clip_area(from: (f32, f32), to: (f32, f32), width: f32, height: f32, scale: f32) -> Area {
    let x0 = from.0.clamp(0., width) * scale;
    let y0 = from.1.clamp(0., height) * scale;
    let x1 = to.0.clamp(0., width) * scale;
    let y1 = to.1.clamp(0., height) * scale;
    Area {
        x: x0.floor() as u32,
        y: y0.floor() as u32,
        width: (x1.ceil() - x0.floor()).max(0.) as u32,
        height: (y1.ceil() - y0.floor()).max(0.) as u32,
    }
}

fn covers(outer: Area, inner: Area) -> bool {
    inner.width == 0
        || inner.height == 0
        || (outer.x <= inner.x
            && outer.y <= inner.y
            && outer.x + outer.width >= inner.x + inner.width
            && outer.y + outer.height >= inner.y + inner.height)
}

/// The scroll bar thumb's top and length for a column `height` tall seen `view` at a time.
fn thumb(scroll: f32, height: f32, view: f32) -> (f32, f32) {
    let view = view.max(0.);
    let length = (view * view / height.max(1.)).clamp(24_f32.min(view), view);
    let travel = (view - length).max(0.);
    let top = scroll / (height - view).max(1.) * travel;
    (top, length)
}

fn ends(range: Range<usize>) -> (usize, usize) {
    (range.start, range.end.saturating_sub(1).max(range.start))
}

fn corners(quad: Quad) -> [f32; 8] {
    let [a, b, c, d] = quad.0;
    [a.x, a.y, b.x, b.y, c.x, c.y, d.x, d.y]
}

/// The bounds of a quad: left, top, right, bottom.
fn extent_of(quad: [f32; 8]) -> (f32, f32, f32, f32) {
    let xs = [quad[0], quad[2], quad[4], quad[6]];
    let ys = [quad[1], quad[3], quad[5], quad[7]];
    (
        xs.iter().copied().fold(f32::MAX, f32::min),
        ys.iter().copied().fold(f32::MAX, f32::min),
        xs.iter().copied().fold(f32::MIN, f32::max),
        ys.iter().copied().fold(f32::MIN, f32::max),
    )
}

/// Whether `quad` lies along the page's axes, so its extent is the quad itself.
fn upright(quad: [f32; 8]) -> bool {
    let (x0, y0, x1, y1) = extent_of(quad);
    (0..4).all(|corner| {
        let (x, y) = (quad[corner * 2], quad[corner * 2 + 1]);
        ((x - x0).abs() < 0.01 || (x - x1).abs() < 0.01) && ((y - y0).abs() < 0.01 || (y - y1).abs() < 0.01)
    })
}

/// Whether `at` lies in the convex `quad`: on the same side of each of its edges.
fn contains(quad: [f32; 8], at: PdfPoint) -> bool {
    let side = |index: usize| {
        let (ax, ay) = (quad[index * 2], quad[index * 2 + 1]);
        let (bx, by) = (quad[(index + 1) % 4 * 2], quad[(index + 1) % 4 * 2 + 1]);
        (bx - ax) * (at.y - ay) - (by - ay) * (at.x - ax)
    };
    let sides = [side(0), side(1), side(2), side(3)];
    sides.iter().all(|side| *side >= -0.01) || sides.iter().all(|side| *side <= 0.01)
}

fn title_case(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// `raster` as an image GPUI can paint.
fn image(raster: Raster) -> Option<Arc<RenderImage>> {
    let buffer = RgbaImage::from_raw(raster.width, raster.height, raster.pixels)?;
    Some(Arc::new(RenderImage::new([Frame::new(buffer)])))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn turned_quads_are_hit_inside_their_corners_only() {
        let upright_quad = [0., 0., 10., 0., 10., 5., 0., 5.];
        assert!(upright(upright_quad));
        assert!(contains(upright_quad, PdfPoint { x: 5., y: 2. }));
        // A Diamond: Its Box's Corners Are Outside It.
        let diamond = [5., 0., 10., 5., 5., 10., 0., 5.];
        assert!(!upright(diamond));
        assert!(contains(diamond, PdfPoint { x: 5., y: 5. }));
        assert!(!contains(diamond, PdfPoint { x: 1., y: 1. }));
    }

    #[::core::prelude::v1::test]
    fn a_short_pane_keeps_a_thumb() {
        let (top, length) = thumb(0., 1000., 10.);
        assert_eq!((top, length), (0., 10.));
        assert_eq!(thumb(0., 1000., 0.), (0., 0.));
    }

    #[::core::prelude::v1::test]
    fn drawing_scales_come_in_steps() {
        assert_eq!(bucket(1.), 1.);
        assert_eq!(bucket(2.), 2.);
        assert!(bucket(1.1) >= 1.1 && bucket(1.1) <= 1.19);
        assert_eq!(bucket(1.1), bucket(1.15), "close zooms share a drawing");
    }

    #[::core::prelude::v1::test]
    fn areas_stay_on_the_page() {
        let area = clip_area((-10., -10.), (50., 2000.), 100., 200., 2.);
        assert_eq!((area.x, area.y, area.width, area.height), (0, 0, 100, 400));
        let inner = clip_area((10., 10.), (20., 20.), 100., 200., 2.);
        assert!(covers(area, inner));
        assert!(!covers(inner, area));
    }

    #[::core::prelude::v1::test]
    fn the_thumb_tracks_the_scroll() {
        let (top, length) = thumb(0., 1000., 100.);
        assert_eq!((top, length), (0., 24.));
        let (top, _) = thumb(900., 1000., 100.);
        assert!((top - 76.).abs() < 0.01);
    }
}
