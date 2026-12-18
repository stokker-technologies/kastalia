/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Settings dialog: a searchable list of categories on the left and, on the right, one row per
// setting with its title and description beside its control. Rows stack when the dialog is narrow,
// so nothing overflows. Only personal, app-level settings live here; graph settings stay in Manage
// Graphs. Every change is saved to `settings.toml` at once.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

use std::rc::Rc;

// Third Party Imports

use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::setting::{SettingField, SettingGroup, SettingItem, SettingPage, Settings};
use gpui_kit::component::{Icon, Sizable as _, WindowExt as _};
use gpui_kit::*;

// Local Imports

use crate::app::{Outliner, Route};
use crate::components::h_stack;
use crate::settings::Choice;
use crate::sidebar::NAVIGATION;
use crate::theme::{MONO, ui};

/* === Constants === */

/// The widest and tallest the dialog grows; a smaller window shrinks it.
const WIDTH: f32 = 860.;
const HEIGHT: f32 = 560.;

/// The room left around the dialog when the window is small.
const MARGIN: f32 = 48.;

/// The width of the category list.
const SIDEBAR_WIDTH: f32 = 200.;

/* === Macros === */

/* === Type Aliases === */

/// What a choice in a dropdown does.
type Pick = Rc<dyn Fn(&mut Window, &mut App)>;

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Opens the Settings dialog on the page it was last left on.
pub fn open(window: &mut Window, cx: &mut App, outliner: WeakEntity<Outliner>) {
    window.open_dialog(cx, move |dialog, window, cx| {
        let (viewport, rem) = (window.viewport_size(), window.rem_size());
        let width = ui(WIDTH).to_pixels(rem).min(viewport.width - px(MARGIN));
        let height = ui(HEIGHT).to_pixels(rem).min(viewport.height - px(MARGIN * 4.));
        let sidebar = ui(SIDEBAR_WIDTH).to_pixels(rem);
        let body = match outliner.upgrade() {
            Some(entity) => {
                let state = entity.read(cx).settings_state.clone();
                Settings::new("settings").state(&state).sidebar_width(sidebar).pages(pages(&entity, cx)).into_any_element()
            }
            None => div().into_any_element(),
        };
        dialog
            .title(div().font_family(crate::theme::SLAB).text_size(ui(20.)).font_weight(FontWeight::SEMIBOLD).child("Settings"))
            .w(width)
            .overlay(true)
            .overlay_closable(true)
            .keyboard(true)
            .child(div().h(height).w_full().child(body))
    });
}

/* === Private Functions === */

/// Every page, in the order the category list shows them.
fn pages(entity: &Entity<Outliner>, cx: &App) -> Vec<SettingPage> {
    vec![appearance(entity, cx), sidebar(entity), pdf_export(entity, cx), graphs(entity), crate::updates::settings_page(entity, cx)]
}

/// A page with a Lucide icon from the bundled assets.
pub(crate) fn page(title: &'static str, icon: &'static str) -> SettingPage {
    SettingPage::new(title).icon(Icon::empty().path(format!("icons/{icon}.svg"))).resettable(false)
}

/// A row whose control is `control`, drawn again on every frame.
pub(crate) fn row<E: IntoElement + 'static>(
    title: &'static str, description: impl Into<SharedString>, control: impl Fn(&mut Window, &mut App) -> E + 'static,
) -> SettingItem {
    let description: SharedString = description.into();
    SettingItem::new(title, SettingField::render(move |_, window, cx| control(window, cx))).description(description)
}

/// A row with a switch that reads and flips one setting of the outliner.
fn switch(
    entity: &Entity<Outliner>, title: &'static str, description: impl Into<SharedString>, read: impl Fn(&Outliner) -> bool + 'static,
    flip: impl Fn(&mut Outliner, &mut Context<Outliner>) + 'static,
) -> SettingItem {
    let description: SharedString = description.into();
    let (reader, writer) = (entity.downgrade(), entity.downgrade());
    SettingItem::new(
        title,
        SettingField::switch(
            move |cx| reader.upgrade().is_some_and(|entity| read(entity.read(cx))),
            move |_, cx| {
                writer.update(cx, |this, cx| flip(this, cx)).ok();
            },
        ),
    )
    .description(description)
}

/// A button showing the current choice that opens a menu of every choice, the current one checked.
fn dropdown(id: &'static str, choices: Vec<(String, bool, Pick)>) -> impl IntoElement {
    let current = choices.iter().find(|(_, checked, _)| *checked).map(|(name, ..)| name.clone()).unwrap_or_default();
    Button::new(id).label(current).small().outline().dropdown_caret(true).dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
        choices.iter().fold(menu, |menu, (name, checked, pick)| {
            let pick = pick.clone();
            menu.item(PopupMenuItem::new(name.clone()).checked(*checked).on_click(move |_, window, cx| pick(window, cx)))
        })
    })
}

/// A small outlined button that runs `run` on the outliner.
fn action(
    entity: &Entity<Outliner>, id: &'static str, label: &'static str,
    run: impl Fn(&mut Outliner, &mut Window, &mut Context<Outliner>) + 'static,
) -> impl IntoElement {
    let outliner = entity.downgrade();
    let run = Rc::new(run);
    Button::new(id).label(label).small().outline().on_click(move |_, window, cx| {
        let run = run.clone();
        outliner.update(cx, |this, cx| run(this, window, cx)).ok();
    })
}

/// Appearance: the theme and the text size.
fn appearance(entity: &Entity<Outliner>, _: &App) -> SettingPage {
    let theme = {
        let outliner = entity.downgrade();
        row(
            "Theme",
            "System follows your computer's light or dark mode. Theme files in the themes folder are listed by name.",
            move |_, cx| {
                let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
                let this = entity.read(cx);
                let current = this.settings.theme.clone();
                let names = this.themes.iter().map(|theme| theme.name.clone());
                let choices = std::iter::once(("System".to_owned(), Choice::System))
                    .chain(names.map(|name| (name.clone(), Choice::Named(name))))
                    .map(|(name, choice)| {
                        let (outliner, checked) = (entity.downgrade(), choice == current);
                        let pick: Pick = Rc::new(move |window, cx| {
                            let choice = choice.clone();
                            outliner.update(cx, |this, cx| this.set_theme(choice, window, cx)).ok();
                        });
                        (name, checked, pick)
                    })
                    .collect();
                dropdown("theme", choices).into_any_element()
            },
        )
    };
    let text_size = {
        let outliner = entity.downgrade();
        row("Text Size", "Scales all text in the app.", move |_, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            let zoom = crate::theme::zoom(cx);
            let step = |id: &'static str, label: &'static str, by: f32| {
                action(&entity, id, label, move |this, window, cx| this.set_zoom(crate::theme::zoom(cx) + by, window, cx))
            };
            h_stack()
                .gap_2()
                .child(step("zoom-out", "A−", -crate::theme::ZOOM_STEP))
                .child(div().w(ui(48.)).flex().justify_center().font_family(MONO).text_size(ui(13.)).child(format!("{:.0}%", zoom * 100.)))
                .child(step("zoom-in", "A+", crate::theme::ZOOM_STEP))
                .child(action(&entity, "zoom-reset", "Reset", |this, window, cx| this.set_zoom(1., window, cx)))
                .into_any_element()
        })
    };
    page("Appearance", "palette").group(SettingGroup::new().item(theme).item(text_size))
}

/// Sidebar: which entries the left sidebar lists, and whether the right sidebar is open.
fn sidebar(entity: &Entity<Outliner>) -> SettingPage {
    let navigation = NAVIGATION.iter().map(|&(key, title, ..)| {
        switch(
            entity,
            title,
            format!("List {title} under Navigation in the left sidebar."),
            move |this| !this.settings.hidden.contains(key),
            move |this, cx| this.toggle_hidden(key, cx),
        )
    });
    let right = switch(
        entity,
        "Right Sidebar",
        "Show the right sidebar and its panels, such as Pages and Agent Edits.",
        |this| this.settings.right_sidebar,
        |this, cx| this.toggle_right(cx),
    );
    page("Sidebar", "panel-left")
        .group(SettingGroup::new().title("Navigation").items(navigation))
        .group(SettingGroup::new().title("Right Sidebar").item(right))
}

/// PDF Export: the template exports use, and the folder templates are kept in.
fn pdf_export(entity: &Entity<Outliner>, cx: &App) -> SettingPage {
    let this = entity.read(cx);
    let missing = this.settings.export_template.clone().filter(|name| !this.export_templates().contains(name));
    let description = match missing {
        Some(name) => format!("The template {name} is no longer in the templates folder, so exports fail until another is chosen."),
        None => "The Typst template PDF exports are set in.".to_owned(),
    };
    let template = {
        let outliner = entity.downgrade();
        row("Export Template", description, move |_, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            let this = entity.read(cx);
            let current = this.settings.export_template.clone();
            let choices = std::iter::once(("Default".to_owned(), None))
                .chain(this.export_templates().into_iter().map(|name| (name.clone(), Some(name))))
                .map(|(name, choice)| {
                    let (outliner, checked) = (entity.downgrade(), choice == current);
                    let pick: Pick = Rc::new(move |_, cx| {
                        let choice = choice.clone();
                        outliner.update(cx, |this, cx| this.set_export_template(choice, cx)).ok();
                    });
                    (name, checked, pick)
                })
                .collect();
            dropdown("export-template", choices).into_any_element()
        })
    };
    let folder = {
        let outliner = entity.downgrade();
        row("Templates Folder", "Templates are Typst files, or folders with a template.typ, in this folder.", move |_, _| {
            let outliner = outliner.clone();
            Button::new("open-templates").label("Open Folder").small().outline().on_click(move |_, _, cx| {
                outliner.update(cx, |this, cx| this.open_templates_folder(cx)).ok();
            })
        })
    };
    page("PDF Export", "file-output").group(SettingGroup::new().item(template).item(folder))
}

/// Graphs: a way to Manage Graphs, where each graph's settings live.
fn graphs(entity: &Entity<Outliner>) -> SettingPage {
    let manage = {
        let outliner = entity.downgrade();
        row("Manage Graphs", "Each graph's settings, the default graph and the graph library folder.", move |_, _| {
            let outliner = outliner.clone();
            Button::new("manage-graphs").label("Open").small().outline().on_click(move |_, window, cx| {
                window.close_dialog(cx);
                outliner.update(cx, |this, cx| this.navigate(Route::Graphs, window, cx)).ok();
            })
        })
    };
    page("Graphs", "library").group(SettingGroup::new().item(manage))
}
