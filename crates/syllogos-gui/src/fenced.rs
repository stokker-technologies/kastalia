/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Fenced raw blocks: a ```` ```d2 ```` block drawn as its diagram, a ```` ```drawing ```` block as its
// canvas (see `drawing`), and any other fence drawn as code
// in the monospace font. Both carry a hover Copy button (the diagram as an image, code as text) and
// a right-click menu. While a D2 block is edited, its diagram follows the text below the editor, or
// beside it in a wide window, a moment after typing pauses.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::time::Duration;

// Third Party Imports
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Caret, Outliner, key};
use crate::clipboard::{self, Copy};
use crate::components::{HoverTools, ToolButton, h_stack, v_stack};
use crate::diagram::State;
use crate::theme::{MONO, line_px, text_px, zoom};
use syllogos_domain::NodeId;
use syllogos_domain::edits::DeleteBlock;
use syllogos_domain::markup::fence;

/* === Constants === */

/// The language tag that draws a fence as a D2 diagram.
pub const D2: &str = "d2";

/// How long typing must pause before the preview draws the diagram again.
const PREVIEW_DELAY: Duration = Duration::from_millis(250);

/// The window width from which the preview sits beside the editor instead of below it.
pub const SPLIT_WIDTH: f32 = 1100.;

/// How much larger a copied diagram is than on screen, so it stays sharp where it is pasted.
const COPY_SCALE: f32 = 2.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/// What a block written as a fence shows.
#[derive(Clone, Debug)]
pub enum Fenced {
    Diagram(String),
    Drawing(String),
    Code { language: String, body: String },
}

/* === Traits === */

/* === Implementations === */

impl Fenced {
    /// How `content` is drawn when it is a fenced raw block.
    pub fn of(content: &str) -> Option<Self> {
        let fence = fence(content)?;
        Some(match fence.language {
            D2 => Self::Diagram(fence.body.to_owned()),
            syllogos_ink::LANGUAGE => Self::Drawing(fence.body.to_owned()),
            language => Self::Code {
                language: language.to_owned(),
                body: fence.body.to_owned(),
            },
        })
    }
}

impl Outliner {
    /// A fenced block that is not being edited.
    pub(crate) fn render_fenced(&self, id: NodeId, fenced: Fenced, cx: &mut Context<Self>) -> AnyElement {
        match fenced {
            Fenced::Diagram(source) => self.render_diagram(id, source, cx),
            Fenced::Drawing(body) => self.render_drawing(id, body, cx),
            Fenced::Code { language, body } => self.render_code(id, language, body, cx),
        }
    }

    /// The editor of a D2 block with the diagram of its text, below it or beside it.
    pub(crate) fn render_diagram_editor(&self, editor: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let Some(source) = self.preview.clone() else { return editor };
        let preview = self.render_preview(&source, cx);
        if self.wide && self.right.is_empty() {
            h_stack()
                .w_full()
                .items_start()
                .gap_4()
                .child(div().flex_1().min_w_0().child(editor))
                .child(div().flex_1().min_w_0().child(preview))
                .into_any_element()
        } else {
            v_stack().w_full().gap_2().child(editor).child(preview).into_any_element()
        }
    }

    /// Follows the editor's text: the slash palette filters, a D2 block's preview draws it once
    /// typing pauses, and Enter writes a new line inside any fence instead of starting a new block.
    pub(crate) fn editor_changed(&mut self, cx: &mut Context<Self>) {
        let (value, cursor) = {
            let editor = self.editor.read(cx);
            (editor.value().to_string(), editor.cursor())
        };
        let fenced = fence(&value);
        let in_fence = fenced.is_some();
        self.follow_slash(&value, cursor.min(value.len()), in_fence);
        self.editor.update(cx, |editor, cx| editor.set_submit_on_enter(!in_fence, cx));
        let Some(body) = fenced.filter(|fence| fence.language == D2).map(|fence| fence.body.to_owned()) else {
            self.preview = None;
            self.preview_task = None;
            return;
        };
        if self.preview.is_none() {
            self.preview = Some(body);
            cx.notify();
            return;
        }
        self.preview_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PREVIEW_DELAY).await;
            this.update(cx, |this, cx| {
                this.preview = Some(body);
                cx.notify();
            })
            .ok();
        }));
    }

    pub(crate) fn delete_block(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing == Some(block) {
            self.editing = None;
            window.focus(&self.focus, cx);
        }
        let result = self.workspace.apply(DeleteBlock { block });
        self.report(result);
        self.layout = None;
        cx.notify();
    }

    /// Puts the diagram `source` on the clipboard as an image, drawn larger than on screen.
    pub(crate) fn copy_diagram(&mut self, source: &str, cx: &mut Context<Self>) {
        let copied = match self.diagrams.ready(source) {
            Some(shown) => syllogos_diagram::png(&shown.svg, COPY_SCALE)
                .map_err(|error| error.to_string())
                .and_then(|png| clipboard::copy(Copy::Image { bytes: png, kind: "image/png".into() }, cx)),
            None => Err("The diagram is not drawn yet.".to_owned()),
        };
        match copied {
            Ok(()) => self.inform("Copied the diagram."),
            Err(error) => self.status = Some(error.into()),
        }
        cx.notify();
    }

    pub(crate) fn copy_text(&mut self, text: String, what: &str, cx: &mut Context<Self>) {
        match clipboard::copy(Copy::Text(text), cx) {
            Ok(()) => self.inform(format!("Copied the {what}.")),
            Err(error) => self.status = Some(error.into()),
        }
        cx.notify();
    }

    fn render_diagram(&self, id: NodeId, source: String, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let shown = match self.diagrams.state(&source, cx) {
            State::Ready(shown) => self.diagram_image(&shown, cx).into_any_element(),
            State::Pending => placeholder("Drawing the diagram…", cx).into_any_element(),
            State::Failed(message) => v_stack()
                .w_full()
                .gap_1()
                .child(code_box(source.clone(), String::from(D2), cx))
                .child(div().text_size(px(13.)).text_color(palette.danger).child(message))
                .into_any_element(),
        };
        let (copied, menu_source, outliner) = (source.clone(), source.clone(), cx.entity().downgrade());
        let content = div()
            .id(("diagram", key(id)))
            .w_full()
            .py_1()
            .cursor_pointer()
            .child(shown)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.edit(id, Caret::End, window, cx);
                }),
            )
            .context_menu(move |popup, _, _| {
                let (image, text, delete) = (outliner.clone(), outliner.clone(), outliner.clone());
                let (image_source, text_source) = (menu_source.clone(), menu_source.clone());
                popup
                    .item(PopupMenuItem::new("Copy Image").on_click(move |_, _, cx| {
                        image.update(cx, |this, cx| this.copy_diagram(&image_source, cx)).ok();
                    }))
                    .item(PopupMenuItem::new("Copy Source").on_click(move |_, _, cx| {
                        text.update(cx, |this, cx| this.copy_text(text_source.clone(), "diagram source", cx)).ok();
                    }))
                    .separator()
                    .item(PopupMenuItem::new("Delete").on_click(move |_, window, cx| {
                        delete.update(cx, |this, cx| this.delete_block(id, window, cx)).ok();
                    }))
            });
        HoverTools::new(("diagram-tools", key(id)), content)
            .tool(ToolButton::new("copy", "copy").on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.copy_diagram(&copied, cx);
            })))
            .into_any_element()
    }

    fn render_preview(&self, source: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        if source.trim().is_empty() {
            return placeholder("Write D2, such as a -> b", cx).into_any_element();
        }
        match self.diagrams.state(source, cx) {
            State::Ready(shown) => {
                self.last_preview.replace(Some(shown.clone()));
                self.diagram_image(&shown, cx).into_any_element()
            }
            // The Last Diagram Stays While the Next One Is Drawn, So the Preview Does Not Flicker.
            State::Pending => match self.last_preview.borrow().clone() {
                Some(shown) => div().opacity(0.6).child(self.diagram_image(&shown, cx)).into_any_element(),
                None => placeholder("Drawing the diagram…", cx).into_any_element(),
            },
            State::Failed(message) => v_stack()
                .gap_1()
                .children(self.last_preview.borrow().clone().map(|shown| div().opacity(0.4).child(self.diagram_image(&shown, cx))))
                .child(div().text_size(px(13.)).text_color(palette.danger).child(message))
                .into_any_element(),
        }
    }

    /// A drawn diagram at its own size, shrunk to fit the column without changing its shape.
    fn diagram_image(&self, shown: &crate::diagram::Shown, cx: &App) -> impl IntoElement {
        let width = shown.width * zoom(cx);
        div()
            .relative()
            .w_full()
            .max_w(px(width))
            .aspect_ratio(shown.width / shown.height.max(1.))
            .child(img(shown.image.clone()).absolute().size_full())
    }

    fn render_code(&self, id: NodeId, language: String, body: String, cx: &mut Context<Self>) -> AnyElement {
        let (copied, menu_body, outliner) = (body.clone(), body.clone(), cx.entity().downgrade());
        let content = div()
            .id(("code", key(id)))
            .w_full()
            .cursor_text()
            .child(code_box(body, language, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.edit(id, Caret::End, window, cx);
                }),
            )
            .context_menu(move |popup, _, _| {
                let (text, delete) = (outliner.clone(), outliner.clone());
                let text_body = menu_body.clone();
                popup
                    .item(PopupMenuItem::new("Copy Code").on_click(move |_, _, cx| {
                        text.update(cx, |this, cx| this.copy_text(text_body.clone(), "code", cx)).ok();
                    }))
                    .separator()
                    .item(PopupMenuItem::new("Delete").on_click(move |_, window, cx| {
                        delete.update(cx, |this, cx| this.delete_block(id, window, cx)).ok();
                    }))
            });
        HoverTools::new(("code-tools", key(id)), content)
            .tool(ToolButton::new("copy", "copy").on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.copy_text(copied.clone(), "code", cx);
            })))
            .into_any_element()
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// Code in the monospace font on a plate, its language named above it.
fn code_box(body: String, language: String, cx: &App) -> impl IntoElement {
    let palette = crate::theme::Palette::get(cx);
    v_stack()
        .w_full()
        .my_0p5()
        .px_3()
        .py_2()
        .gap_1()
        .rounded_md()
        .bg(palette.plate)
        .when(!language.is_empty(), |code| code.child(div().font_family(MONO).text_size(px(11.)).text_color(palette.faint).child(language)))
        .child(
            div()
                .font_family(MONO)
                .text_size(text_px(cx) * 0.9)
                .line_height(line_px(cx))
                .text_color(palette.ink)
                .child(if body.is_empty() { SharedString::from(" ") } else { SharedString::from(body) }),
        )
}

/// A quiet box standing in for a diagram that is not drawn yet.
fn placeholder(text: &'static str, cx: &App) -> impl IntoElement {
    let palette = crate::theme::Palette::get(cx);
    div()
        .w_full()
        .h(px(96.))
        .my_0p5()
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .bg(palette.plate)
        .text_size(px(13.))
        .text_color(palette.faint)
        .child(text)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn d2_fences_are_diagrams_and_others_are_code() {
        assert!(matches!(Fenced::of("```d2\na -> b\n```"), Some(Fenced::Diagram(source)) if source == "a -> b"));
        assert!(matches!(Fenced::of("```rust\nfn main() {}\n```"), Some(Fenced::Code { language, .. }) if language == "rust"));
        assert!(matches!(Fenced::of("```drawing\nsize 720 240\n```"), Some(Fenced::Drawing(body)) if body == "size 720 240"));
        assert!(Fenced::of("plain text").is_none());
    }
}
