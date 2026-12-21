/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Completing links and tags as they are typed. `[[` opens a list of page titles under the block, and
// `#` at the start of a word a list of the tags in use; the letters typed after it filter the list. Up and Down move,
// Enter or Tab write the picked title as `[[Title]]` or `#Tag` (`#[[Two Words]]` when the title needs
// brackets), and Escape closes the list and leaves the text as typed. Typing `[[` closes it with `]]`
// after the caret, as Logseq does. A title nothing has yet is offered last, as New Page for a link,
// which picking creates, or as New Tag, which is only written; Tab passes over a list holding only
// that row, so it still indents. The
// list reads the graph's index, so it costs a pass over page titles per keystroke, not a parse of
// every block.
//
// `((` opens a list of blocks: the newest ones until letters are typed, then the blocks holding every
// word typed, and picking one writes a `((id))` reference to it. Typing `((` closes it with `))`.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::components::{h_stack, icon, v_stack};
use crate::theme::{mono_family, ui};
use kastalia_domain::NodeId;
use kastalia_domain::markup::normalize;

/* === Constants === */

/// The most titles the list shows.
const LIMIT: usize = 12;

/// The longest query the list follows; past it the text is ordinary.
const QUERY_LIMIT: usize = 80;

/// The list's width.
const WIDTH: f32 = 340.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// An open list: what is being completed, where it starts and the title picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    pub trigger: Trigger,
    pub items: Vec<Item>,
    pub selected: usize,
}

/// A link or tag being typed: where its marker starts, the text typed after it and its kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trigger {
    /// The byte offset of `[[`, `#` or `#[[`.
    pub start: usize,

    /// The text typed after the marker, up to the caret.
    pub query: String,
    pub kind: Marker,
}

/* === Enums === */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marker {
    /// `[[` opened a page link.
    Link,

    /// `#` opened a tag.
    Tag,

    /// `#[[` opened a tag of several words.
    BracketTag,

    /// `((` opened a block reference.
    Block,
}

/// One row of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    /// A page with this title.
    Page(NodeId, String),

    /// A tag in use that names no page.
    Tag(String),

    /// A title no page has yet.
    New(String),

    /// A block, with the text a reference to it shows and the title of its page.
    Block { id: NodeId, text: String, page: String },
    /// A Typst function drawn as text, written as a call with the caret inside it.
    Function(&'static str),
}

/* === Traits === */

/* === Implementations === */

impl Item {
    pub fn title(&self) -> &str {
        match self {
            Self::Page(_, title) | Self::Tag(title) | Self::New(title) => title,
            Self::Block { text, .. } => text,
            Self::Function(name) => name,
        }
    }
}

impl Outliner {
    /// Opens, filters or closes the list after the editor's text or caret moved.
    pub(crate) fn follow_completion(&mut self, value: &str, cursor: usize, in_fence: bool) {
        let found = (!in_fence).then(|| detect(value, cursor)).flatten();
        let Some(trigger) = found else {
            self.completion = None;
            self.completion_dismissed = None;
            return;
        };
        if self.completion_dismissed == Some(trigger.start) {
            self.completion = None;
            return;
        }
        let items = self.completion_items(&trigger);
        let selected = match &self.completion {
            Some(open) if open.trigger.start == trigger.start && open.trigger.query == trigger.query => open.selected,
            _ => 0,
        };
        self.completion = (!items.is_empty()).then(|| Completion {
            selected: selected.min(items.len().saturating_sub(1)),
            trigger,
            items,
        });
    }

    /// The titles that complete `trigger`: pages for a link, the tags in use for a tag, then the
    /// typed title as a new one when nothing has it. A list whose only title is an existing one
    /// already typed in full offers nothing, so Tab and Enter keep their usual meaning.
    fn completion_items(&self, trigger: &Trigger) -> Vec<Item> {
        let workspace = &self.workspace;
        let query = trigger.query.trim();
        if trigger.kind == Marker::Block {
            let editing = self.editing;
            return workspace.read(|graph| {
                let index = workspace.index();
                let found: Vec<NodeId> = match query.is_empty() {
                    true => index.recent_blocks(LIMIT + 1),
                    false => index.search_blocks(graph, query, LIMIT + 1).into_iter().map(|hit| hit.node).collect(),
                };
                found
                    .into_iter()
                    .filter(|block| Some(*block) != editing)
                    // An Embed Only Shows Another Block; Offering It Would List That Block Twice.
                    .filter(|block| graph.node(*block).is_some_and(|node| kastalia_domain::markup::embed(&node.content).is_none()))
                    .filter_map(|block| {
                        let text = graph.ref_text(block)?;
                        let page = graph.page_of(block).map(|page| graph.display_title(page)).unwrap_or_default();
                        Some(Item::Block { id: block, text, page })
                    })
                    .take(LIMIT)
                    .collect()
            });
        }
        let mut items: Vec<Item> = if trigger.kind == Marker::Link {
            workspace.read(|graph| {
                workspace
                    .index()
                    .complete(graph, &trigger.query, LIMIT)
                    .into_iter()
                    .filter_map(|page| graph.node(page).map(|_| Item::Page(page, graph.page_title(page))))
                    .collect()
            })
        } else {
            let key = normalize(query);
            let mut tags: Vec<(String, usize)> =
                self.derived.tags(workspace).iter().filter(|(tag, _)| normalize(tag).contains(&key)).cloned().collect();
            // Tags Starting With the Typed Text First, Then the Most Used.
            tags.sort_by_key(|(tag, count)| (!normalize(tag).starts_with(&key), std::cmp::Reverse(*count), tag.chars().count()));
            tags.into_iter().take(LIMIT).map(|(tag, _)| Item::Tag(tag)).collect()
        };
        let taken = items.iter().any(|item| normalize(item.title()) == normalize(query))
            || (trigger.kind == Marker::Link && workspace.index().find_page(query).is_some());
        // The functions drawn as text follow the tags once a name is typed, as `#name[…]` calls.
        if trigger.kind == Marker::Tag && !query.is_empty() {
            let key = query.to_lowercase();
            items.extend(kastalia_domain::markup::NATIVE.iter().filter(|name| name.starts_with(&key)).map(|name| Item::Function(name)));
        }
        if !query.is_empty() && !taken {
            items.push(Item::New(query.to_owned()));
        }
        if let [only @ (Item::Page(..) | Item::Tag(_) | Item::Function(_))] = items.as_slice()
            && normalize(only.title()) == normalize(query)
        {
            items.clear();
        }
        items
    }

    /// Moves the list's pick by `delta`, wrapping around; false when no list is open.
    pub(crate) fn move_completion(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let Some(open) = &mut self.completion else { return false };
        let count = open.items.len() as isize;
        if count > 0 {
            open.selected = (open.selected as isize + delta).rem_euclid(count) as usize;
        }
        cx.notify();
        true
    }

    /// Closes the list and keeps the text as typed; false when no list is open.
    pub(crate) fn dismiss_completion(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(open) = self.completion.take() else { return false };
        self.completion_dismissed = Some(open.trigger.start);
        cx.notify();
        true
    }

    /// Closes a `[[` just typed with `]]` after the caret, as Logseq does, unless one is there already.
    pub(crate) fn close_brackets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (value, cursor) = {
            let editor = self.editor.read(cx);
            (editor.value().to_string(), editor.cursor().min(editor.value().len()))
        };
        let typed_one = value.len() > self.typed_len;
        let close = match detect(&value, cursor) {
            Some(trigger) if trigger.query.is_empty() && trigger.kind == Marker::Block => "))",
            Some(trigger) if trigger.query.is_empty() && trigger.kind != Marker::Tag => "]]",
            _ => return,
        };
        let open = if close == "))" { "((" } else { "[[" };
        let opened = value[..cursor].ends_with(open) && !value[cursor..].starts_with(close);
        if !(typed_one && opened) || kastalia_domain::markup::fence(&value).is_some() {
            return;
        }
        self.editor.update(cx, |editor, cx| {
            editor.replace(close, window, cx);
            editor.set_selected_range(cursor..cursor, cx);
        });
    }

    /// Whether the open list holds only the new page the typed text would make, which Tab passes over.
    pub(crate) fn completion_only_new(&self) -> bool {
        self.completion.as_ref().is_some_and(|open| matches!(open.items.as_slice(), [Item::New(_)]))
    }

    /// Writes the picked title, or the one at `index`, creating the page when it is new; false when
    /// no list is open.
    pub(crate) fn run_completion(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(open) = self.completion.take() else { return false };
        let Some(item) = open.items.get(index.unwrap_or(open.selected)) else { return true };
        if let Item::New(title) = item
            && open.trigger.kind == Marker::Link
        {
            let created = self.workspace.page(title);
            self.report(created);
        }
        // A Picked Block Is Written by Its Label, Which It Gets From Its Words When It Has None.
        let written = match item {
            Item::Block { id, .. } => {
                let result = self.workspace.ensure_label(*id);
                match self.report(result) {
                    Some(label) => label,
                    None => return true,
                }
            }
            item => item.title().to_owned(),
        };
        let (value, cursor) = {
            let editor = self.editor.read(cx);
            (editor.value().to_string(), editor.cursor().min(editor.value().len()))
        };
        let (range, text, caret) = match item {
            Item::Function(name) => {
                let (before, after) = call_text(name);
                (open.trigger.start..cursor, format!("{before}{after}"), open.trigger.start + before.len())
            }
            _ => {
                let (range, text) = replacement(&value, cursor, &open.trigger, &written);
                let caret = range.start + text.len();
                (range, text, caret)
            }
        };
        self.editor.update(cx, |editor, cx| {
            editor.set_selected_range(range, cx);
            editor.replace(text, window, cx);
            editor.set_selected_range(caret..caret, cx);
        });
        // The Written Reference Still Ends at the Caret, So the List Stays Closed for It.
        self.completion_dismissed = Some(open.trigger.start);
        self.editor_changed(cx);
        self.completion = None;
        cx.notify();
        true
    }

    /// The open list, placed under the edited block.
    pub(crate) fn render_completion(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let open = self.completion.as_ref()?;
        let palette = self.palette;
        let tag = !matches!(open.trigger.kind, Marker::Link | Marker::Block);
        let rows = open.items.iter().enumerate().map(|(index, item)| {
            let selected = index == open.selected;
            let (glyph, hint) = match item {
                Item::Block { page, .. } => ("quote", Some(page.clone())),
                Item::Page(..) if tag => ("hash", None),
                Item::Page(..) => ("file-text", None),
                Item::Tag(_) => ("hash", None),
                Item::New(_) if tag => ("plus", Some("New Tag".to_owned())),
                Item::New(_) => ("plus", Some("New Page".to_owned())),
                Item::Function(_) => ("type", Some("Typst Function".to_owned())),
            };
            h_stack()
                .id(("complete", index))
                .gap_2()
                .px_2()
                .py_1()
                .rounded(px(3.))
                .cursor_pointer()
                .when(selected, |row| row.bg(palette.plate))
                .hover(move |row| row.bg(palette.plate))
                .child(icon(glyph, palette.muted, 13.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(ui(14.))
                        .text_color(palette.ink)
                        .child(kastalia_domain::namespace::display(item.title())),
                )
                .children(hint.map(|hint| {
                    div()
                        .flex_none()
                        .max_w(ui(120.))
                        .truncate()
                        .font_family(mono_family())
                        .text_size(ui(11.))
                        .text_color(palette.faint)
                        .child(hint)
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.run_completion(Some(index), window, cx);
                    }),
                )
        });
        Some(
            v_stack()
                .id("completion")
                .w(ui(WIDTH))
                .max_h(px(320.))
                .overflow_y_scroll()
                .p_1()
                .rounded_md()
                .bg(palette.ground)
                .border_1()
                .border_color(palette.rule)
                .shadow_lg()
                .children(rows)
                .child(
                    div()
                        .px_2()
                        .pt_1p5()
                        .pb_0p5()
                        .mt_1()
                        .border_t_1()
                        .border_color(palette.rule)
                        .text_size(ui(11.))
                        .text_color(palette.faint)
                        .child("↑↓ Move · Enter Insert · Esc Close"),
                ),
        )
    }
}

/* === Public Functions === */

/// The link, tag or block reference the caret at `cursor` is typing: an unclosed `[[` or `((` on the
/// caret's line, or a `#` at the start of the text or after whitespace followed by tag characters.
pub fn detect(text: &str, cursor: usize) -> Option<Trigger> {
    let before = text.get(..cursor)?;
    let line_start = before.rfind('\n').map_or(0, |at| at + 1);
    let line = &before[line_start..];
    if let Some(open) = line.rfind("((")
        && line.rfind("[[").is_none_or(|link| link < open)
    {
        let query = &line[open + 2..];
        if !query.contains("))") && query.chars().count() <= QUERY_LIMIT && !inside_raw(&line[..open]) {
            return Some(Trigger {
                start: line_start + open,
                query: query.to_owned(),
                kind: Marker::Block,
            });
        }
    }
    if let Some(open) = line.rfind("[[") {
        let query = &line[open + 2..];
        if !query.contains("]]") && query.chars().count() <= QUERY_LIMIT && !inside_raw(&line[..open]) {
            let start = line_start + open;
            let (start, kind) = match start.checked_sub(1).filter(|hash| text.as_bytes()[*hash] == b'#') {
                Some(hash) => (hash, Marker::BracketTag),
                None => (start, Marker::Link),
            };
            return Some(Trigger { start, query: query.to_owned(), kind });
        }
    }
    let hash = line.rfind('#')?;
    let query = &line[hash + 1..];
    let opens = line[..hash].chars().next_back().is_none_or(char::is_whitespace);
    // A Bare Tag Is a Typst Name, So Anything Else Typed After `#` Closes the List.
    let word = query.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_')) && query.chars().count() <= QUERY_LIMIT;
    (opens && word && !inside_raw(&line[..hash])).then(|| Trigger {
        start: line_start + hash,
        query: query.to_owned(),
        kind: Marker::Tag,
    })
}

/// The range of `value` to replace and the text that completes `trigger` with `title`, taking in a
/// closing `]]` already typed after the caret.
pub fn replacement(value: &str, cursor: usize, trigger: &Trigger, title: &str) -> (std::ops::Range<usize>, String) {
    let after = &value[cursor..];
    let close = match trigger.kind {
        Marker::Link | Marker::BracketTag => "]]",
        Marker::Block => "))",
        Marker::Tag => "",
    };
    let end = cursor + if !close.is_empty() && after.starts_with(close) { 2 } else { 0 };
    let text = match trigger.kind {
        // A Block Is Referenced by Its Label, as Typst References a Labelled Element; Inside a
        // Logseq Style Embed Being Typed, the Whole Embed Becomes Typst's.
        Marker::Block => match value[..trigger.start].strip_suffix("{{embed ") {
            Some(before) => {
                let end = end + if value[end..].starts_with("}}") { 2 } else { 0 };
                return (before.len()..end, kastalia_domain::markup::block_embed(title));
            }
            None => kastalia_domain::markup::block_ref(title),
        },
        Marker::Link => match value[..trigger.start].strip_suffix("{{embed ") {
            Some(before) => {
                let end = end + if value[end..].starts_with("}}") { 2 } else { 0 };
                return (before.len()..end, kastalia_domain::markup::page_embed(title));
            }
            None => format!("[[{title}]]"),
        },
        Marker::Tag => kastalia_domain::markup::tag_markup(title),
        Marker::BracketTag => kastalia_domain::markup::tag_markup(title),
    };
    (trigger.start..end, text)
}

/// The text a Typst function is written with, split where the caret goes.
pub fn call_text(name: &str) -> (String, &'static str) {
    match name {
        "link" => ("#link(\"".to_owned(), "\")[]"),
        "text" => ("#text(fill: red)[".to_owned(), "]"),
        name => (format!("#{name}["), "]"),
    }
}

/* === Private Functions === */

/// Whether text ending here is inside an open raw or math span, where nothing is a reference.
fn inside_raw(before: &str) -> bool {
    let mut escaped = false;
    let (mut raw, mut math) = (false, false);
    for letter in before.chars() {
        match letter {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '`' if !math => raw = !raw,
            '$' if !raw => math = !math,
            _ => {}
        }
    }
    raw || math
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Option<(usize, String, Marker)> {
        detect(text, text.len()).map(|trigger| (trigger.start, trigger.query, trigger.kind))
    }

    #[::core::prelude::v1::test]
    fn links_open_at_double_brackets_and_tags_at_word_starts() {
        assert_eq!(found("see [[Pro"), Some((4, "Pro".into(), Marker::Link)));
        assert_eq!(found("see [[Two Wor"), Some((4, "Two Wor".into(), Marker::Link)));
        assert_eq!(found("see [[Done]] now"), None);
        assert_eq!(found("#[[Two W"), Some((0, "Two W".into(), Marker::BracketTag)));
        assert_eq!(found("filed #proj"), Some((6, "proj".into(), Marker::Tag)));
        assert_eq!(found("#"), Some((0, "".into(), Marker::Tag)));
        assert_eq!(found("issue#12"), None, "a hash inside a word is text");
        assert_eq!(found("#done. next"), None);
        assert_eq!(found("`code [[x"), None, "raw text holds no references");
        assert_eq!(found("first line [[a\nsecond"), None, "a link stays on its line");
        assert_eq!(found("as said ((sqli"), Some((8, "sqli".into(), Marker::Block)));
        assert_eq!(found("{{embed (("), Some((8, "".into(), Marker::Block)));
        assert_eq!(found("f((x)) and [[Pa"), Some((11, "Pa".into(), Marker::Link)), "the latest opener wins");
        assert_eq!(found("f((x)) done"), None);
    }

    #[::core::prelude::v1::test]
    fn picks_write_the_reference_and_swallow_a_typed_close() {
        let link = detect("see [[Pro]] later", 9).unwrap();
        assert_eq!(replacement("see [[Pro]] later", 9, &link, "Projects"), (4..11, "[[Projects]]".into()));
        let tag = detect("filed #proj", 11).unwrap();
        assert_eq!(replacement("filed #proj", 11, &tag, "Projects"), (6..11, "#Projects".into()));
        assert_eq!(replacement("filed #proj", 11, &tag, "Big Project"), (6..11, "#tag(\"Big Project\")".into()));
        assert_eq!(replacement("filed #quo", 10, &detect("filed #quo", 10).unwrap(), "quote"), (6..10, "#tag(\"quote\")".into()));
        let bracket = detect("#[[Big", 6).unwrap();
        assert_eq!(replacement("#[[Big", 6, &bracket, "Big Project"), (0..6, "#tag(\"Big Project\")".into()));
        let block = detect("see ((dec))", 9).unwrap();
        assert_eq!(replacement("see ((dec))", 9, &block, "abc"), (4..11, "@abc".into()));
        let embed = detect("{{embed ((dec))}}", 13).unwrap();
        assert_eq!(replacement("{{embed ((dec))}}", 13, &embed, "abc"), (0..17, "#embed(<abc>)".into()));
        let page = detect("{{embed [[Pro]]}}", 13).unwrap();
        assert_eq!(replacement("{{embed [[Pro]]}}", 13, &page, "Projects"), (0..17, "#embed(\"Projects\")".into()));
    }
}
