/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The main column as a list of items: a page's head, each of its blocks, each page that references
// it. Only the items in view are laid out and drawn, so a frame costs the same on a page of ten
// blocks and one of ten thousand. The item holding the focus is drawn wherever it is, so typing goes
// on in a block scrolled out of view.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

// Third Party Imports
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{JOURNAL_DAYS, Outliner, Route, key};
use crate::files::Row;
use crate::page::{block_tree, line};
use kastalia_domain::NodeId;

/* === Constants === */

/// How far beyond the view items are measured, so a scroll meets known heights.
const OVERDRAW: f32 = 600.;

/// The space kept around a block scrolled into view.
const REVEAL_MARGIN: f32 = 48.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The items of the main column, where it is scrolled to, and the block to scroll to.
pub(crate) struct Stream {
    list: ListState,
    route: Cell<Option<Route>>,
    items: RefCell<Vec<Item>>,
    /// The item that is drawn even out of view, with what has the focus in it.
    kept: RefCell<Option<(usize, FocusHandle)>>,
    wanted: Rc<Cell<Option<NodeId>>>,
}

/* === Enums === */

/// The lists of blocks under a page's outline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Listing {
    Tagged,
    Linked,
    Unlinked,
}

/// One item of the main column, from the top of a view to its foot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Item {
    /// A page's title, tags and properties.
    Head(NodeId),
    /// A journal day's title, and whether it is the first day shown.
    Day(NodeId, bool),
    /// The trail to a zoomed block.
    Trail(NodeId),
    /// The prompt to write in a page without blocks.
    Prompt(NodeId),
    /// A row of the outline of the page or zoomed block it names.
    Row(NodeId, Row),
    /// The pages filed under a page.
    Children(NodeId),
    /// The title of a listing, and whether it is the first one of its page.
    Listing(NodeId, Listing, bool),
    /// The blocks one page has in a listing: the page shown, the listing and the page they are on.
    Group(NodeId, Listing, NodeId),
    /// The empty space a view ends with.
    Foot,
}

/* === Traits === */

/* === Implementations === */

impl Default for Stream {
    fn default() -> Self {
        Self {
            list: ListState::new(0, ListAlignment::Top, px(OVERDRAW)),
            route: Cell::default(),
            items: RefCell::default(),
            kept: RefCell::default(),
            wanted: Rc::default(),
        }
    }
}

impl Stream {
    /// Asks for `block` to be scrolled into view at the next frame.
    pub fn reveal(&self, block: NodeId) {
        self.wanted.set(Some(block));
    }

    /// The layer that scrolls the column to `block` once it is laid out, while that is asked for.
    pub fn marker(&self, block: NodeId) -> Option<impl IntoElement + use<>> {
        (self.wanted.get() == Some(block)).then(|| reveal_marker(self.wanted.clone(), block))
    }

    /// Takes the items of `route`: another view starts at its top, and the same one stays where it is
    /// scrolled to and keeps the heights of the items that did not change.
    fn show(&self, route: Route, items: Vec<Item>) {
        if self.route.replace(Some(route)) != Some(route) {
            self.list.reset(0);
            self.list.splice(0..0, items.len());
            self.kept.replace(None);
            self.items.replace(items);
            return;
        }
        let (range, count) = changed(&self.items.borrow(), &items);
        if range.is_empty() && count == 0 {
            return;
        }
        let top = self.list.logical_scroll_top();
        self.list.splice(range.clone(), count);
        // What Replaced the Topmost Item Stands Where It Did, and a View at Its Top Stays There.
        if top == ListOffset::default() || (range.contains(&top.item_ix) && top.item_ix < range.start + count) {
            self.list.scroll_to(top);
        }
        let kept = self.kept.take().filter(|(at, _)| !range.contains(at));
        self.kept.replace(kept.map(|(at, focus)| (if at < range.start { at } else { at - range.len() + count }, focus)));
        self.items.replace(items);
    }

    /// Keeps the item `kept` drawn while its focus is held, in place of the one before.
    fn keep(&self, kept: Option<(usize, FocusHandle)>) {
        if *self.kept.borrow() == kept {
            return;
        }
        let top = self.list.logical_scroll_top();
        if let Some((at, _)) = self.kept.replace(kept.clone()) {
            self.list.splice(at..at + 1, 1);
        }
        if let Some((at, focus)) = kept {
            self.list.splice_focusable(at..at + 1, [Some(focus)]);
        }
        self.list.scroll_to(top);
    }

    /// Where the wanted block is among the items. One above the view is brought to its top at once,
    /// and its marker then leaves it some room.
    fn seek(&self, find: impl Fn(&[Item], NodeId) -> Option<usize>) -> Option<usize> {
        let at = find(&self.items.borrow(), self.wanted.get()?);
        match at {
            Some(at) if at < self.list.logical_scroll_top().item_ix => {
                self.list.scroll_to(ListOffset { item_ix: at, offset_in_item: px(0.) })
            }
            Some(_) => {}
            None => self.wanted.set(None),
        }
        at
    }
}

impl Outliner {
    /// The main column of a page, a zoomed block or the journals.
    pub(crate) fn render_stream(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        self.stream.show(self.route, self.stream_items());
        let holding = |items: &[Item], block: NodeId| self.item_of(items, block);
        let wanted = self.stream.seek(holding);
        let edited = || {
            let items = self.stream.items.borrow();
            let block = self.editing.map(|block| self.edit_host.unwrap_or(block));
            block.and_then(|block| self.item_of(&items, block)).or_else(|| {
                let renaming = self.renaming?;
                items.iter().position(|item| *item == Item::Head(renaming))
            })
        };
        self.stream.keep(wanted.or_else(edited).zip(window.focused(cx)));
        let items = cx.processor(|this, at, _, cx| this.render_item(at, cx));
        div().id("main").flex_1().min_h_0().child(list(self.stream.list.clone(), items).size_full())
    }

    /// The items of the shown view.
    fn stream_items(&self) -> Vec<Item> {
        let mut items = Vec::new();
        match self.route {
            Route::Page(page) => {
                items.push(Item::Head(page));
                if self.workspace.read(|graph| graph.node(page).is_some()) {
                    self.push_outline(page, &mut items);
                    items.push(Item::Children(page));
                    // A Built-In Page Is in No Graph, So Nothing Can Reference It.
                    if !self.reader {
                        self.push_references(page, &mut items);
                    }
                }
            }
            Route::Block(block) => {
                items.push(Item::Trail(block));
                let rows: Vec<(NodeId, usize)> = self.workspace.read(|graph| {
                    let root = graph.node(block).map(|_| (block, 0));
                    root.into_iter().chain(graph.visible(block).into_iter().map(|(id, depth)| (id, depth + 1))).collect()
                });
                items.extend(self.rows(&rows).into_iter().map(|row| Item::Row(block, row)));
            }
            Route::Journals => {
                let journals = self.derived.journals(&self.workspace);
                for (at, page) in journals.iter().take(JOURNAL_DAYS).enumerate() {
                    items.push(Item::Day(*page, at == 0));
                    self.push_outline(*page, &mut items);
                }
            }
            _ => {}
        }
        items.push(Item::Foot);
        items
    }

    fn push_outline(&self, page: NodeId, items: &mut Vec<Item>) {
        let visible = self.workspace.read(|graph| graph.visible(page));
        if visible.is_empty() {
            items.push(Item::Prompt(page));
        }
        items.extend(self.rows(&visible).into_iter().map(|row| Item::Row(page, row)));
    }

    /// What a tag tags, listed apart from what links to it, then linked references, open by default
    /// and left out when there are none, and unlinked ones, found only when opened.
    fn push_references(&self, page: NodeId, items: &mut Vec<Item>) {
        let mut first = true;
        for listing in [Listing::Tagged, Listing::Linked, Listing::Unlinked] {
            let groups = self.groups_of(page, listing);
            let tagged = listing == Listing::Tagged && !self.derived.tagging(&self.workspace, page).0.is_empty();
            if listing != Listing::Unlinked && groups.is_empty() && !tagged {
                continue;
            }
            items.push(Item::Listing(page, listing, std::mem::take(&mut first)));
            if self.listing_open(listing) {
                items.extend(groups.iter().map(|(source, _)| Item::Group(page, listing, *source)));
            }
        }
    }

    /// The item that shows `block`: its row, or else the group of references it is in.
    fn item_of(&self, items: &[Item], block: NodeId) -> Option<usize> {
        items.iter().position(|item| matches!(item, Item::Row(_, row) if row.holds(block))).or_else(|| {
            let source = self.workspace.read(|graph| graph.page_of(block))?;
            items.iter().position(|item| matches!(item, Item::Group(_, _, page) if *page == source))
        })
    }

    fn render_item(&self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = self.stream.items.borrow().get(at).cloned() else { return Empty.into_any_element() };
        let body = match item {
            Item::Head(page) => self.render_head(page, cx).into_any_element(),
            Item::Day(page, first) => self.render_day(page, first, cx).into_any_element(),
            Item::Trail(block) => self.render_zoom_trail(block, cx).into_any_element(),
            Item::Prompt(page) => block_tree().child(self.render_prompt(page, cx)).into_any_element(),
            Item::Row(root, row) => block_tree().id(("outline", key(root))).child(self.render_block_in(&row, &[], cx)).into_any_element(),
            Item::Children(page) => self.render_child_pages(page, cx).into_any_element(),
            Item::Listing(page, listing, first) => div()
                .map(|title| if first { title.pt_12() } else { title.pt_6() })
                .child(self.render_listing_title(page, listing, cx))
                .into_any_element(),
            Item::Group(page, listing, source) => {
                let groups = self.groups_of(page, listing);
                let blocks = groups.iter().find(|(group, _)| *group == source).map(|(_, blocks)| blocks.as_slice());
                div().pt_3().child(self.render_group(source, blocks.unwrap_or_default(), cx)).into_any_element()
            }
            Item::Foot => {
                div().map(|foot| if matches!(self.route, Route::Page(_)) { foot.pb_32() } else { foot.pb_16() }).into_any_element()
            }
        };
        // The Column Is Centred in the Item, Which Is as Wide as the View.
        div().w_full().child(line(cx).child(body)).into_any_element()
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// The items of `old` that `new` replaces and how many it has in their place, leaving out what both
/// start and end with.
fn changed(old: &[Item], new: &[Item]) -> (Range<usize>, usize) {
    let start = old.iter().zip(new).take_while(|(old, new)| old == new).count();
    let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(old, new)| old == new).count();
    (start..old.len() - end, new.len() - end - start)
}

/// An empty layer over `block` that, once laid out, asks the column to scroll until the block is in
/// view with some room around it. A block taller than the view stays put while any of it shows.
fn reveal_marker(wanted: Rc<Cell<Option<NodeId>>>, block: NodeId) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            if wanted.get() != Some(block) {
                return;
            }
            wanted.set(None);
            let view = window.content_mask().bounds;
            let margin = px(REVEAL_MARGIN);
            if bounds.size.height + margin * 2. <= view.size.height {
                window.request_autoscroll(bounds.dilate(margin));
            } else if !bounds.intersects(&view) {
                window.request_autoscroll(Bounds::new(bounds.origin, size(bounds.size.width, margin)));
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    // Explicit Imports: GPUI's Glob Would Shadow the Built-In Test Attribute the Harness Expands To.
    use super::{Item, changed};
    use crate::app::tests::{act, open, secondary};
    use crate::app::{Outliner, key};
    use gpui_kit::base::Root;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{Entity, ListOffset, TestAppContext, WindowHandle, px};
    use kastalia_domain::{InsertBlock, NodeId};

    fn heads(numbers: &[u128]) -> Vec<Item> {
        numbers.iter().map(|number| Item::Head(NodeId(*number))).collect()
    }

    /// Opens a page of 400 blocks, the block at 350 saying "needle".
    fn long_page(window: WindowHandle<Root>, outliner: &Entity<Outliner>, cx: &mut TestAppContext) -> Vec<NodeId> {
        let (page, blocks) = outliner.update(cx, |this, _| {
            let page = this.workspace.page("Long").unwrap();
            let mut blocks = vec![this.workspace.read(|graph| graph.node(page).unwrap().children[0])];
            for at in 1..400 {
                let block = this.workspace.allocate();
                let order = this.workspace.read(|graph| graph.order_at(page, at, None));
                let content = if at == 350 { "needle".to_owned() } else { format!("block {at}") };
                this.workspace.apply(InsertBlock { block, parent: page, order, content }).unwrap();
                blocks.push(block);
            }
            (page, blocks)
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        blocks
    }

    /// Whether `block` is drawn and lies inside the window.
    fn in_view(window: WindowHandle<Root>, block: NodeId, cx: &mut TestAppContext) -> bool {
        let mut shown = false;
        act(window, cx, |window, _| {
            shown = window
                .try_find(("block", key(block)))
                .is_some_and(|row| row.bounds().top() >= px(0.) && row.bounds().bottom() <= window.viewport_size().height);
        });
        shown
    }

    #[test]
    fn only_the_items_between_the_same_ends_are_replaced() {
        let old = heads(&[1, 2, 3, 4]);
        assert_eq!(changed(&old, &old), (4..4, 0));
        assert_eq!(changed(&old, &heads(&[1, 2, 5, 3, 4])), (2..2, 1));
        assert_eq!(changed(&old, &heads(&[1, 4])), (1..3, 0));
        assert_eq!(changed(&old, &heads(&[1, 6, 7, 8, 4])), (1..3, 3));
        assert_eq!(changed(&heads(&[1, 1]), &heads(&[1])), (1..2, 0));
        assert_eq!(changed(&[], &old), (0..0, 4));
    }

    #[gpui_kit::test]
    fn a_long_page_draws_what_is_in_view_and_follows_the_caret(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let blocks = long_page(window, &outliner, cx);
        assert!(in_view(window, blocks[0], cx));
        act(window, cx, |window, _| assert!(window.try_find(("block", key(blocks[200]))).is_none(), "blocks out of view are not drawn"));

        act(window, cx, |window, cx| window.click(("block", key(blocks[0])), cx));
        for _ in 0..60 {
            act(window, cx, |window, cx| window.press("down", cx));
        }
        outliner.read_with(cx, |this, _| assert_eq!(this.editing, Some(blocks[60])));
        assert!(in_view(window, blocks[60], cx), "the view follows the caret down");
        assert!(!in_view(window, blocks[0], cx));
        for _ in 0..60 {
            act(window, cx, |window, cx| window.press("up", cx));
        }
        assert!(in_view(window, blocks[0], cx), "and back up");
    }

    #[gpui_kit::test]
    fn typing_goes_on_in_a_block_scrolled_out_of_view(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let blocks = long_page(window, &outliner, cx);
        act(window, cx, |window, cx| window.click(("block", key(blocks[1])), cx));
        act(window, cx, |window, cx| window.press("end", cx));
        outliner.update(cx, |this, cx| {
            this.stream.list.scroll_to(ListOffset { item_ix: 300, offset_in_item: px(0.) });
            cx.notify();
        });
        cx.run_until_parked();
        assert!(in_view(window, blocks[305], cx));
        act(window, cx, |window, cx| window.input(" more", cx));
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.editing, Some(blocks[1]));
            assert_eq!(this.editor.read(cx).value().as_ref(), "block 1 more");
        });
    }

    #[gpui_kit::test]
    fn find_scrolls_to_a_match_far_down_the_page(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let blocks = long_page(window, &outliner, cx);
        act(window, cx, |window, cx| window.press(&secondary("f"), cx));
        act(window, cx, |window, cx| window.input("needle", cx));
        assert!(in_view(window, blocks[350], cx));
    }
}
