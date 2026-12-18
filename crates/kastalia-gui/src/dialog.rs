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
use crate::components::{Tab, h_stack, label, v_stack};
use crate::settings::Choice;
use crate::sidebar::NAVIGATION;
use crate::theme::{MONO, Palette, SLAB, ui};

/* === Constants === */

/// The width of an ordinary dialog.
const DIALOG_WIDTH: f32 = 440.;

/// The Settings dialog is wider, so its tabs fit on one row.
const SETTINGS_WIDTH: f32 = 560.;

/// The least height of a Settings tab's body, so switching tabs does not make the dialog jump.
const SETTINGS_BODY_HEIGHT: f32 = 240.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/// The Settings dialog's tabs, in the order they are shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsTab {
    #[default]
    Appearance,
    Sidebar,
    PdfExport,
    Graphs,
    Updates,
}

/* === Traits === */

/* === Implementations === */

impl SettingsTab {
    pub const ALL: [Self; 5] = [Self::Appearance, Self::Sidebar, Self::PdfExport, Self::Graphs, Self::Updates];

    /// The tab's label, in Title Case.
    pub fn title(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Sidebar => "Sidebar",
            Self::PdfExport => "PDF Export",
            Self::Graphs => "Graphs",
            Self::Updates => "Updates",
        }
    }
}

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

/// The Settings dialog: personal, app-level settings on tabs (Appearance, Sidebar, PDF Export, Graphs and Updates).
/// Graph settings live in Manage Graphs. Every change is saved to `settings.toml` at once; the open
/// tab is view state, kept on the outliner while the app runs.
pub fn settings(window: &mut Window, cx: &mut App, outliner: WeakEntity<Outliner>) {
    open_sized(window, cx, "Settings", SETTINGS_WIDTH, move |_, cx| {
        let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
        let this = entity.read(cx);
        let (palette, open) = (this.palette, this.settings_tab);
        let tabs = SettingsTab::ALL.map(|tab| {
            let outliner = entity.downgrade();
            Tab::new(("settings-tab", tab as usize), tab.title()).active(tab == open).on_click(move |_, window, cx| {
                outliner.update(cx, |this, cx| this.show_settings_tab(tab, cx)).ok();
                window.refresh();
            })
        });
        let body = match open {
            SettingsTab::Appearance => appearance_tab(&entity, cx),
            SettingsTab::Sidebar => sidebar_tab(&entity, cx),
            SettingsTab::PdfExport => pdf_export_tab(&entity, cx),
            SettingsTab::Graphs => graphs_tab(&entity, cx),
            SettingsTab::Updates => crate::updates::settings_section(&entity, &palette, cx),
        };
        v_stack()
            .gap_3()
            .child(h_stack().gap_1().pb_2().border_b_1().border_color(palette.rule).children(tabs))
            .child(v_stack().gap_2().min_h(ui(SETTINGS_BODY_HEIGHT)).text_size(ui(14.)).child(body))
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

/// A caption heading a group of settings within a tab.
fn section(title: &'static str, palette: &Palette) -> Div {
    div().pt_1().child(label(title, palette))
}

/// Appearance: the theme and the text size.
fn appearance_tab(entity: &Entity<Outliner>, cx: &App) -> AnyElement {
    let this = entity.read(cx);
    let palette = this.palette;
    let theme = this.settings.theme.clone();
    let names: Vec<String> = this.themes.iter().map(|theme| theme.name.clone()).collect();
    let zoom = crate::theme::zoom(cx);
    let choices =
        std::iter::once(("System".to_owned(), Choice::System)).chain(names.into_iter().map(|name| (name.clone(), Choice::Named(name))));
    let zoom_button = |id: &'static str, text: &'static str, to: fn(f32) -> f32| {
        let outliner = entity.downgrade();
        Button::new(id).label(text).small().outline().on_click(move |_, window, cx| {
            outliner.update(cx, |this, cx| this.set_zoom(to(crate::theme::zoom(cx)), window, cx)).ok();
        })
    };
    v_stack()
        .gap_2()
        .child(section("Theme", &palette))
        .child(h_stack().flex_wrap().gap_2().children(choices.enumerate().map(|(index, (name, choice))| {
            let (outliner, selected) = (entity.downgrade(), choice == theme);
            Button::new(("theme", index)).label(name).small().outline().selected(selected).on_click(move |_, window, cx| {
                let choice = choice.clone();
                outliner.update(cx, |this, cx| this.set_theme(choice, window, cx)).ok();
            })
        })))
        .child(section("Text Size", &palette))
        .child(
            h_stack()
                .gap_2()
                .child(zoom_button("zoom-out", "A−", |zoom| zoom - crate::theme::ZOOM_STEP))
                .child(div().w(px(56.)).flex().justify_center().font_family(MONO).text_size(ui(13.)).child(format!("{:.0}%", zoom * 100.)))
                .child(zoom_button("zoom-in", "A+", |zoom| zoom + crate::theme::ZOOM_STEP))
                .child(Button::new("zoom-reset").label("Reset").small().ghost().on_click({
                    let outliner = entity.downgrade();
                    move |_, window, cx| {
                        outliner.update(cx, |this, cx| this.set_zoom(1., window, cx)).ok();
                    }
                })),
        )
        .into_any_element()
}

/// Sidebar: which navigation entries the left sidebar shows, and whether the right sidebar opens.
fn sidebar_tab(entity: &Entity<Outliner>, cx: &App) -> AnyElement {
    let this = entity.read(cx);
    let palette = this.palette;
    let hidden = this.settings.hidden.clone();
    let right = this.settings.right_sidebar;
    v_stack()
        .gap_2()
        .child(section("Left Sidebar", &palette))
        .children(NAVIGATION.iter().map(|&(key, title, ..)| {
            let outliner = entity.downgrade();
            Checkbox::new(SharedString::from(format!("show-{key}"))).label(format!("Show {title}")).checked(!hidden.contains(key)).on_click(
                move |_, _, cx| {
                    outliner.update(cx, |this, cx| this.toggle_hidden(key, cx)).ok();
                },
            )
        }))
        .child(section("Right Sidebar", &palette))
        .child({
            let outliner = entity.downgrade();
            Checkbox::new("right-sidebar").label("Open the Right Sidebar").checked(right).on_click(move |_, _, cx| {
                outliner.update(cx, |this, cx| this.toggle_right(cx)).ok();
            })
        })
        .into_any_element()
}

/// PDF Export: the template exports use, and the folder templates are kept in.
fn pdf_export_tab(entity: &Entity<Outliner>, cx: &App) -> AnyElement {
    let this = entity.read(cx);
    let palette = this.palette;
    let template = this.settings.export_template.clone();
    let templates = this.export_templates();
    v_stack()
        .gap_2()
        .child(section("Template", &palette))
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
            stack.child(
                div().text_size(ui(13.)).text_color(palette.danger).child(format!(
                    "The template {name} is no longer in the templates folder, so exports will fail until another is chosen."
                )),
            )
        })
        .child(
            div()
                .pt_1()
                .text_size(ui(13.))
                .text_color(palette.muted)
                .child("Templates are Typst files, or folders with a template.typ, in the templates folder."),
        )
        .child(h_stack().child(Button::new("open-templates").label("Open Templates Folder").small().outline().on_click({
            let outliner = entity.downgrade();
            move |_, _, cx| {
                outliner.update(cx, |this, cx| this.open_templates_folder(cx)).ok();
            }
        })))
        .into_any_element()
}

/// Graphs: a pointer to Manage Graphs, where each graph's settings live.
fn graphs_tab(entity: &Entity<Outliner>, cx: &App) -> AnyElement {
    let palette = entity.read(cx).palette;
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
        }))
        .into_any_element()
}

/* === Tests === */
