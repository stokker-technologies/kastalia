/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Callout panels: a block written as one `#note[…]`, `#warning[…]` or other callout call shows its
// body in a panel tinted with its kind's colour, with a rule on the left and a title over the body,
// which is the kind's name unless the call gives one. The colours come from the theme, so the panel
// reads in light and dark; PDF export draws the same panel with the Typst helper of the same name.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::{Caret, Outliner, key};
use crate::components::{h_stack, icon, v_stack};
use crate::theme::ui;
use kastalia_domain::NodeId;
use kastalia_domain::markup::CalloutKind;

/* === Implementations === */

impl Outliner {
    /// `text`, a callout block's rendered body, in its panel under its title.
    pub(crate) fn render_callout(
        &self, id: NodeId, kind: CalloutKind, title: Option<String>, text: AnyElement, cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.palette;
        let color = palette.callouts.of(kind);
        let tint = color.opacity(if palette.dark { 0.14 } else { 0.10 });
        let title = title.unwrap_or_else(|| kind.title().to_owned());
        v_stack()
            .id(("callout", key(id)))
            .w_full()
            .my_0p5()
            .pl_3()
            .pr_3()
            .py_1p5()
            .gap_0p5()
            .rounded_md()
            .border_l_2()
            .border_color(color)
            .bg(tint)
            .child(
                h_stack()
                    .gap_1p5()
                    .text_size(ui(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color)
                    .cursor_text()
                    .child(icon(glyph(kind), color, 14.))
                    .child(title)
                    // The Title Is Part of the Call, So a Click on It Edits the Block.
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.edit(id, Caret::End, window, cx);
                        }),
                    ),
            )
            .child(text)
            .into_any_element()
    }
}

/* === Public Functions === */

/// The icon heading a panel of `kind`.
pub fn glyph(kind: CalloutKind) -> &'static str {
    match kind {
        CalloutKind::Note => "pencil",
        CalloutKind::Info => "info",
        CalloutKind::Tip => "lightbulb",
        CalloutKind::Success => "circle-check",
        CalloutKind::Warning => "triangle-alert",
        CalloutKind::Danger => "octagon-alert",
        CalloutKind::Example => "flask-conical",
        CalloutKind::Question => "circle-question-mark",
    }
}
