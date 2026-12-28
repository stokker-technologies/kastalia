/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Formatting while a block is edited, so nobody has to type Typst to use it. Shortcuts and the
// toolbar over a selection wrap it in the markup for bold, italic, strikethrough, highlight,
// underline or a link, and unwrap it when it already is; Markdown habits typed or pasted, such as
// `**x**`, `~~x~~`, `==x==` and `[label](url)`, turn into their Kastalia form as they complete. The
// stored text stays Typst markup, which the block shows once it is no longer edited.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::ops::Range;

// Third Party Imports
use gpui_kit::component::input::TextareaState;
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::components::{h_stack, icon};
use crate::theme::Palette;
use kastalia_domain::markup::{self, PrefixKind};
use kastalia_ink::Mark;

/* === Constants === */

/* === Macros === */

gpui_kit::actions!(kastalia, [ToggleBold, ToggleItalic, ToggleStrikethrough, ToggleHighlight, ToggleUnderline, InsertLink]);

/* === Type Aliases === */

/* === Structs === */

/// The toolbar over the edited block's selection. It follows the editor itself, so selecting text
/// redraws the toolbar alone, not the outline.
pub struct FormatBar {
    editor: Entity<TextareaState>,
    _observe: Subscription,
}

/* === Enums === */

/// A way to format the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Bold,
    Italic,
    Strikethrough,
    Highlight,
    Underline,
    Link,
}

/* === Traits === */

/* === Implementations === */

impl Format {
    const ALL: [Self; 6] = [Self::Bold, Self::Italic, Self::Strikethrough, Self::Highlight, Self::Underline, Self::Link];

    /// The markup written before and after the selection.
    pub fn markers(self) -> (&'static str, &'static str) {
        match self {
            Self::Bold => ("*", "*"),
            Self::Italic => ("_", "_"),
            Self::Strikethrough => ("#strike[", "]"),
            Self::Highlight => ("#highlight[", "]"),
            Self::Underline => ("#underline[", "]"),
            Self::Link => ("#link(\"\")[", "]"),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Bold => "bold",
            Self::Italic => "italic",
            Self::Strikethrough => "strikethrough",
            Self::Highlight => "highlighter",
            Self::Underline => "underline",
            Self::Link => "link",
        }
    }

    /// The mark that formats a part of a drawing's text box alike; none for what only a block has.
    fn mark(self) -> Option<Mark> {
        match self {
            Self::Bold => Some(Mark::Bold),
            Self::Italic => Some(Mark::Italic),
            Self::Underline => Some(Mark::Underline),
            Self::Strikethrough => Some(Mark::Strike),
            Self::Highlight | Self::Link => None,
        }
    }

    fn action(self) -> Box<dyn Action> {
        match self {
            Self::Bold => Box::new(ToggleBold),
            Self::Italic => Box::new(ToggleItalic),
            Self::Strikethrough => Box::new(ToggleStrikethrough),
            Self::Highlight => Box::new(ToggleHighlight),
            Self::Underline => Box::new(ToggleUnderline),
            Self::Link => Box::new(InsertLink),
        }
    }
}

impl FormatBar {
    pub fn new(editor: Entity<TextareaState>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&editor, |_, _, cx| cx.notify());
        Self { editor, _observe: observe }
    }
}

impl Render for FormatBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editor = self.editor.read(cx);
        let selected = !editor.selected_range().is_empty() && markup::fence(&editor.value()).is_none();
        if !selected {
            return div().into_any_element();
        }
        let palette = Palette::get(cx);
        h_stack()
            .id("format-bar")
            .gap_0p5()
            .p_0p5()
            .rounded_md()
            .bg(palette.ground)
            .border_1()
            .border_color(palette.rule)
            .shadow_md()
            .children(Format::ALL.into_iter().map(move |format| {
                div()
                    .id(format.icon())
                    .p_1()
                    .rounded(px(3.))
                    .cursor_pointer()
                    .hover(move |button| button.bg(palette.plate))
                    .child(icon(format.icon(), palette.muted, 15.))
                    // A Press Keeps the Editor Focused, So the Selection Stays and the Action Reaches the Block.
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        cx.stop_propagation();
                        window.prevent_default();
                        window.dispatch_action(format.action(), cx);
                    })
            }))
            .into_any_element()
    }
}

impl Outliner {
    /// The formatting actions, handled while a block or a text box of a drawing is edited.
    pub(crate) fn format_actions(&self, root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &ToggleBold, window, cx| this.format(Format::Bold, window, cx)))
            .on_action(cx.listener(|this, _: &ToggleItalic, window, cx| this.format(Format::Italic, window, cx)))
            .on_action(cx.listener(|this, _: &ToggleStrikethrough, window, cx| this.format(Format::Strikethrough, window, cx)))
            .on_action(cx.listener(|this, _: &ToggleHighlight, window, cx| this.format(Format::Highlight, window, cx)))
            .on_action(cx.listener(|this, _: &ToggleUnderline, window, cx| this.format(Format::Underline, window, cx)))
            .on_action(cx.listener(|this, _: &InsertLink, window, cx| this.format(Format::Link, window, cx)))
    }

    /// Wraps the edited block's selection in `format`'s markup, or unwraps it when it already is. While a
    /// text box of a drawing is edited or selected, formats that instead.
    pub(crate) fn format(&mut self, format: Format, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_none()
            && let Some(mark) = format.mark()
            && self.mark_text(mark, cx)
        {
            return;
        }
        if self.editing.is_none() || self.code_box.open.is_some() || self.in_fence(cx) {
            return;
        }
        let (value, selection) = {
            let editor = self.editor.read(cx);
            let value = editor.value().to_string();
            let range = editor.selected_range();
            let selection = range.start.min(value.len())..range.end.min(value.len());
            (value, selection)
        };
        let (text, selected) = match format {
            Format::Link => link(&value, selection),
            format => toggle(&value, selection, format.markers()),
        };
        self.replace_text(&value, text, selected, window, cx);
    }

    /// Gives the edited block the block markup `wanted`, such as `== ` or `+ `, or takes it away
    /// when the block already has it.
    pub(crate) fn set_prefix(&mut self, wanted: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (value, cursor) = {
            let editor = self.editor.read(cx);
            (editor.value().to_string(), editor.cursor().min(editor.value().len()))
        };
        let (text, caret) = prefixed(&value, cursor, wanted);
        self.replace_text(&value, text, caret..caret, window, cx);
    }

    /// Turns a Markdown habit just typed into its Kastalia form, keeping the caret after it.
    pub(crate) fn convert_habit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (value, cursor, selected) = {
            let editor = self.editor.read(cx);
            (editor.value().to_string(), editor.cursor().min(editor.value().len()), !editor.selected_range().is_empty())
        };
        if selected || value.len() <= self.typed_len || markup::fence(&value).is_some() || !value.is_char_boundary(cursor) {
            return;
        }
        let Some((range, replacement)) = markup::habit_before(&value, cursor) else { return };
        // The Space That Ends a Tag Stays Before the Caret.
        let caret = range.start + replacement.len() + (cursor - range.end);
        self.editor.update(cx, |editor, cx| {
            editor.set_selected_range(range, cx);
            editor.replace(replacement, window, cx);
            editor.set_selected_range(caret..caret, cx);
        });
    }

    /// Writes `text` in place of the editor's `value`, changing only the bytes that differ so one
    /// undo takes it back, and selects `selected`.
    pub(crate) fn replace_text(&mut self, value: &str, text: String, selected: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let common_start = value.bytes().zip(text.bytes()).take_while(|(left, right)| left == right).count();
        let common_end =
            value[common_start..].bytes().rev().zip(text[common_start..].bytes().rev()).take_while(|(left, right)| left == right).count();
        let (mut start, mut old_end, mut new_end) = (common_start, value.len() - common_end, text.len() - common_end);
        while !value.is_char_boundary(start) || !text.is_char_boundary(start) {
            start -= 1;
        }
        while !value.is_char_boundary(old_end) || !text.is_char_boundary(new_end) {
            old_end += 1;
            new_end += 1;
        }
        let inserted = text[start..new_end].to_owned();
        self.editor.update(cx, |editor, cx| {
            editor.set_selected_range(start..old_end, cx);
            editor.replace(inserted, window, cx);
            editor.set_selected_range(selected, cx);
        });
        self.editor_changed(cx);
        cx.notify();
    }

    /// Pasted plain text with its Markdown habits in Kastalia's form; `None` when nothing changes.
    pub(crate) fn pasted_habits(text: &str) -> Option<String> {
        let converted = markup::from_habits(text);
        (converted != text).then_some(converted)
    }
}

/* === Public Functions === */

/// `value` with `selection` wrapped in `markers`, or unwrapped when the markers already surround it,
/// and the range the selection then covers. An empty selection gets empty markers with the caret
/// between them. Spaces at the selection's edges stay outside the markers.
pub fn toggle(value: &str, selection: Range<usize>, (open, close): (&str, &str)) -> (String, Range<usize>) {
    let selected = &value[selection.clone()];
    let start = selection.start + (selected.len() - selected.trim_start().len());
    let end = (selection.end - (selected.len() - selected.trim_end().len())).max(start);
    let around = value[..start].ends_with(open) && value[end..].starts_with(close);
    if around && start < end {
        let text = format!("{}{}{}", &value[..start - open.len()], &value[start..end], &value[end + close.len()..]);
        return (text, start - open.len()..end - open.len());
    }
    let inner = &value[start..end];
    if inner.len() >= open.len() + close.len() && inner.starts_with(open) && inner.ends_with(close) {
        let text = format!("{}{}{}", &value[..start], &inner[open.len()..inner.len() - close.len()], &value[end..]);
        return (text, start..end - open.len() - close.len());
    }
    let text = format!("{}{open}{inner}{close}{}", &value[..start], &value[end..]);
    (text, start + open.len()..end + open.len())
}

/// `value` with `selection` made a link: a selected web address links to itself with the caret in
/// its label, any other text becomes the label with the caret where the address goes.
pub fn link(value: &str, selection: Range<usize>) -> (String, Range<usize>) {
    let selected = value[selection.clone()].trim();
    let (before, after) = (&value[..selection.start], &value[selection.end..]);
    if selected.starts_with("https://") || selected.starts_with("http://") {
        let text = format!("{before}#link(\"{selected}\")[]{after}");
        let caret = before.len() + "#link(\"\")[".len() + selected.len();
        return (text, caret..caret);
    }
    let text = format!("{before}#link(\"\")[{selected}]{after}");
    let caret = before.len() + "#link(\"".len();
    (text, caret..caret)
}

/// `value` opening with the block markup `wanted` in place of any it had, or with none when it
/// already had `wanted`, and where the caret at `cursor` moves.
pub fn prefixed(value: &str, cursor: usize, wanted: &str) -> (String, usize) {
    let current = markup::prefix(value).map_or(0, |prefix| prefix.len);
    let rest = &value[current..];
    let same = current > 0 && &value[..current] == wanted;
    let added = if same { "" } else { wanted };
    let text = format!("{added}{rest}");
    let caret = (cursor.saturating_sub(current) + added.len()).min(text.len());
    (text, caret)
}

/// How much larger than body text a block with this heading level is set.
pub fn heading_scale(text: &str) -> f32 {
    match markup::prefix(text).map(|prefix| prefix.kind) {
        Some(PrefixKind::Heading(1)) => 1.6,
        Some(PrefixKind::Heading(2)) => 1.35,
        Some(PrefixKind::Heading(3)) => 1.15,
        _ => 1.,
    }
}

/// Whether a block with this text is a heading, set bold.
pub fn is_heading(text: &str) -> bool {
    matches!(markup::prefix(text).map(|prefix| prefix.kind), Some(PrefixKind::Heading(_)))
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn selections_wrap_and_unwrap() {
        assert_eq!(toggle("say hello now", 4..9, ("*", "*")), ("say *hello* now".into(), 5..10));
        assert_eq!(toggle("say *hello* now", 5..10, ("*", "*")), ("say hello now".into(), 4..9));
        assert_eq!(toggle("say *hello* now", 4..11, ("*", "*")), ("say hello now".into(), 4..9));
        assert_eq!(toggle("say hello now", 3..10, ("#strike[", "]")), ("say #strike[hello] now".into(), 12..17));
        assert_eq!(toggle("ab", 1..1, ("_", "_")), ("a__b".into(), 2..2));
    }

    #[::core::prelude::v1::test]
    fn links_take_the_selection_as_label_or_address() {
        assert_eq!(link("see docs", 4..8), ("see #link(\"\")[docs]".into(), 11..11));
        assert_eq!(link("at https://a.b", 3..14), ("at #link(\"https://a.b\")[]".into(), 24..24));
    }

    #[::core::prelude::v1::test]
    fn block_markup_replaces_or_toggles_off() {
        assert_eq!(prefixed("Plans", 2, "= "), ("= Plans".into(), 4));
        assert_eq!(prefixed("= Plans", 4, "== "), ("== Plans".into(), 5));
        assert_eq!(prefixed("== Plans", 5, "== "), ("Plans".into(), 2));
        assert_eq!(prefixed("+ item", 0, "= "), ("= item".into(), 2));
        assert_eq!(heading_scale("= Big"), 1.6);
        assert!(is_heading("=== x") && !is_heading("x"));
    }
}
