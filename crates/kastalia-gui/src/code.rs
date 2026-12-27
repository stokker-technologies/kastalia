/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The code box: a fence block edited in a highlighted code editor instead of the block's text area.
//
// While a fence is edited, its body is in gpui-kit's code editor, highlighted for its language as it
// changes, under a caption naming the language; the fence lines themselves are not shown. Every
// change is mirrored into the block editor as the whole fence text, so committing, undo, the D2
// preview and leaving the block work exactly as for any other block. Tab indents inside the box, and
// at the very start of the code it indents the block, as Shift+Tab outdents it; Escape selects the
// block; Up on the first line and Down on the last line move to the neighbouring blocks. In a D2 diagram
// Enter always writes a new line, and Done or Escape ends editing. In any other fence Enter at the very
// end of the code ends the block and starts a new one below; anywhere else it writes a new line, as
// Ctrl+Enter and Shift+Enter always do. The box is as tall as its code, with no empty room under the
// last line, so it never scrolls up and down.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Editor, EditorState, Enter, Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Caret, Outliner};
use crate::components::{h_stack, v_stack};
use crate::theme::{line_px, mono_family, text_px, ui};
use kastalia_domain::markup::{DIAGRAM, fence};

/* === Constants === */

/// The fewest lines the box shows: one, so a one-line fence such as a file block's is one line
/// tall; past it the box grows with its code.
const MIN_LINES: usize = 1;

/// The editor's own vertical padding, in pixels.
const PADDING: f32 = 16.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The code box fence blocks are edited in.
pub struct CodeBox {
    /// The editor the edited fence uses, `plain` or `query`.
    pub(crate) editor: Entity<EditorState>,

    /// The editor for every fence but queries, and the one for queries, with the query highlighter.
    pub(crate) plain: Entity<EditorState>,
    pub(crate) query: Entity<EditorState>,

    /// The fence being edited, while one is.
    pub(crate) open: Option<Coding>,
    pub(crate) language: Entity<InputState>,

    /// Holds the box, so focus inside it, its toolbar's menus included, keeps it editing.
    pub(crate) focus: FocusHandle,
}

/// The fence being edited in the code box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Coding {
    pub language: String,

    /// Whether the D2 guide is open under the toolbar.
    pub help: bool,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl CodeBox {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        // No Room Below the Last Line and No Wrapping, So the Box Is Exactly as Tall as Its Lines.
        let plain =
            cx.new(|cx| EditorState::new(window, cx).line_number(false).folding(false).soft_wrap(false).scroll_beyond_last_line(Some(0)));
        Self {
            editor: plain.clone(),
            plain,
            query: crate::query::code_editor(window, cx),
            open: None,
            language: cx.new(|cx| InputState::new(window, cx).placeholder("Language")),
            focus: cx.focus_handle(),
        }
    }
}

impl Coding {
    /// The bytes before the body in the fence text: the opening fence and its language.
    fn header(&self) -> usize {
        3 + self.language.len() + 1
    }

    /// The whole block text for `body`.
    fn fence(&self, body: &str) -> String {
        format!("```{}\n{body}\n```", self.language)
    }
}

impl Outliner {
    /// Moves editing of a fence block, whose text is `content`, into the code box with the caret
    /// at `offset` in that text; false when `content` is not a fence.
    pub(crate) fn start_coding(&mut self, content: &str, offset: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(fenced) = fence(content) else {
            self.code_box.open = None;
            return false;
        };
        let coding = Coding {
            language: fenced.language.to_owned(),
            help: false,
        };
        let body = fenced.body.to_owned();
        let mut caret = offset.saturating_sub(coding.header()).min(body.len());
        while !body.is_char_boundary(caret) {
            caret -= 1;
        }
        let named = coding.language.clone();
        self.code_box.language.update(cx, |field, cx| field.set_value(named, window, cx));
        self.use_code_box(&coding.language, cx);
        let language = highlighter_language(&coding.language);
        self.code_box.editor.update(cx, |code, cx| {
            code.set_highlighter(language, cx);
            code.set_value(body, window, cx);
            code.set_selected_range(caret..caret, cx);
        });
        let query = coding.language == kastalia_domain::query::LANGUAGE;
        self.code_box.open = Some(coding);
        if query {
            self.query_changed(cx);
            self.queries.suggest = None;
        }
        true
    }

    /// Follows the code box: its text is mirrored into the block editor, and leaving the box stops
    /// editing.
    pub(crate) fn on_code(&mut self, _: &Entity<EditorState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.code_box.open.is_none() {
            return;
        }
        match event {
            InputEvent::Change => {
                self.mirror_code(window, cx);
                if self.code_box.open.as_ref().is_some_and(|coding| coding.language == kastalia_domain::query::LANGUAGE) {
                    self.query_changed(cx);
                }
                self.schedule_autosave(window, cx);
            }
            InputEvent::Blur => self.left_code_box(window, cx),
            _ => {}
        }
    }

    /// Points the code box at the editor for `language`: the query editor for queries, the plain one
    /// for every other fence, moving the text across when the language changes between them.
    fn use_code_box(&mut self, language: &str, cx: &mut Context<Self>) -> bool {
        let wanted = if language == kastalia_domain::query::LANGUAGE { self.code_box.query.clone() } else { self.code_box.plain.clone() };
        let switched = wanted != self.code_box.editor;
        self.code_box.editor = wanted;
        if switched {
            cx.notify();
        }
        switched
    }

    /// Enter in the code box, before the code editor sees it: a new line anywhere in a diagram. In any
    /// other fence Enter at the very end of the code ends the block and starts a new one below; anywhere
    /// else it writes a new line, as Ctrl+Enter and Shift+Enter always do.
    fn code_enter(&mut self, action: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if self.code_box.open.is_none() || action.shift || !self.code_box.editor.focus_handle(cx).is_focused(window) {
            return;
        }
        cx.stop_propagation();
        if !action.secondary && self.query_suggest_key("enter", window, cx) {
            return;
        }
        let diagram = self.code_box.open.as_ref().is_some_and(|coding| coding.language == DIAGRAM);
        let at_end = {
            let code = self.code_box.editor.read(cx);
            let selected = code.selected_range();
            selected.is_empty() && code.cursor() >= code.value().len()
        };
        if action.secondary || diagram || !at_end {
            new_line(window, cx);
        } else {
            self.leave_code(window, cx);
        }
    }

    /// Follows the language field: the fence takes the typed language and the box highlights it.
    pub(crate) fn on_code_language(&mut self, _: &Entity<InputState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(coding) = &mut self.code_box.open else { return };
        match event {
            InputEvent::Change => {
                let typed: String = self.code_box.language.read(cx).value().chars().filter(|c| !c.is_whitespace() && *c != '`').collect();
                if typed == coding.language {
                    return;
                }
                coding.language = typed.clone();
                let before = self.code_box.editor.read(cx).value().to_string();
                if self.use_code_box(&typed, cx) {
                    self.code_box.editor.update(cx, |code, cx| code.set_value(before, window, cx));
                }
                let language = highlighter_language(&typed);
                self.code_box.editor.update(cx, |code, cx| code.set_highlighter(language, cx));
                self.queries.suggest = None;
                self.mirror_code(window, cx);
            }
            InputEvent::PressEnter { .. } => {
                let code = self.code_box.editor.clone();
                window.defer(cx, move |window, cx| code.update(cx, |code, cx| code.focus(window, cx)));
            }
            InputEvent::Blur => self.left_code_box(window, cx),
            _ => {}
        }
    }

    /// Stops editing once focus has left the code box, not when it moves between its code, its
    /// language field and its toolbar's menus.
    fn left_code_box(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let block = self.editing;
        cx.defer_in(window, move |this, window, cx| {
            let inside = this.code_box.focus.contains_focused(window, cx);
            if inside || this.palette_state.is_some() || this.code_box.open.is_none() || this.editing != block {
                return;
            }
            this.commit_text(window, cx);
            this.stop_editing();
            cx.notify();
        });
    }

    /// Ends the block and starts a new block below.
    fn leave_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mirror_code(window, cx);
        self.code_box.open = None;
        self.leave_fence(window, cx);
    }

    /// Writes the code box's text into the block editor as the whole fence.
    pub(crate) fn mirror_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(coding) = &self.code_box.open else { return };
        let (body, cursor) = {
            let code = self.code_box.editor.read(cx);
            (code.value().to_string(), code.cursor())
        };
        let text = coding.fence(&body);
        let caret = (coding.header() + cursor).min(text.len());
        self.editor.update(cx, |editor, cx| {
            editor.set_value(text, window, cx);
            editor.set_selected_range(caret..caret, cx);
        });
        self.editor_changed(cx);
        cx.notify();
    }

    /// Escape, and Up and Down at the box's first and last lines, before the code editor sees them.
    fn code_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        // Ctrl+A Selects the Code, Then, Pressed Again, Every Block on the Page, as in a Text Block.
        if keystroke.key == "a" && modifiers.secondary(cx) && !modifiers.alt && !modifiers.shift {
            let whole = {
                let code = self.code_box.editor.read(cx);
                let (value, range) = (code.value(), code.selected_range());
                value.is_empty() || (range.start == 0 && range.end >= value.len())
            };
            if whole {
                cx.stop_propagation();
                self.select_all_blocks(window, cx);
            }
            return;
        }
        // Tab and Shift+Tab With the Caret at the Very Start of the Code Indent and Outdent the Block;
        // Anywhere Else They Indent and Outdent the Code.
        if keystroke.key == "tab" && !modifiers.secondary(cx) && !modifiers.alt && self.queries.suggest.is_none() {
            let at_start = {
                let code = self.code_box.editor.read(cx);
                code.selected_range().is_empty() && code.cursor() == 0
            };
            if let Some(block) = self.editing.filter(|_| at_start) {
                cx.stop_propagation();
                self.mirror_code(window, cx);
                match modifiers.shift {
                    true => self.outdent(block, window, cx),
                    false => self.indent(block, window, cx),
                }
                return;
            }
        }
        if modifiers.modified() {
            return;
        }
        // The Query Completion List Takes Its Keys First; Enter Reaches It Through the Enter Action.
        if matches!(keystroke.key.as_str(), "up" | "down" | "tab" | "escape") && self.query_suggest_key(&keystroke.key, window, cx) {
            cx.stop_propagation();
            return;
        }
        let Some(block) = self.editing else { return };
        let (first_line, last_line) = {
            let code = self.code_box.editor.read(cx);
            let value = code.value();
            let cursor = code.cursor().min(value.len());
            (!value[..cursor].contains('\n'), !value[cursor..].contains('\n'))
        };
        match keystroke.key.as_str() {
            // Escape Leaves the Block Selected, Ready for Tab, Shift+Tab and the Other Block Keys.
            "escape" => {
                cx.stop_propagation();
                self.mirror_code(window, cx);
                self.select(block, window, cx);
            }
            "up" if first_line => {
                cx.stop_propagation();
                self.step(block, -1, Caret::End, window, cx);
            }
            "down" if last_line => {
                cx.stop_propagation();
                self.step(block, 1, Caret::Start, window, cx);
            }
            _ => {}
        }
    }

    /// The code box: the language caption and the toolbar over the highlighted editor, sized to
    /// its lines.
    pub(crate) fn render_code_editor(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let help = self.code_box.open.as_ref().is_some_and(|coding| coding.language == DIAGRAM && coding.help);
        let bar = self.render_code_bar(cx);
        let lines = self.code_box.editor.read(cx).value().split('\n').count();
        let height = line_px(cx) * lines.max(MIN_LINES) as f32 + px(PADDING);
        v_stack()
            .key_context("CodeBlock")
            .w_full()
            .my_0p5()
            .px_1()
            .py_1()
            .gap_1()
            .relative()
            .rounded_lg()
            .bg(palette.plate)
            .track_focus(&self.code_box.focus)
            .capture_key_down(cx.listener(Self::code_key))
            .capture_action(cx.listener(Self::code_enter))
            .child(
                // The Sides Share the Room the Toolbar Leaves, So It Sits in the Middle of the Box.
                h_stack()
                    .gap_1()
                    .child(
                        // In a Narrow Column the Language Gives Way, So the Toolbar Stays in the Box.
                        div().flex_1().min_w_0().child(
                            div()
                                .id("code-language")
                                .w_full()
                                .max_w(px(120.))
                                .cursor_text()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.code_box.language.update(cx, |field, cx| field.focus(window, cx));
                                    }),
                                )
                                .font_family(mono_family())
                                .text_size(ui(11.))
                                .text_color(palette.faint)
                                .child(Input::new(&self.code_box.language).appearance(false).small().px_2().py_0()),
                        ),
                    )
                    .child(bar.flex_none())
                    .child(div().flex_1()),
            )
            .when(help, |code| code.child(self.render_d2_help()))
            .child(
                Editor::new(&self.code_box.editor)
                    .appearance(false)
                    .h(height)
                    .font_family(mono_family())
                    .text_size(text_px(cx) * 0.9)
                    .line_height(line_px(cx)),
            )
            .when_some(self.render_query_suggest(cx), |code, list| {
                code.child(deferred(div().absolute().top_full().left_0().child(list)).with_priority(1))
            })
            .into_any_element()
    }
}

/* === Public Functions === */

/// Writes a new line at the caret of the focused text field, as Shift+Enter does, keeping the code
/// editor's indentation.
pub(crate) fn new_line(window: &mut Window, cx: &mut App) {
    window.dispatch_action(Box::new(Enter { secondary: false, shift: true }), cx);
}

/* === Private Functions === */

/// The highlighter language of a fence language: the query language, a grammar, or plain text.
fn highlighter_language(language: &str) -> &'static str {
    match language {
        kastalia_domain::query::LANGUAGE => kastalia_domain::query::LANGUAGE,
        other => crate::syntax::grammar(other).unwrap_or("text"),
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn fences_round_trip_through_the_code_box() {
        let coding = Coding { language: "d2".into(), help: false };
        assert_eq!(coding.header(), 6);
        assert_eq!(coding.fence("a -> b"), "```d2\na -> b\n```");
        assert_eq!(&coding.fence("a -> b")[coding.header()..][..6], "a -> b");
    }
}
