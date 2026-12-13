/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Modal dialogs: a dimmed overlay, a titled card, and a Close button; Esc and a click outside close it too.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::component::button::Button;
use gpui_kit::component::{Sizable as _, WindowExt as _};
use gpui_kit::*;

// Local Imports
use crate::components::{h_stack, v_stack};
use crate::theme::{MONO, Palette, SLAB};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Opens a modal dialog titled `title` whose body `body` builds. The body runs again whenever the
/// dialog redraws, so it should only read state, never create it.
pub fn open(window: &mut Window, cx: &mut App, title: &'static str, body: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) {
    window.open_dialog(cx, move |dialog, window, cx| {
        dialog
            .title(div().font_family(SLAB).text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(title))
            .w(px(440.))
            .overlay(true)
            .overlay_closable(true)
            .keyboard(true)
            .child(body(window, cx))
            .footer(
                h_stack()
                    .w_full()
                    .justify_end()
                    .child(Button::new("dialog-close").label("Close").small().outline().on_click(|_, window, cx| window.close_dialog(cx))),
            )
    });
}

/// The About dialog: name, version, licence and links.
pub fn about(window: &mut Window, cx: &mut App) {
    open(window, cx, "About Syllogos", |_, cx| {
        let palette = Palette::get(cx);
        let link = |label: &'static str, url: &'static str| {
            div().id(label).text_color(palette.link).cursor_pointer().child(label).on_click(move |_, _, cx| cx.open_url(url))
        };
        v_stack()
            .gap_2()
            .text_size(px(14.))
            .child(div().child("A desktop outliner for linked notes, by Stokker Technologies."))
            .child(
                div()
                    .font_family(MONO)
                    .text_size(px(12.))
                    .text_color(palette.muted)
                    .child(format!("Version {} · Apache-2.0", env!("CARGO_PKG_VERSION"))),
            )
            .child(
                h_stack()
                    .gap_4()
                    .pt_1()
                    .child(link("Source", env!("CARGO_PKG_REPOSITORY")))
                    .child(link("Licence", "https://www.apache.org/licenses/LICENSE-2.0")),
            )
            .into_any_element()
    });
}

/* === Private Functions === */

/* === Tests === */
