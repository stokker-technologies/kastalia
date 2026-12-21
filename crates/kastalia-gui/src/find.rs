/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Find and replace in the shown page, a bar under the toolbar in the manner of a code editor's
// buffer search. Ctrl+F opens it with the selected text, matches are highlighted as they are typed,
// Enter and Shift+Enter step through them, and Escape closes the bar with the current match
// selected in its block. Match Case, Whole Word and Regular Expression narrow the search. Ctrl+Alt+F
// opens the replace row: Replace changes the current match and Replace All every match on the page,
// as one step that a single Undo reverts. Matches are found in the blocks' source text, the same text
// the editor shows, so a replacement lands exactly where it was found.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

// Third Party Imports
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use regex::{NoExpand, Regex, RegexBuilder};

// Local Imports
use crate::app::{Caret, JOURNAL_DAYS, Outliner, Route};
use crate::components::{ToolButton, h_stack, icon};
use crate::theme::{Palette, mono_family, ui};
use kastalia_domain::{EditBlock, EditBlocks, Graph, NodeId};

/* === Constants === */

/// Key context of the bar, for its bindings.
pub const FIND: &str = "FindBar";

/// Bindings that override the bar's boxes' own, such as Escape closing the bar.
pub const FIND_INPUT: &str = "FindBar > Input";

/* === Macros === */

gpui_kit::actions!(
    kastalia,
    [Find, FindAndReplace, FindNext, FindPrevious, CloseFind, ToggleMatchCase, ToggleWholeWord, ToggleRegex, ReplaceNext, ReplaceAll]
);

/* === Type Aliases === */

/// Each block's matches, with their index among all of them.
pub type ByBlock = HashMap<NodeId, Vec<(usize, Range<usize>)>>;

/* === Structs === */

/// How the query matches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub case: bool,
    pub word: bool,
    pub regex: bool,
}

/// One match: the block and the bytes of its source text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub block: NodeId,
    pub range: Range<usize>,
}

/// The bar's state: whether it is open, its boxes, its options and the match it is on.
pub struct FindBar {
    pub open: bool,
    pub replacing: bool,
    pub query: Entity<InputState>,
    pub replacement: Entity<InputState>,
    pub options: Options,
    pub current: usize,
    /// Set when the current match should be scrolled into view at the next paint.
    pub reveal: Rc<Cell<bool>>,
    found: RefCell<Found>,
}

/// The matches of one query over one view at one revision of the graph.
#[derive(Default)]
struct Found {
    key: Option<(String, Options, Route, u64)>,
    matches: Rc<Vec<Match>>,
    by_block: Rc<ByBlock>,
    error: Option<String>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl FindBar {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            open: false,
            replacing: false,
            query: cx.new(|cx| InputState::new(window, cx).placeholder("Find")),
            replacement: cx.new(|cx| InputState::new(window, cx).placeholder("Replace")),
            options: Options::default(),
            current: 0,
            reveal: Rc::new(Cell::new(false)),
            found: RefCell::new(Found::default()),
        }
    }
}

impl Outliner {
    /// Opens the bar, with the replace row when `replacing`, seeded with the edited block's selection.
    pub(crate) fn open_find(&mut self, replacing: bool, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.editing.and_then(|_| {
            let editor = self.editor.read(cx);
            let range = editor.selected_range();
            let text = editor.value();
            (!range.is_empty() && range.end <= text.len()).then(|| text[range].to_owned()).filter(|text| !text.contains('\n'))
        });
        if self.editing.is_some() {
            if !self.commit_text(window, cx) {
                return cx.notify();
            }
            self.stop_editing();
        }
        self.find.open = true;
        self.find.replacing |= replacing;
        self.find.query.update(cx, |input, cx| {
            if let Some(text) = &selected {
                input.set_value(text.clone(), window, cx);
            }
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        if replacing && selected.is_none() && !self.find.query.read(cx).value().is_empty() {
            self.find.replacement.update(cx, |input, cx| input.focus(window, cx));
        }
        self.find.current = 0;
        self.step_to_nearest(cx);
        cx.notify();
    }

    /// Closes the bar, leaving the current match selected in its block for typing over.
    pub(crate) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.find.open {
            return;
        }
        self.find.open = false;
        let current = self.find_matches(cx).get(self.find.current).cloned();
        match current {
            Some(found) if !self.read_only() => {
                self.edit(found.block, Caret::At(found.range.start), window, cx);
                self.editor.update(cx, |editor, cx| editor.set_selected_range(found.range.clone(), cx));
            }
            _ => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    pub(crate) fn on_find(&mut self, _: &Entity<InputState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Change => {
                self.find.current = 0;
                self.step_to_nearest(cx);
                cx.notify();
            }
            InputEvent::PressEnter { shift, .. } => self.step_find(if *shift { -1 } else { 1 }, window, cx),
            _ => {}
        }
    }

    pub(crate) fn on_replacement(&mut self, _: &Entity<InputState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let InputEvent::PressEnter { secondary, .. } = event {
            if *secondary {
                self.replace_all(window, cx);
            } else {
                self.replace_next(window, cx);
            }
        }
    }

    pub(crate) fn toggle_find_option(&mut self, toggle: impl FnOnce(&mut Options), cx: &mut Context<Self>) {
        toggle(&mut self.find.options);
        self.find.current = 0;
        self.step_to_nearest(cx);
        cx.notify();
    }

    /// Moves to the next match, or the previous one for a negative `delta`, wrapping at the ends.
    pub(crate) fn step_find(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.find.open {
            return self.open_find(false, window, cx);
        }
        let count = self.find_matches(cx).len() as isize;
        if count > 0 {
            self.find.current = (self.find.current as isize + delta).rem_euclid(count) as usize;
            self.show_current(cx);
        }
        cx.notify();
    }

    /// Replaces the current match and moves to the one after it.
    pub(crate) fn replace_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_replace(cx) {
            return;
        }
        let matches = self.find_matches(cx);
        let Some(found) = matches.get(self.find.current.min(matches.len().saturating_sub(1))).cloned() else { return };
        let Some(regex) = self.find_regex(cx) else { return };
        let replacement = self.find.replacement.read(cx).value().to_string();
        let content = self.workspace.read(|graph| graph.node(found.block).map(|node| node.content.clone()));
        let Some(content) = content else { return };
        let Some(content) = replace_one(&content, &regex, found.range.clone(), &replacement, self.find.options.regex) else { return };
        let result = self.workspace.apply(EditBlock { block: found.block, content });
        self.report(result);
        // The Match After the Replaced Text Becomes Current, So a Replacement That Matches Too Is Skipped.
        let after = found.range.start + replacement.len().max(1);
        let order: HashMap<NodeId, usize> = self.find_scope().into_iter().enumerate().map(|(index, id)| (id, index)).collect();
        let place = |found: &Match| order.get(&found.block).copied().unwrap_or(usize::MAX);
        let here = place(&found);
        let matches = self.find_matches(cx);
        self.find.current =
            matches.iter().position(|next| place(next) > here || (next.block == found.block && next.range.start >= after)).unwrap_or(0);
        self.show_current(cx);
        window.focus(&self.find.replacement.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    /// Replaces every match on the shown page as one change.
    pub(crate) fn replace_all(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !self.can_replace(cx) {
            return;
        }
        let Some(regex) = self.find_regex(cx) else { return };
        let replacement = self.find.replacement.read(cx).value().to_string();
        let matches = self.find_matches(cx);
        let count = matches.len();
        let mut blocks: Vec<NodeId> = matches.iter().map(|found| found.block).collect();
        blocks.dedup();
        let edits: Vec<EditBlock> = self.workspace.read(|graph| {
            blocks
                .iter()
                .filter_map(|block| {
                    let content = &graph.node(*block)?.content;
                    let replaced = replace_all(content, &regex, &replacement, self.find.options.regex);
                    (replaced != *content).then_some(EditBlock { block: *block, content: replaced })
                })
                .collect()
        });
        if edits.is_empty() {
            return;
        }
        let result = self.workspace.apply(EditBlocks { blocks: edits });
        if self.report(result).is_some() {
            self.notice = Some(format!("Replaced {count} {}.", if count == 1 { "match" } else { "matches" }).into());
        }
        self.find.current = 0;
        cx.notify();
    }

    fn can_replace(&mut self, cx: &mut Context<Self>) -> bool {
        if self.read_only() {
            self.notice = Some("You can view this graph but not change it.".into());
            cx.notify();
            return false;
        }
        self.find.open
    }

    /// Starts on the first match at or after the top of the page, and shows it.
    fn step_to_nearest(&mut self, cx: &mut Context<Self>) {
        let count = self.find_matches(cx).len();
        self.find.current = self.find.current.min(count.saturating_sub(1));
        if count > 0 {
            self.show_current(cx);
        }
    }

    /// Unfolds the blocks above the current match and asks for it to be scrolled into view.
    fn show_current(&mut self, cx: &mut Context<Self>) {
        let Some(found) = self.find_matches(cx).get(self.find.current).cloned() else { return };
        let folded = self.workspace.read(|graph| {
            let mut current = graph.node(found.block).and_then(|node| node.parent);
            let mut any = false;
            while let Some(node) = current.and_then(|id| graph.node(id)) {
                any |= node.collapsed;
                current = node.parent;
            }
            any
        });
        if folded {
            self.reveal(found.block, cx);
        }
        self.find.reveal.set(true);
    }

    /// The blocks the bar searches, in page order: the shown page's, or the shown journal days'.
    pub(crate) fn find_scope(&self) -> Vec<NodeId> {
        let pages: Vec<NodeId> = match self.route {
            Route::Page(page) => vec![page],
            Route::Block(block) => return self.workspace.read(|graph| graph.subtree(block)),
            Route::Journals => self.derived.journals(&self.workspace).iter().take(JOURNAL_DAYS).copied().collect(),
            _ => Vec::new(),
        };
        self.workspace.read(|graph| pages.iter().flat_map(|page| graph.subtree(*page).into_iter().skip(1)).collect())
    }

    fn find_regex(&self, cx: &App) -> Option<Regex> {
        matcher(&self.find.query.read(cx).value(), self.find.options).ok().flatten()
    }

    /// The matches for the bar's query in the shown view, found again only when something changed.
    pub(crate) fn find_matches(&self, cx: &App) -> Rc<Vec<Match>> {
        self.refresh_found(cx);
        self.find.found.borrow().matches.clone()
    }

    /// Each block's matches with their index, for highlighting.
    pub(crate) fn find_highlights(&self, cx: &App) -> Option<Rc<ByBlock>> {
        if !self.find.open {
            return None;
        }
        self.refresh_found(cx);
        Some(self.find.found.borrow().by_block.clone())
    }

    /// The painted ranges of `block`'s matches, the current one stronger.
    pub(crate) fn find_marks(&self, block: NodeId, cx: &App) -> Vec<(Range<usize>, Hsla)> {
        let Some(by_block) = self.find_highlights(cx) else { return Vec::new() };
        let current = self.find.current;
        by_block
            .get(&block)
            .map(|marks| marks.iter().map(|(index, range)| (range.clone(), highlight(&self.palette, *index == current))).collect())
            .unwrap_or_default()
    }

    /// Whether `block` holds the current match and still has to be scrolled to.
    pub(crate) fn find_reveals(&self, block: NodeId, cx: &App) -> bool {
        self.find.open && self.find.reveal.get() && self.find_matches(cx).get(self.find.current).is_some_and(|found| found.block == block)
    }

    fn refresh_found(&self, cx: &App) {
        let query = self.find.query.read(cx).value().to_string();
        let key = (query.clone(), self.find.options, self.route, self.workspace.revision());
        if self.find.found.borrow().key.as_ref() == Some(&key) {
            return;
        }
        let mut found = Found { key: Some(key), ..Found::default() };
        match matcher(&query, self.find.options) {
            Ok(Some(regex)) => {
                let blocks = self.find_scope();
                let matches = self.workspace.read(|graph| find_in(graph, &blocks, &regex));
                let mut by_block = ByBlock::new();
                for (index, each) in matches.iter().enumerate() {
                    by_block.entry(each.block).or_default().push((index, each.range.clone()));
                }
                found.matches = Rc::new(matches);
                found.by_block = Rc::new(by_block);
            }
            Ok(None) => {}
            Err(error) => found.error = Some(error),
        }
        self.find.found.replace(found);
    }

    /// The bar under the toolbar, when open.
    pub(crate) fn render_find(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.find.open {
            return None;
        }
        let palette = self.palette;
        let matches = self.find_matches(cx);
        let error = self.find.found.borrow().error.clone();
        let query_empty = self.find.query.read(cx).value().is_empty();
        let count = match (&error, matches.len()) {
            (Some(_), _) => "Invalid Pattern".to_owned(),
            (None, _) if query_empty => String::new(),
            (None, 0) => "No Matches".to_owned(),
            (None, total) => format!("{} of {total}", self.find.current.min(total - 1) + 1),
        };
        let options = self.find.options;
        let replacing = self.find.replacing;
        let any = !matches.is_empty();
        let field = |input: &Entity<InputState>, glyph: &str, problem: bool| {
            h_stack()
                .flex_1()
                .min_w_0()
                .gap_2()
                .px_2()
                .h(px(30.))
                .rounded(px(3.))
                .border_1()
                .border_color(if problem { palette.danger } else { palette.rule })
                .bg(palette.ground)
                .child(icon(glyph, palette.muted, 14.))
                .child(div().flex_1().min_w_0().child(Input::new(input).appearance(false).text_size(ui(13.))))
        };
        Some(
            div()
                .id("find-bar")
                .key_context(FIND)
                .on_action(cx.listener(|this, _: &CloseFind, window, cx| this.close_find(window, cx)))
                .on_action(cx.listener(|this, _: &ToggleMatchCase, _, cx| this.toggle_find_option(|o| o.case = !o.case, cx)))
                .on_action(cx.listener(|this, _: &ToggleWholeWord, _, cx| this.toggle_find_option(|o| o.word = !o.word, cx)))
                .on_action(cx.listener(|this, _: &ToggleRegex, _, cx| this.toggle_find_option(|o| o.regex = !o.regex, cx)))
                .on_action(cx.listener(|this, _: &ReplaceNext, window, cx| this.replace_next(window, cx)))
                .on_action(cx.listener(|this, _: &ReplaceAll, window, cx| this.replace_all(window, cx)))
                .flex_shrink_0()
                .px_4()
                .py_1p5()
                .border_b_1()
                .border_color(palette.rule)
                .bg(palette.plate.opacity(0.5))
                .child(
                    h_stack()
                        .gap_1()
                        .child(ToolButton::new("find-replace-toggle", if replacing { "chevron-down" } else { "chevron-right" }).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.find.replacing = !this.find.replacing;
                                let target = if this.find.replacing { &this.find.replacement } else { &this.find.query };
                                target.update(cx, |input, cx| input.focus(window, cx));
                                cx.notify();
                            }),
                        ))
                        .child(field(&self.find.query, "search", error.is_some()))
                        .child(
                            ToolButton::new("find-case", "case-sensitive")
                                .active(options.case)
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_find_option(|o| o.case = !o.case, cx))),
                        )
                        .child(
                            ToolButton::new("find-word", "whole-word")
                                .active(options.word)
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_find_option(|o| o.word = !o.word, cx))),
                        )
                        .child(
                            ToolButton::new("find-regex", "regex")
                                .active(options.regex)
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_find_option(|o| o.regex = !o.regex, cx))),
                        )
                        .child(
                            div()
                                .id("find-count")
                                .w(ui(96.))
                                .text_center()
                                .font_family(mono_family())
                                .text_size(ui(11.))
                                .text_color(if error.is_some() { palette.danger } else { palette.muted })
                                .child(count),
                        )
                        .child(
                            ToolButton::new("find-previous", "arrow-up")
                                .enabled(any)
                                .on_click(cx.listener(|this, _, window, cx| this.step_find(-1, window, cx))),
                        )
                        .child(
                            ToolButton::new("find-next", "arrow-down")
                                .enabled(any)
                                .on_click(cx.listener(|this, _, window, cx| this.step_find(1, window, cx))),
                        )
                        .child(ToolButton::new("find-close", "x").on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx)))),
                )
                .when(replacing, |bar| {
                    bar.child(
                        h_stack()
                            .gap_1()
                            .mt_1()
                            .pl(px(32.))
                            .child(field(&self.find.replacement, "replace", false))
                            .child(
                                ToolButton::new("replace-next", "replace")
                                    .enabled(any)
                                    .on_click(cx.listener(|this, _, window, cx| this.replace_next(window, cx))),
                            )
                            .child(
                                ToolButton::new("replace-all", "replace-all")
                                    .enabled(any)
                                    .on_click(cx.listener(|this, _, window, cx| this.replace_all(window, cx))),
                            )
                            // Keeps the Replace Row's Box as Wide as the Find Row's.
                            .child(div().flex_none().w(ui(96.)))
                            .child(div().flex_none().w(px(4. * 28. + 4. * 4.))),
                    )
                }),
        )
    }
}

/* === Public Functions === */

/// The pattern for `query`, or `None` when there is nothing to find; an invalid regular expression
/// is an error that names the problem.
pub fn matcher(query: &str, options: Options) -> Result<Option<Regex>, String> {
    if query.is_empty() {
        return Ok(None);
    }
    let mut pattern = if options.regex { query.to_owned() } else { regex::escape(query) };
    if options.word {
        pattern = format!(r"\b(?:{pattern})\b");
    }
    RegexBuilder::new(&pattern).case_insensitive(!options.case).multi_line(true).build().map(Some).map_err(|error| error.to_string())
}

/// Every non-empty match of `regex` in `blocks`, in their order.
pub fn find_in(graph: &Graph, blocks: &[NodeId], regex: &Regex) -> Vec<Match> {
    blocks
        .iter()
        .filter_map(|block| graph.node(*block).map(|node| (*block, node)))
        .flat_map(|(block, node)| {
            regex
                .find_iter(&node.content)
                .filter(|found| !found.is_empty())
                .map(move |found| Match { block, range: found.range() })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// `content` with the match at `range` replaced, expanding `$1`-style groups for a regular
/// expression; `None` when `range` no longer holds a match, as after someone else's edit.
pub fn replace_one(content: &str, regex: &Regex, range: Range<usize>, replacement: &str, expand: bool) -> Option<String> {
    let captures = regex.captures_at(content, range.start)?;
    let whole = captures.get(0)?;
    if whole.range() != range {
        return None;
    }
    let mut with = String::new();
    if expand {
        captures.expand(replacement, &mut with);
    } else {
        with.push_str(replacement);
    }
    Some(format!("{}{with}{}", &content[..range.start], &content[range.end..]))
}

/// `content` with every match replaced.
pub fn replace_all(content: &str, regex: &Regex, replacement: &str, expand: bool) -> String {
    match expand {
        true => regex.replace_all(content, replacement).into_owned(),
        false => regex.replace_all(content, NoExpand(replacement)).into_owned(),
    }
}

/// The background of a match: the current one stronger than the others.
pub fn highlight(palette: &Palette, current: bool) -> Hsla {
    if current { palette.accent.opacity(0.45) } else { palette.bronze.opacity(0.25) }
}

/// An empty layer over the current match's block that, once laid out, scrolls the main column so
/// the block sits in its upper third when it lies outside the visible part.
pub fn reveal_marker(flag: Rc<Cell<bool>>, scroll: ScrollHandle) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            if !flag.replace(false) {
                return;
            }
            let view = scroll.bounds();
            let visible = bounds.top() >= view.top() && bounds.bottom() <= view.bottom();
            if visible || view.size.height <= px(0.) {
                return;
            }
            let offset = scroll.offset();
            let target = view.top() + view.size.height / 3.;
            let y = (offset.y + (target - bounds.top())).min(px(0.)).max(-scroll.max_offset().y);
            scroll.set_offset(point(offset.x, y));
            window.refresh();
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn options(case: bool, word: bool, regex: bool) -> Options {
        Options { case, word, regex }
    }

    #[::core::prelude::v1::test]
    fn options_narrow_the_matches() {
        let text = "Odyssey, odyssey and Odysseys";
        let count = |query: &str, o: Options| matcher(query, o).unwrap().unwrap().find_iter(text).count();
        assert_eq!(count("odyssey", Options::default()), 3);
        assert_eq!(count("odyssey", options(true, false, false)), 1);
        assert_eq!(count("odyssey", options(false, true, false)), 2);
        assert_eq!(count("odys+ey(s)?", options(false, false, true)), 3);
        assert_eq!(count("a.d", Options::default()), 0, "outside regular expressions a dot is a dot");
        assert!(matcher("(", options(false, false, true)).is_err());
        assert!(matcher("", Options::default()).unwrap().is_none());
    }

    #[::core::prelude::v1::test]
    fn replacing_expands_groups_only_for_regular_expressions() {
        let regex = matcher("(\\w+)@", options(false, false, true)).unwrap().unwrap();
        assert_eq!(replace_all("ann@ and bob@", &regex, "<$1>", true), "<ann> and <bob>");
        let literal = matcher("ann", Options::default()).unwrap().unwrap();
        assert_eq!(replace_all("ann and Ann", &literal, "$1", false), "$1 and $1");
        assert_eq!(replace_one("ann and Ann", &literal, 8..11, "Eve", false).as_deref(), Some("ann and Eve"));
        assert_eq!(replace_one("ann and Ann", &literal, 1..4, "Eve", false), None, "a stale range is refused");
    }
}
