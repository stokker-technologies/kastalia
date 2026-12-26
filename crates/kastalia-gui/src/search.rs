/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The search palette: Ctrl+K opens a box over the window that finds pages by title and blocks by
// their text as it is typed, with a row to create the page when no title matches. Up and Down pick,
// Enter opens, Shift+Enter opens in the right sidebar and Escape closes. A block opens on its page
// with the caret on the matched word. Results come from the graph's index, so a search costs a pass
// over indexed text, not a parse of every block.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Caret, Outliner};
use crate::components::{h_stack, icon, v_stack};
use crate::theme::{mono_family, ui};
use kastalia_domain::markup::{normalize, plain};
use kastalia_domain::{Kind, NodeId};

/* === Constants === */

/// Key context of the palette, for its bindings.
pub const SEARCH: &str = "SearchPalette";

/// Bindings that override the search box's own, such as Up and Down picking a row.
pub const SEARCH_INPUT: &str = "SearchPalette > Input";

/// The most results the palette lists.
const LIMIT: usize = 50;

/// The palette's width.
const WIDTH: f32 = 620.;

/* === Macros === */

gpui_kit::actions!(kastalia, [SearchUp, SearchDown, CloseSearch]);

/* === Type Aliases === */

/* === Structs === */

/// The palette's state: whether it is open, its box and the rows the query found.
pub struct Search {
    pub open: bool,
    pub input: Entity<InputState>,
    pub rows: Vec<Row>,
    pub selected: usize,
    pub scroll: ScrollHandle,
}

/* === Enums === */

/// One row of the palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// Creates a page with this title, offered when no page has it.
    Create(String),

    /// A page whose title matched.
    Page(NodeId),

    /// A block whose text matched, on its page, with the caret's place.
    Block { block: NodeId, page: NodeId, caret: usize },
}

/* === Traits === */

/* === Implementations === */

impl Search {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            open: false,
            input: cx.new(|cx| InputState::new(window, cx).placeholder("Search Pages and Blocks, or Type a New Page Title")),
            rows: Vec::new(),
            selected: 0,
            scroll: ScrollHandle::new(),
        }
    }
}

impl Outliner {
    /// Opens the palette with an empty box, ready to type.
    pub(crate) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        self.search.open = true;
        self.search.input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.refresh_search(cx);
        cx.notify();
    }

    pub(crate) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.search.open {
            return;
        }
        self.search.open = false;
        self.search.rows.clear();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(crate) fn on_search(&mut self, _: &Entity<InputState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Change => {
                self.refresh_search(cx);
                cx.notify();
            }
            InputEvent::PressEnter { shift, .. } => self.pick_search(None, *shift, window, cx),
            _ => {}
        }
    }

    /// Finds the rows for the query in the box.
    pub(crate) fn refresh_search(&mut self, cx: &App) {
        let query = self.search.input.read(cx).value().trim().to_owned();
        self.search.rows = search_rows(&self.workspace, &query);
        self.search.selected = 0;
        self.search.scroll.scroll_to_item(0);
    }

    pub(crate) fn move_search(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.search.rows.len() as isize;
        if count > 0 {
            self.search.selected = (self.search.selected as isize + delta).rem_euclid(count) as usize;
            self.search.scroll.scroll_to_item(self.search.selected);
        }
        cx.notify();
    }

    /// Opens the picked row, or the one at `index`; `aside` opens its page in the right sidebar.
    pub(crate) fn pick_search(&mut self, index: Option<usize>, aside: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.search.rows.get(index.unwrap_or(self.search.selected)).cloned() else { return };
        self.close_search(window, cx);
        match row {
            Row::Create(title) => self.open_title(&title, aside, window, cx),
            Row::Page(page) if aside => self.open_aside(page, cx),
            Row::Page(page) => self.open(page, window, cx),
            Row::Block { page, .. } if aside => self.open_aside(page, cx),
            Row::Block { block, page, caret } => {
                self.open(page, window, cx);
                self.reveal(block, cx);
                self.edit(block, Caret::At(caret), window, cx);
            }
        }
    }

    /// The palette over the window, when open.
    pub(crate) fn render_search(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.search.open {
            return None;
        }
        let palette = self.palette;
        let rows: Vec<AnyElement> =
            self.search.rows.iter().enumerate().map(|(index, row)| self.render_search_row(index, row, cx)).collect();
        let empty = rows.is_empty();
        Some(
            div()
                .id("search-overlay")
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .pt(px(72.))
                .bg(palette.ink.opacity(0.18))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_search(window, cx)))
                .child(
                    v_stack()
                        .id("search-palette")
                        .key_context(SEARCH)
                        .on_action(cx.listener(|this, _: &SearchUp, _, cx| this.move_search(-1, cx)))
                        .on_action(cx.listener(|this, _: &SearchDown, _, cx| this.move_search(1, cx)))
                        .on_action(cx.listener(|this, _: &CloseSearch, window, cx| this.close_search(window, cx)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .w(ui(WIDTH))
                        .max_h(px(520.))
                        .h_auto()
                        .rounded_md()
                        .bg(palette.ground)
                        .border_1()
                        .border_color(palette.rule)
                        .shadow_lg()
                        .child(
                            h_stack()
                                .gap_2()
                                .px_3()
                                .py_2()
                                .border_b_1()
                                .border_color(palette.rule)
                                .child(icon("search", palette.muted, 16.))
                                .child(div().flex_1().child(Input::new(&self.search.input).appearance(false).text_size(ui(15.)))),
                        )
                        .child(
                            v_stack()
                                .id("search-rows")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .track_scroll(&self.search.scroll)
                                .p_1()
                                .children(rows)
                                .when(empty, |list| {
                                    list.child(div().px_2().py_3().text_size(ui(13.)).text_color(palette.faint).child("Type to Search"))
                                }),
                        )
                        .child(
                            div()
                                .px_3()
                                .py_1p5()
                                .border_t_1()
                                .border_color(palette.rule)
                                .text_size(ui(11.))
                                .text_color(palette.faint)
                                .child("↑↓ Move · Enter Open · Shift+Enter Open in Sidebar · Esc Close"),
                        ),
                ),
        )
    }

    fn render_search_row(&self, index: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let selected = index == self.search.selected;
        let (glyph, title, detail): (&str, String, Option<String>) = self.workspace.read(|graph| match row {
            Row::Create(title) => ("plus", format!("Create Page “{title}”"), None),
            Row::Page(page) => {
                let node = graph.node(*page);
                let journal = node.is_some_and(|node| node.journal.is_some());
                (if journal { "calendar" } else { "file-text" }, graph.display_title(*page), None)
            }
            Row::Block { block, page, .. } => {
                let text = graph.node(*block).map(|node| snippet(&plain(&node.content))).unwrap_or_default();
                ("text", text, graph.node(*page).is_some().then(|| graph.display_title(*page)))
            }
        });
        h_stack()
            .id(("search-row", index))
            .gap_2()
            .px_2()
            .py_1p5()
            .rounded(px(3.))
            .cursor_pointer()
            .when(selected, |row| row.bg(palette.plate))
            .hover(move |row| row.bg(palette.plate))
            .child(icon(glyph, palette.muted, 14.))
            .child(div().flex_1().min_w_0().truncate().text_size(ui(14.)).text_color(palette.ink).child(title))
            .children(detail.map(|detail| {
                div()
                    .max_w(ui(200.))
                    .flex_none()
                    .truncate()
                    .font_family(mono_family())
                    .text_size(ui(11.))
                    .text_color(palette.faint)
                    .child(detail)
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.pick_search(Some(index), event.modifiers.shift, window, cx);
                }),
            )
            .into_any_element()
    }
}

/* === Public Functions === */

/// The palette's rows for `query`: a Create row unless a page has that title, pages, then blocks.
pub fn search_rows(workspace: &kastalia_runtime::Workspace, query: &str) -> Vec<Row> {
    if query.is_empty() {
        return Vec::new();
    }
    let hits = workspace.read(|graph| workspace.index().search(graph, query, LIMIT));
    let exists = workspace.index().find_page(query).is_some();
    let mut rows: Vec<Row> = hits
        .into_iter()
        .map(|hit| match hit.kind {
            Kind::Page => Row::Page(hit.node),
            Kind::Block => Row::Block {
                block: hit.node,
                page: hit.page,
                caret: hit.at.map_or(0, |at| at.start),
            },
        })
        .collect();
    if !exists && !normalize(query).is_empty() {
        // The Create Row Leads When Nothing Matches a Title, and Follows the Pages Otherwise.
        let at = rows.iter().position(|row| matches!(row, Row::Block { .. })).unwrap_or(rows.len());
        rows.insert(at, Row::Create(query.to_owned()));
    }
    rows
}

/* === Private Functions === */

/// One line of a block's text for a result row.
fn snippet(text: &str) -> String {
    let line = text.lines().find(|line| !line.trim().is_empty()).unwrap_or_default().trim();
    let mut out: String = line.chars().take(160).collect();
    if line.chars().count() > 160 {
        out.push('…');
    }
    out
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use kastalia_domain::EditBlock;
    use kastalia_runtime::Workspace;

    #[::core::prelude::v1::test]
    fn rows_list_pages_then_a_create_row_then_blocks() {
        let mut workspace = Workspace::open_in_memory().unwrap();
        let odyssey = workspace.page("Odyssey").unwrap();
        let notes = workspace.page("Notes").unwrap();
        let block = workspace.read(|graph| graph.node(notes).unwrap().children[0]);
        workspace
            .apply(EditBlock {
                block,
                content: "Reading the *odyssey* again".into(),
            })
            .unwrap();

        assert_eq!(search_rows(&workspace, "odyssey")[..2], [Row::Page(odyssey), Row::Block { block, page: notes, caret: 13 }]);
        assert_eq!(
            search_rows(&workspace, "odys"),
            [Row::Page(odyssey), Row::Create("odys".into()), Row::Block { block, page: notes, caret: 13 }]
        );
        assert_eq!(search_rows(&workspace, "Iliad"), [Row::Create("Iliad".into())]);
        assert!(search_rows(&workspace, "").is_empty());
    }
}
