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
use gpui_kit::component::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, Route};
use crate::components::{h_stack, label, v_stack};
use crate::settings::Choice;
use crate::sidebar::NAVIGATION;
use crate::theme::{MONO, Palette, SLAB, ui};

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
pub fn open(
    window: &mut Window, cx: &mut App, title: impl Into<SharedString>, body: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
) {
    let title: SharedString = title.into();
    window.open_dialog(cx, move |dialog, window, cx| {
        dialog
            .title(div().font_family(SLAB).text_size(ui(20.)).font_weight(FontWeight::SEMIBOLD).child(title.clone()))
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
            .w(px(440.))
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

/// The Settings dialog: personal, app-level settings (theme, text size, sidebar, PDF export and updates). Graph settings
/// live in Manage Graphs. Every change is saved to `settings.toml` at once.
pub fn settings(window: &mut Window, cx: &mut App, outliner: WeakEntity<Outliner>) {
    open(window, cx, "Settings", move |_, cx| {
        let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
        let this = entity.read(cx);
        let palette = this.palette;
        let theme = this.settings.theme.clone();
        let names: Vec<String> = this.themes.iter().map(|theme| theme.name.clone()).collect();
        let hidden = this.settings.hidden.clone();
        let right = this.settings.right_sidebar;
        let template = this.settings.export_template.clone();
        let templates = this.export_templates();
        let zoom = crate::theme::zoom(cx);
        let section = |title: &'static str| div().pt_2().child(label(title, &palette));
        let choices =
            std::iter::once(("System".to_owned(), Choice::System)).chain(names.into_iter().map(|name| (name.clone(), Choice::Named(name))));
        v_stack()
            .gap_2()
            .text_size(ui(14.))
            .child(section("Appearance"))
            .child(h_stack().flex_wrap().gap_2().children(choices.enumerate().map(|(index, (name, choice))| {
                let (outliner, selected) = (entity.downgrade(), choice == theme);
                Button::new(("theme", index)).label(name).small().outline().selected(selected).on_click(move |_, window, cx| {
                    let choice = choice.clone();
                    outliner.update(cx, |this, cx| this.set_theme(choice, window, cx)).ok();
                })
            })))
            .child(section("Text Size"))
            .child(
                h_stack()
                    .gap_2()
                    .child(Button::new("zoom-out").label("A−").small().outline().on_click({
                        let outliner = entity.downgrade();
                        move |_, window, cx| {
                            outliner
                                .update(cx, |this, cx| this.set_zoom(crate::theme::zoom(cx) - crate::theme::ZOOM_STEP, window, cx))
                                .ok();
                        }
                    }))
                    .child(
                        div().w(px(56.)).flex().justify_center().font_family(MONO).text_size(ui(13.)).child(format!("{:.0}%", zoom * 100.)),
                    )
                    .child(Button::new("zoom-in").label("A+").small().outline().on_click({
                        let outliner = entity.downgrade();
                        move |_, window, cx| {
                            outliner
                                .update(cx, |this, cx| this.set_zoom(crate::theme::zoom(cx) + crate::theme::ZOOM_STEP, window, cx))
                                .ok();
                        }
                    }))
                    .child(Button::new("zoom-reset").label("Reset").small().ghost().on_click({
                        let outliner = entity.downgrade();
                        move |_, window, cx| {
                            outliner.update(cx, |this, cx| this.set_zoom(1., window, cx)).ok();
                        }
                    })),
            )
            .child(section("Sidebar"))
            .children(NAVIGATION.iter().map(|&(key, title, ..)| {
                let outliner = entity.downgrade();
                Checkbox::new(SharedString::from(format!("show-{key}")))
                    .label(format!("Show {title}"))
                    .checked(!hidden.contains(key))
                    .on_click(move |_, _, cx| {
                        outliner.update(cx, |this, cx| this.toggle_hidden(key, cx)).ok();
                    })
            }))
            .child({
                let outliner = entity.downgrade();
                Checkbox::new("right-sidebar").label("Open the Right Sidebar").checked(right).on_click(move |_, _, cx| {
                    outliner.update(cx, |this, cx| this.toggle_right(cx)).ok();
                })
            })
            .child(section("PDF Export"))
            .child(
                h_stack().flex_wrap().gap_2().children(
                    std::iter::once(("Default".to_owned(), None))
                        .chain(templates.iter().map(|name| (name.clone(), Some(name.clone()))))
                        .enumerate()
                        .map(|(index, (name, choice))| {
                            let (outliner, selected) = (entity.downgrade(), choice == template);
                            Button::new(("export-template", index)).label(name).small().outline().selected(selected).on_click(
                                move |_, _, cx| {
                                    let choice = choice.clone();
                                    outliner.update(cx, |this, cx| this.set_export_template(choice, cx)).ok();
                                },
                            )
                        }),
                ),
            )
            .when_some(template.filter(|name| !templates.contains(name)), |stack, name| {
                stack.child(div().text_size(px(13.)).text_color(palette.danger).child(format!(
                    "The template {name} is no longer in the templates folder, so exports will fail until another is chosen."
                )))
            })
            .child(
                h_stack()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.))
                            .text_color(palette.muted)
                            .child("Templates are Typst files, or folders with a template.typ, in the templates folder."),
                    )
                    .child(Button::new("open-templates").label("Open Templates Folder").small().outline().on_click({
                        let outliner = entity.downgrade();
                        move |_, _, cx| {
                            outliner.update(cx, |this, cx| this.open_templates_folder(cx)).ok();
                        }
                    })),
            )
            .child(section("Graphs"))
            .child(
                h_stack()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .text_size(ui(13.))
                            .text_color(palette.muted)
                            .child("Each graph's settings, the default graph and the graph library are in Manage Graphs."),
                    )
                    .child(Button::new("manage-graphs").label("Manage Graphs…").small().outline().on_click({
                        let outliner = entity.downgrade();
                        move |_, window, cx| {
                            window.close_dialog(cx);
                            outliner.update(cx, |this, cx| this.navigate(Route::Graphs, window, cx)).ok();
                        }
                    })),
            )
            .child(section("Updates"))
            .child(crate::updates::settings_section(&entity, &palette, cx))
            .into_any_element()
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
