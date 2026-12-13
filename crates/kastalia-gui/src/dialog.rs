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
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, Route};
use crate::components::{h_stack, icon, label, v_stack};
use crate::settings::Choice;
use crate::sidebar::NAVIGATION;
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
pub fn open(
    window: &mut Window, cx: &mut App, title: impl Into<SharedString>, body: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
) {
    let title: SharedString = title.into();
    window.open_dialog(cx, move |dialog, window, cx| {
        dialog
            .title(div().font_family(SLAB).text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(title.clone()))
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

/// The Settings dialog: theme, sidebar, graphs and updates. Every change is saved to `settings.toml` at once.
pub fn settings(window: &mut Window, cx: &mut App, outliner: WeakEntity<Outliner>) {
    open(window, cx, "Settings", move |_, cx| {
        let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
        let this = entity.read(cx);
        let palette = this.palette;
        let theme = this.settings.theme.clone();
        let names: Vec<String> = this.themes.iter().map(|theme| theme.name.clone()).collect();
        let hidden = this.settings.hidden.clone();
        let right = this.settings.right_sidebar;
        let graph = this.graph_name.clone();
        let library = this.library();
        let zoom = crate::theme::zoom(cx);
        let graphs: Vec<(String, bool)> =
            this.registry.graphs.iter().map(|entry| (entry.name.clone(), this.registry.is_default(&entry.name))).collect();
        let section = |title: &'static str| div().pt_2().child(label(title, &palette));
        let choices =
            std::iter::once(("System".to_owned(), Choice::System)).chain(names.into_iter().map(|name| (name.clone(), Choice::Named(name))));
        v_stack()
            .gap_2()
            .text_size(px(14.))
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
                        div().w(px(56.)).flex().justify_center().font_family(MONO).text_size(px(13.)).child(format!("{:.0}%", zoom * 100.)),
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
            .child(section("Graphs"))
            .child(div().text_size(px(13.)).text_color(palette.muted).child("Star the graph to open on start."))
            .children(graphs.into_iter().map(|(name, default)| {
                let outliner = entity.downgrade();
                let target = name.clone();
                h_stack()
                    .id(SharedString::from(format!("default-{name}")))
                    .gap_2()
                    .cursor_pointer()
                    .child(icon(if default { "star-fill" } else { "star" }, if default { palette.bronze } else { palette.faint }, 14.))
                    .child(name)
                    .on_click(move |_, _, cx| {
                        outliner.update(cx, |this, cx| this.set_default_graph(&target, cx)).ok();
                    })
            }))
            .child(section("Graph Library"))
            .child(
                h_stack()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(MONO)
                            .text_size(px(12.))
                            .text_color(palette.muted)
                            .child(library.display().to_string()),
                    )
                    .child(Button::new("choose-library").label("Choose…").small().outline().on_click({
                        let outliner = entity.downgrade();
                        move |_, window, cx| {
                            outliner.update(cx, |this, cx| this.choose_library(window, cx)).ok();
                        }
                    })),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(palette.muted)
                    .child("New graphs are created here. Existing graphs stay where they are."),
            )
            .child(h_stack().gap_3().pt_1().child(div().flex_1().child(format!("Current Graph: {graph}"))).child(
                Button::new("manage-graphs").label("Manage Graphs…").small().outline().on_click({
                    let outliner = entity.downgrade();
                    move |_, window, cx| {
                        window.close_dialog(cx);
                        outliner.update(cx, |this, cx| this.navigate(Route::Graphs, window, cx)).ok();
                    }
                }),
            ))
            .child(section("Updates"))
            .child(crate::updates::settings_section(&entity, &palette, cx))
            .into_any_element()
    });
}

/// The About dialog: name, version, licence and links.
pub fn about(window: &mut Window, cx: &mut App) {
    open(window, cx, concat!("About ", crate::product!()), |_, cx| {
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
