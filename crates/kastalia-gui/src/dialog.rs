/* ***
 *
 * kastalia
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
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

// Local Imports
use crate::components::{h_stack, v_stack};
use crate::theme::{MONO, Palette, SLAB, ui};

/* === Constants === */

/// The width of an ordinary dialog.
const DIALOG_WIDTH: f32 = 440.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Opens a modal dialog titled `title` whose body `body` builds. The body runs again whenever the
/// dialog redraws, so it should only read state, never create it.
pub fn open(
    window: &mut Window, cx: &mut App, title: impl Into<SharedString>, body: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
) {
    open_sized(window, cx, title, DIALOG_WIDTH, body);
}

/// Opens a modal dialog like [`open`], `width` pixels wide, for dialogs with more to show, such as
/// Settings and its tabs.
pub fn open_sized(
    window: &mut Window, cx: &mut App, title: impl Into<SharedString>, width: f32,
    body: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
) {
    let title: SharedString = title.into();
    window.open_dialog(cx, move |dialog, window, cx| {
        dialog
            .title(div().font_family(SLAB).text_size(ui(20.)).font_weight(FontWeight::SEMIBOLD).child(title.clone()))
            .w(px(width))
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

/// Asks before an action that removes something, such as deleting a page: the dialog says what will
/// happen in `paragraphs`, and only its `action` button, styled as dangerous, goes ahead. Cancel, Esc
/// and a click outside leave everything as it was.
pub fn confirm(
    window: &mut Window, cx: &mut App, title: impl Into<SharedString>, paragraphs: Vec<SharedString>, action: impl Into<SharedString>,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
) {
    let (title, action): (SharedString, SharedString) = (title.into(), action.into());
    let on_confirm = std::rc::Rc::new(on_confirm);
    window.open_dialog(cx, move |dialog, _, cx| {
        let palette = Palette::get(cx);
        let on_confirm = on_confirm.clone();
        dialog
            .title(div().font_family(SLAB).text_size(ui(20.)).font_weight(FontWeight::SEMIBOLD).child(title.clone()))
            .w(px(DIALOG_WIDTH))
            .overlay(true)
            .overlay_closable(true)
            .keyboard(true)
            .child(v_stack().gap_2().text_size(ui(14.)).children(paragraphs.iter().enumerate().map(|(index, paragraph)| {
                div().when(index > 0, |text| text.text_size(ui(13.)).text_color(palette.muted)).child(paragraph.clone())
            })))
            .footer(
                h_stack()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("confirm-cancel").label("Cancel").small().outline().on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(Button::new("confirm-action").label(action.clone()).small().danger().on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        on_confirm(window, cx);
                    })),
            )
    });
}

/// The About dialog: the theme pack's logo and name, version, licence and links.
pub fn about(window: &mut Window, cx: &mut App) {
    let pack = crate::pack::Pack::get(cx);
    open(window, cx, format!("About {}", pack.name()), move |_, cx| {
        let palette = Palette::get(cx);
        let link = |label: &'static str, url: &'static str| {
            div().id(label).text_color(palette.link).cursor_pointer().child(label).on_click(move |_, _, cx| cx.open_url(url))
        };
        let logo = pack.logo(crate::pack::Treatment::Transparent, palette.dark);
        v_stack()
            .gap_2()
            .text_size(ui(14.))
            .children(logo.map(|logo| img(logo).size(ui(64.))))
            .child(div().child("A desktop outliner for linked notes, by Stokker Technologies."))
            .child(
                div()
                    .font_family(MONO)
                    .text_size(ui(12.))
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
