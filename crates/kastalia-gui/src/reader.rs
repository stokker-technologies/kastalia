/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! What the PDF viewer and the EPUB reader share: the pane beside the outline they open in, the
//! toolbar with its find row, the contents list, the menu over a selection or a highlight, and the
//! highlights themselves. A [`ReaderView`] adds how its kind of document is laid out, selected,
//! searched and moved through.

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::rc::Rc;

// Third Party Imports
use gpui_kit::component::Sizable;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::components::{ToolButton, h_stack, reader_find, reader_toolbar, v_stack};
use crate::epub_view::EpubView;
use crate::pdf_view::PdfView;
use crate::theme::{Palette, ui};
use kastalia_domain::highlight::{self, Anchor, Color};
use kastalia_domain::{File, NodeId, file_block};

/* === Constants === */

/// Characters of context kept on either side of a highlight's quote.
pub const CONTEXT: usize = 48;

/// What a reader says about a file this device does not hold.
pub const MISSING: &str = "This file is not on this device yet.";

const CONTENTS_WIDTH: f32 = 240.;

/* === Type Aliases === */

/// A place in a document: its page or chapter, and how far into it, as a fraction of the page or
/// as characters of the chapter.
pub type Place = (usize, f64);

/* === Structs === */

/// The state every reader has, whatever it shows. `M` is a match of its search.
pub struct Reader<M> {
    pub outliner: WeakEntity<Outliner>,
    pub focus: FocusHandle,
    /// The file block the document stands in.
    pub block: NodeId,
    pub file: File,
    pub problem: Option<String>,
    pub highlights: Vec<Shown>,
    /// True until the first render reads the highlights; the outliner is busy while it makes the view.
    pub highlights_stale: bool,
    pub menu: Option<Menu>,
    pub find: Find<M>,
    contents: bool,
    _subscriptions: Vec<Subscription>,
}

/// A highlight the reader shows.
#[derive(Clone)]
pub struct Shown {
    pub block: NodeId,
    pub anchor: Anchor,
    pub color: Color,
}

/// The find row's state.
pub struct Find<M> {
    open: bool,
    input: Entity<InputState>,
    query: String,
    pub matches: Vec<M>,
    pub current: Option<usize>,
    searching: bool,
    /// Counts searches, so a search that finishes after a newer one or a clear is dropped.
    pub generation: u64,
}

/// A row of the contents list; one without a place only groups the rows under it.
pub struct Entry {
    pub label: String,
    pub depth: usize,
    pub place: Option<Place>,
}

/// The readers' place in the window: the open document, the pane's width while dragged, and where
/// each document was left this session, by file hash.
#[derive(Default)]
pub struct ReaderPane {
    pub open: Option<Open>,
    pub resizing: Option<(Pixels, f32)>,
    width: Option<f32>,
    places: HashMap<String, Place>,
}

/// The document the pane shows.
pub struct Open {
    block: NodeId,
    hash: String,
    focus: FocusHandle,
    view: Rc<dyn Document>,
}

/* === Enums === */

/// The floating menu over a document, at a point of the window.
#[derive(Clone, Copy)]
pub enum Menu {
    Selection(Point<Pixels>),
    Highlight(NodeId, Point<Pixels>),
}

/* === Traits === */

/// A view that reads one kind of document.
pub trait ReaderView: Render {
    type Match: Send + 'static;

    /// The most matches a search returns.
    const MATCHES: usize;

    /// Shown for a document whose contents list is empty.
    const NO_CONTENTS: &'static str;

    fn reader(&self) -> &Reader<Self::Match>;

    fn reader_mut(&mut self) -> &mut Reader<Self::Match>;

    fn title(&self) -> String;

    fn contents(&self) -> Vec<Entry>;

    /// Where the document is; `None` until it is open.
    fn place(&self) -> Option<Place>;

    /// Goes to `place`, at once or when the document is open.
    fn go_to(&mut self, place: Place, cx: &mut Context<Self>);

    /// Shows the highlight `anchor` and flashes it until the next click.
    fn reveal(&mut self, anchor: &Anchor, cx: &mut Context<Self>);

    /// Whether a highlight of this file is among those the view paints now.
    fn paints(&self, _: &Anchor) -> bool {
        true
    }

    fn selected_text(&self) -> Option<String>;

    /// The selection as a new highlight's anchor.
    fn selected_anchor(&self) -> Option<Anchor>;

    /// Whether text is selected or a place is flashed.
    fn holds(&self) -> bool;

    /// Clears the selection and a flashed place.
    fn let_go(&mut self);

    /// Searches the document in the background; `None` until it is open.
    fn search(&self, query: String, cx: &mut Context<Self>) -> Option<Task<Vec<Self::Match>>>;

    /// Whether `found` is in or after the page or chapter in view.
    fn ahead(&self, found: &Self::Match) -> bool;

    fn show_match(&mut self, index: usize, cx: &mut Context<Self>);

    /// Changes when the user goes elsewhere, so a search that ends later leaves them there.
    fn moves(&self) -> u64 {
        0
    }

    /* --- Highlights --- */

    fn refresh_highlights(&mut self, cx: &mut Context<Self>) {
        let reader = self.reader();
        let Some(outliner) = reader.outliner.upgrade() else { return };
        let highlights = outliner.read(cx).workspace.read(|graph| highlight::highlights(graph, reader.block));
        let highlights = highlights
            .into_iter()
            .filter(|(_, anchor, _)| (anchor.hash.is_empty() || same_file(&anchor.hash, &reader.file.hash)) && self.paints(anchor))
            .map(|(block, anchor, color)| Shown { block, anchor, color })
            .collect();
        self.reader_mut().highlights = highlights;
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        self.reader_mut().menu = None;
        cx.notify();
    }

    /// Adds the selection as a highlight of `color` to the document's page.
    fn highlight(&mut self, color: Color, cx: &mut Context<Self>) {
        let Some(anchor) = self.selected_anchor() else { return };
        self.let_go();
        let (block, name) = (self.reader().block, self.reader().file.name.clone());
        self.change_highlights(cx, |outliner, cx| outliner.add_highlight(block, &name, anchor, color, cx));
    }

    /// Runs a menu's `change` in the outliner, then shows what came of it.
    fn change_highlights(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Outliner, &mut Context<Outliner>)) {
        self.reader_mut().menu = None;
        self.reader().outliner.update(cx, change).ok();
        self.refresh_highlights(cx);
        cx.notify();
    }

    /* --- Find --- */

    /// An edited query drops the search in flight and the matches of the old one.
    fn query_changed(&mut self, cx: &mut Context<Self>) {
        let find = &mut self.reader_mut().find;
        if find.input.read(cx).value().trim() != find.query {
            find.clear();
            cx.notify();
        }
    }

    /// Runs the find row's query, or steps to the next (or previous) match when it has not changed.
    fn find_next(&mut self, forward: bool, cx: &mut Context<Self>) {
        let find = &mut self.reader_mut().find;
        let query = find.input.read(cx).value().trim().to_owned();
        if query == find.query && !find.matches.is_empty() {
            let count = find.matches.len();
            let current = find.current.map_or(0, |at| if forward { (at + 1) % count } else { (at + count - 1) % count });
            find.current = Some(current);
            return self.show_match(current, cx);
        }
        find.clear();
        cx.notify();
        if query.is_empty() {
            return;
        }
        let Some(searching) = self.search(query.clone(), cx) else { return };
        let moves = self.moves();
        let find = &mut self.reader_mut().find;
        find.query = query;
        find.searching = true;
        let generation = find.generation;
        cx.spawn(async move |this, cx| {
            let found = searching.await;
            this.update(cx, |this, cx| {
                if this.reader().find.generation != generation {
                    return;
                }
                // The First Match From the Place in View On, Unless the User Has Gone Elsewhere Since.
                let first = found.iter().position(|each| this.ahead(each)).or((!found.is_empty()).then_some(0));
                let first = first.filter(|_| this.moves() == moves);
                let find = &mut this.reader_mut().find;
                find.searching = false;
                find.matches = found;
                find.current = first;
                match first {
                    Some(first) => this.show_match(first, cx),
                    None => cx.notify(),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Shows the find row with its text selected, ready to type over.
    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let find = &mut self.reader_mut().find;
        find.open = true;
        find.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reader = self.reader_mut();
        reader.find.open = false;
        reader.find.clear();
        reader.find.input.update(cx, |input, cx| input.set_value("", window, cx));
        window.focus(&reader.focus, cx);
        cx.notify();
    }

    /// Steps through the matches, or opens the find row first.
    fn step_find(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        match self.reader().find.open {
            true => self.find_next(forward, cx),
            false => self.open_find(window, cx),
        }
    }

    /// Escape closes the find row, from the row itself or once nothing is selected, and otherwise lets go
    /// of what is selected.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reader = self.reader();
        let resting = reader.menu.is_none() && !self.holds();
        if reader.find.open && (resting || reader.find.input.focus_handle(cx).is_focused(window)) {
            return self.close_find(window, cx);
        }
        match reader.focus.is_focused(window) {
            true => {
                self.reader_mut().menu = None;
                self.let_go();
            }
            false => window.focus(&reader.focus, cx),
        }
        cx.notify();
    }

    /// Answers the keys every reader shares; false for any other key.
    fn shared_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let secondary = event.keystroke.modifiers.secondary(cx);
        match event.keystroke.key.as_str() {
            "c" if secondary => self.copy(cx),
            "f" if secondary => self.open_find(window, cx),
            "escape" => self.escape(window, cx),
            _ => return false,
        }
        true
    }

    /* --- Rendering --- */

    /// The reader around `page`, the open document as the view draws it: the toolbar with the view's
    /// `controls` first, the contents list, and the message in the page's place without a document.
    fn frame(&self, controls: Vec<AnyElement>, page: Option<AnyElement>, palette: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let reader = self.reader();
        let message = |text: String, color: Hsla| {
            div().flex_1().flex().items_center().justify_center().p_4().text_size(ui(13.)).text_color(color).child(text).into_any_element()
        };
        let body = match (&reader.problem, page) {
            (Some(problem), _) => message(problem.clone(), palette.danger),
            (None, None) => message("Opening…".into(), palette.muted),
            (None, Some(page)) => h_stack()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .when(reader.contents, |row| row.child(self.render_contents(palette, cx)))
                .child(page)
                .children(self.render_menu(palette, cx))
                .into_any_element(),
        };
        v_stack()
            .id("reader")
            .key_context("Reader")
            .track_focus(&reader.focus)
            .size_full()
            .bg(palette.ground)
            .on_action(cx.listener(|this, _: &crate::find::Find, window, cx| this.open_find(window, cx)))
            .on_action(cx.listener(|this, _: &crate::find::FindNext, window, cx| this.step_find(true, window, cx)))
            .on_action(cx.listener(|this, _: &crate::find::FindPrevious, window, cx| this.step_find(false, window, cx)))
            .on_action(cx.listener(|this, _: &crate::app::StopEditing, window, cx| this.escape(window, cx)))
            .child(self.render_toolbar(controls, palette, cx))
            .child(body)
    }

    fn render_toolbar(&self, mut controls: Vec<AnyElement>, palette: Palette, cx: &mut Context<Self>) -> Div {
        let reader = self.reader();
        let find = &reader.find;
        let found = match (find.current, find.matches.len()) {
            _ if find.searching => Some("Finding…".to_owned()),
            (Some(at), count) => Some(format!("{} of {count}{}", at + 1, if count >= Self::MATCHES { "+" } else { "" })),
            (None, 0) if !find.query.is_empty() => Some("No matches".to_owned()),
            _ => None,
        };
        let title = Some(self.title()).filter(|title| !title.trim().is_empty()).unwrap_or_else(|| reader.file.name.clone());
        controls.extend([
            ToolButton::new("reader-find", "search")
                .tooltip("Find")
                .active(find.open)
                .on_click(cx.listener(|this, _, window, cx| match this.reader().find.open {
                    true => this.close_find(window, cx),
                    false => this.open_find(window, cx),
                }))
                .into_any_element(),
            ToolButton::new("reader-open", "external-link")
                .tooltip("Open Externally")
                .on_click(cx.listener(|this, _, _, cx| {
                    let file = this.reader().file.clone();
                    this.reader().outliner.update(cx, |outliner, cx| outliner.open_file(&file, cx)).ok();
                }))
                .into_any_element(),
            ToolButton::new("reader-close", "x")
                .tooltip("Close")
                .on_click(cx.listener(|this, _, _, cx| {
                    // The Outliner Must Not Read This View While It Is Being Updated.
                    let place = this.place();
                    this.reader().outliner.update(cx, |outliner, cx| outliner.leave_reader(place, cx)).ok();
                }))
                .into_any_element(),
        ]);
        let contents = ToolButton::new("reader-contents", "list-tree").tooltip("Contents").active(reader.contents).on_click(cx.listener(
            |this, _, _, cx| {
                this.reader_mut().contents ^= true;
                cx.notify();
            },
        ));
        v_stack().w_full().border_b_1().border_color(palette.rule).child(reader_toolbar(contents, title, controls)).when(find.open, |bar| {
            let steps = [
                ToolButton::new("reader-find-previous", "chevron-up")
                    .tooltip("Previous Match")
                    .enabled(!find.matches.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.find_next(false, cx))),
                ToolButton::new("reader-find-next", "chevron-down")
                    .tooltip("Next Match")
                    .on_click(cx.listener(|this, _, _, cx| this.find_next(true, cx))),
                ToolButton::new("reader-find-close", "x")
                    .tooltip("Close")
                    .on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx))),
            ];
            bar.child(reader_find(Input::new(&find.input).small().into_any_element(), found, steps, &palette))
        })
    }

    fn render_contents(&self, palette: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let entries = self.contents();
        let empty = entries.is_empty();
        let rows = entries.into_iter().enumerate().map(|(index, Entry { label, depth, place })| {
            div()
                .id(("reader-contents-item", index))
                .pl(ui(8. + depth as f32 * 12.))
                .pr_2()
                .py_0p5()
                .text_size(ui(12.))
                .rounded_sm()
                .cursor_pointer()
                .hover(|row| row.bg(palette.plate))
                .text_color(if place.is_some() { palette.ink } else { palette.faint })
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(place) = place {
                        this.go_to(place, cx);
                    }
                }))
        });
        let rows: Vec<_> = rows.collect();
        div()
            .id("reader-contents-list")
            .w(ui(CONTENTS_WIDTH))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(palette.rule)
            .py_1()
            .when(empty, |list| list.child(div().p_2().text_size(ui(12.)).text_color(palette.muted).child(Self::NO_CONTENTS)))
            .children(rows)
    }

    fn render_menu(&self, palette: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let reader = self.reader();
        let (at, chosen) = match reader.menu? {
            Menu::Selection(at) => (at, None),
            Menu::Highlight(block, at) => (at, Some(block)),
        };
        let current = chosen.and_then(|block| reader.highlights.iter().find(|shown| shown.block == block)).map(|shown| shown.color);
        let swatches = Color::ALL.map(|color| {
            let picked = current == Some(color);
            div()
                .id(SharedString::from(format!("reader-swatch-{}", color.as_str())))
                .size(ui(18.))
                .rounded_full()
                .cursor_pointer()
                .bg(swatch(color))
                .border_2()
                .border_color(if picked { palette.ink } else { transparent_black() })
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(title_case(color.as_str())).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| match chosen {
                    Some(block) => this.change_highlights(cx, |outliner, cx| outliner.recolor_highlight(block, color, cx)),
                    None => this.highlight(color, cx),
                }))
        });
        let action = |id: &'static str, label: &'static str| {
            div().id(id).px_2().py_0p5().rounded_sm().text_size(ui(12.)).cursor_pointer().hover(|item| item.bg(palette.plate)).child(label)
        };
        // The Menu Occludes the Document, so a Press on It Keeps the Selection It Acts On.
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
            None => menu.child(action("reader-copy", "Copy").on_click(cx.listener(|this, _, _, cx| this.copy(cx)))),
            Some(block) => menu
                .child(action("reader-note", "Go to Note").on_click(cx.listener(move |this, _, window, cx| {
                    this.change_highlights(cx, |outliner, cx| outliner.go_to_block(block, window, cx));
                })))
                .child(action("reader-delete", "Delete").text_color(palette.danger).on_click(cx.listener(move |this, _, _, cx| {
                    this.change_highlights(cx, |outliner, cx| outliner.delete_highlight(block, cx));
                }))),
        };
        // The Menu Is Kept Inside the Window, so It Shows Whole Near the Pane's Right Edge.
        let position = point(at.x, at.y + px(10.));
        Some(deferred(anchored().position(position).snap_to_window_with_margin(px(8.)).child(menu)).into_any_element())
    }
}

/// A reader of any kind, as the pane holds it.
trait Document {
    fn place(&self, cx: &App) -> Option<Place>;

    fn reveal(&self, anchor: &Anchor, cx: &mut App);

    fn element(&self) -> AnyElement;
}

/* === Implementations === */

impl<M: 'static> Reader<M> {
    /// The state of a reader for `file`, the file of the file block `block`, whose find field shows
    /// `placeholder`.
    pub fn new<V: ReaderView<Match = M>>(
        outliner: WeakEntity<Outliner>, block: NodeId, file: File, placeholder: &'static str, window: &mut Window, cx: &mut Context<V>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let mut subscriptions = vec![cx.subscribe_in(&input, window, |this: &mut V, _, event: &InputEvent, _, cx| match event {
            InputEvent::PressEnter { shift, .. } => this.find_next(!shift, cx),
            InputEvent::Change => this.query_changed(cx),
            _ => {}
        })];
        if let Some(outliner) = outliner.upgrade() {
            subscriptions.push(cx.observe(&outliner, |this: &mut V, _, cx| {
                this.refresh_highlights(cx);
                cx.notify();
            }));
        }
        Self {
            outliner,
            focus: cx.focus_handle(),
            block,
            file,
            problem: None,
            highlights: Vec::new(),
            highlights_stale: true,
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
            _subscriptions: subscriptions,
        }
    }
}

impl<M> Find<M> {
    /// Drops the search in flight and its matches.
    fn clear(&mut self) {
        self.generation += 1;
        self.searching = false;
        self.matches.clear();
        self.current = None;
        self.query.clear();
    }
}

impl<V: ReaderView> Document for Entity<V> {
    fn place(&self, cx: &App) -> Option<Place> {
        self.read(cx).place()
    }

    fn reveal(&self, anchor: &Anchor, cx: &mut App) {
        self.update(cx, |view, cx| view.reveal(anchor, cx));
    }

    fn element(&self) -> AnyElement {
        self.clone().into_any_element()
    }
}

impl Outliner {
    /// Opens a file block's PDF or book in the reader beside the outline, at the place it was left,
    /// or shows it when it is already open.
    pub(crate) fn open_reader(&mut self, block: NodeId, file: File, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = self.reading.open.as_ref().filter(|open| open.block == block && open.hash == file.hash) {
            return window.focus(&open.focus, cx);
        }
        let place = self.reading.open.as_ref().and_then(|open| open.view.place(cx));
        self.leave_reader(place, cx);
        let blobs = self.workspace.blob_store();
        let (outliner, hash) = (cx.entity().downgrade(), file.hash.clone());
        let place = self.reading.places.get(&hash).copied();
        let (view, focus) = match is_epub(&file) {
            true => opened(cx.new(|cx| EpubView::new(outliner, block, file, blobs, window, cx)), place, cx),
            false => opened(cx.new(|cx| PdfView::new(outliner, block, file, blobs, window, cx)), place, cx),
        };
        window.focus(&focus, cx);
        self.reading.open = Some(Open { block, hash, focus, view });
        cx.notify();
    }

    /// Closes the reader, whose document is at `place`, where it opens again this session.
    pub(crate) fn leave_reader(&mut self, place: Option<Place>, cx: &mut Context<Self>) {
        let Some(open) = self.reading.open.take() else { return };
        if let Some(place) = place {
            self.reading.places.insert(open.hash, place);
        }
        cx.notify();
    }

    /// Whether the open reader holds the focus.
    pub(crate) fn reader_focused(&self, window: &Window, cx: &App) -> bool {
        self.reading.open.as_ref().is_some_and(|open| open.focus.contains_focused(window, cx))
    }

    /// Opens the document a highlight block marks and shows the highlight in it.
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
        self.open_reader(source, file, window, cx);
        match self.reading.open.as_ref().map(|open| open.view.clone()).filter(|_| same) {
            Some(view) => view.reveal(&anchor, cx),
            None => self.inform("The file has changed since this highlight was made, so its place is not shown."),
        }
        cx.notify();
    }

    /// Adds a highlight of `color` at `anchor` to the page of the file block `block`'s document.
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

    fn recolor_highlight(&mut self, block: NodeId, color: Color, cx: &mut Context<Self>) {
        let made = self.workspace.read(|graph| highlight::recolor(graph, block, color));
        if let Some(edit) = self.report(made.map_err(Into::into)) {
            let applied = self.workspace.apply(edit);
            self.report(applied);
        }
        cx.notify();
    }

    fn delete_highlight(&mut self, block: NodeId, cx: &mut Context<Self>) {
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

    /// The reader pane beside the main column with the handle that resizes it, when a document is open.
    pub(crate) fn render_reader_pane(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = self.reading.open.as_ref()?.view.element();
        let palette = self.palette;
        let total = window.viewport_size().width.as_f32();
        let width = self.reading.width.unwrap_or(total * 0.45).clamp(320., (total - 360.).max(320.));
        let handle = div()
            .id("reader-resize")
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
                    this.reading.resizing = Some((event.position.x, width));
                    cx.stop_propagation();
                }),
            );
        Some(h_stack().h_full().flex_none().child(handle).child(div().w(px(width)).h_full().child(view)).into_any_element())
    }

    /// Follows a drag of the pane's handle.
    pub(crate) fn resize_reader(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some((from, width)) = self.reading.resizing else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.reading.resizing = None;
            return;
        }
        self.reading.width = Some(width - (event.position.x - from).as_f32());
        cx.notify();
    }
}

/* === Public Functions === */

/// Whether `file` opens in the reader beside the outline, as a PDF or a book.
pub fn readable(file: &File) -> bool {
    is_epub(file) || file.media_type() == "application/pdf" || file.name.to_ascii_lowercase().ends_with(".pdf")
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

/// The rows of a contents tree in reading order. `row` gives an item's label, place and children.
pub fn entries<T>(items: &[T], row: impl Fn(&T) -> (String, Option<Place>, &[T])) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut stack: Vec<(&T, usize)> = items.iter().rev().map(|item| (item, 0)).collect();
    while let Some((item, depth)) = stack.pop() {
        let (label, place, children) = row(item);
        entries.push(Entry { label, depth, place });
        stack.extend(children.iter().rev().map(|child| (child, depth + 1)));
    }
    entries
}

/* === Private Functions === */

/// `view` as the pane holds it, taken to `place`, with its focus.
fn opened<V: ReaderView>(view: Entity<V>, place: Option<Place>, cx: &mut App) -> (Rc<dyn Document>, FocusHandle) {
    let focus = view.update(cx, |view, cx| {
        if let Some(place) = place {
            view.go_to(place, cx);
        }
        view.reader().focus.clone()
    });
    (Rc::new(view), focus)
}

fn is_epub(file: &File) -> bool {
    file.media_type() == "application/epub+zip" || file.name.to_ascii_lowercase().ends_with(".epub")
}

/// Whether a highlight's file hash names the file `hash`; either may carry a `sha256:` prefix.
fn same_file(anchor: &str, hash: &str) -> bool {
    anchor.trim_start_matches("sha256:") == hash.trim_start_matches("sha256:")
}

fn title_case(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn contents_are_listed_in_reading_order() {
        struct Item(&'static str, Vec<Item>);
        let items = [Item("One", vec![Item("One A", vec![]), Item("One B", vec![])]), Item("Two", vec![])];
        let rows = entries(&items, |item| (item.0.into(), None, item.1.as_slice()));
        let rows: Vec<_> = rows.iter().map(|row| (row.label.as_str(), row.depth)).collect();
        assert_eq!(rows, [("One", 0), ("One A", 1), ("One B", 1), ("Two", 0)]);
    }
}
