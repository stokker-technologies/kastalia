/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The toolbar of the code box, in the same strip and buttons as an open drawing's, so every
// editable block offers its tools alike.
//
// It holds only what the code itself cannot say. A D2 diagram's layout engine, direction, theme
// and sketch style are D2 (`vars: { d2-config: … }` and `direction`), so they are written in the
// source, not picked here; nothing in the bar writes text into the editor. For a diagram the bar
// has Align, which places the figure across its column (a block setting, see `figure`), Export,
// Expand, which shows the diagram on its full-screen board, and Help, a short guide to the syntax
// with a link to the D2 tour. Every code box ends with Done, which stops editing as Escape does.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::board;
use crate::components::{ToolButton, h_stack, v_stack};
use crate::theme::{mono_family, ui};
use kastalia_diagram::starter::{GUIDE, TOUR};
use kastalia_domain::markup::DIAGRAM;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    /// Opens or closes the D2 guide under the toolbar.
    fn toggle_d2_help(&mut self, cx: &mut Context<Self>) {
        if let Some(coding) = &mut self.code_box.open {
            coding.help = !coding.help;
            cx.notify();
        }
    }

    /// Stops editing the code box's block, keeping what was written, as Escape does.
    fn done_coding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        self.stop_editing();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The toolbar of the code box: the figure tools for a diagram, then Done.
    pub(crate) fn render_code_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + Styled + use<> {
        let palette = self.palette;
        let d2 = self.code_box.open.as_ref().filter(|coding| coding.language == DIAGRAM);
        let help = d2.is_some_and(|coding| coding.help);
        let figure = self.editing.filter(|_| d2.is_some());
        let tools = figure.map(|block| {
            let source = self.code_box.editor.read(cx).value().to_string();
            h_stack()
                .gap_0p5()
                .child(self.figure_align_button(block, cx))
                .child(self.figure_export_button(block, cx))
                .child(ToolButton::new("d2-help", "circle-question-mark").tooltip("D2 Syntax Guide").active(help).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.toggle_d2_help(cx);
                    },
                )))
                .child(board::separator(palette))
                .child(ToolButton::new("expand", "maximize-2").tooltip("Expand").on_click(cx.listener(move |this, _, window, cx| {
                    this.expand_diagram(block, source.clone(), window, cx);
                })))
                .child(board::separator(palette))
        });
        board::toolbar(palette)
            .id("code-bar")
            .test_support()
            .when_some(tools, |bar, tools| bar.child(tools))
            .child(board::done(palette, cx.listener(|this, _, window, cx| this.done_coding(window, cx))))
    }

    /// The D2 guide: a line of source and what it does, for each common construct.
    pub(crate) fn render_d2_help(&self) -> impl IntoElement + use<> {
        let palette = self.palette;
        v_stack()
            .id("d2-help-guide")
            .px_2()
            .py_1()
            .gap_0p5()
            .rounded_md()
            .border_1()
            .border_color(palette.rule)
            .bg(palette.ground)
            .text_size(ui(12.))
            .children(GUIDE.iter().map(|(source, meaning)| {
                h_stack()
                    .gap_3()
                    .child(div().w(px(200.)).flex_none().font_family(mono_family()).text_color(palette.syntax.keyword).child(*source))
                    .child(div().flex_1().text_color(palette.muted).child(*meaning))
            }))
            .child(
                h_stack().pt_1().child(
                    div()
                        .id("d2-tour")
                        .text_color(palette.link)
                        .cursor_pointer()
                        .child("Open the D2 Tour")
                        .on_click(|_, _, cx| cx.open_url(TOUR)),
                ),
            )
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
