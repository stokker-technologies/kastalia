/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Settings dialog: a searchable list of pages on the left, grouped under small section
// headings, and on the right the open page under a large title. Each page holds cards of rows; a
// row has its title and description on the left and its control on the right, and a setting that
// differs from its default shows a dot beside its title and a reset arrow beside its control. Rows
// stack when the dialog is narrow, so nothing overflows. Only personal, app-level settings live
// here; graph settings stay in Manage Graphs. Every change is saved to `settings.toml` at once, and one
// made there outside the app shows here as soon as the file is saved.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

use std::rc::Rc;

// Third Party Imports

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::group_box::GroupBoxVariant;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::setting::{SelectIndex, SettingGroup, SettingItem, SettingPage, SettingSection, Settings};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

// Local Imports

use crate::app::{Outliner, Route};
use crate::components::{h_stack, v_stack};
use crate::settings::{CONTENT_WIDTH_RANGE, CONTENT_WIDTH_STEP, Choice, DEFAULT_CONTENT_WIDTH, TypstEditor};
use crate::sidebar::NAVIGATION;
use crate::theme::{Palette, mono_family, ui};

/* === Constants === */

/// The widest and tallest the dialog grows; a smaller window shrinks it. The height shows the whole page
/// list, with a page's groups unfolded.
const WIDTH: f32 = 860.;
const HEIGHT: f32 = 680.;

/// The room left around the dialog when the window is small.
const MARGIN: f32 = 48.;

/// The width of the page list.
const SIDEBAR_WIDTH: f32 = 200.;

/// The narrowest open page, at the normal text size, whose rows keep their control beside the text.
const BESIDE_WIDTH: f32 = 520.;

/// The page list: each section's heading and its pages, in order.
const SECTIONS: [(&str, &[Page]); 3] = [
    ("General", &[Page::Appearance, Page::Editor, Page::Sidebar, Page::Profile]),
    ("Content", &[Page::Spelling, Page::Typst, Page::Voice]),
    ("System", &[Page::Graphs, Page::Server, Page::Security, Page::Plugins, Page::Updates]),
];

/* === Macros === */

/* === Type Aliases === */

/// What a choice in a dropdown does.
pub(crate) type Pick = Rc<dyn Fn(&mut Window, &mut App)>;

/// Draws a row's control.
type Control = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// Whether a setting differs from its default, and how to put the default back.
type Reset = (Rc<dyn Fn(&App) -> bool>, Rc<dyn Fn(&mut Window, &mut App)>);

/* === Structs === */

/// One setting: its title and description on the left, its control on the right.
pub(crate) struct Row {
    title: SharedString,
    description: Option<SharedString>,
    keywords: Vec<SharedString>,
    reset: Option<Reset>,
    control: Control,

    /// Whether the control sits under the text at the row's full width, as a table does.
    below: bool,
}

/* === Enums === */

/// A page of the dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    Appearance,
    Editor,
    Sidebar,
    Profile,
    Spelling,
    Typst,
    Voice,
    Graphs,
    Server,
    Security,
    Plugins,
    Updates,
}

/* === Traits === */

/* === Implementations === */

impl Page {
    /// Every page, in the order the page list shows them.
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        SECTIONS.iter().flat_map(|(_, pages)| pages.iter().copied())
    }

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Editor => "Editor",
            Self::Sidebar => "Sidebar",
            Self::Profile => "Profile",
            Self::Spelling => "Spelling",
            Self::Typst => "Typst",
            Self::Voice => "Speech and Translation",
            Self::Graphs => "Graphs",
            Self::Server => "Server",
            Self::Security => "Security",
            Self::Plugins => "Plugins",
            Self::Updates => "Updates",
        }
    }

    fn build(self, entity: &Entity<Outliner>, window: &mut Window, cx: &mut App) -> SettingPage {
        match self {
            Self::Appearance => appearance(entity),
            Self::Editor => editor(entity),
            Self::Sidebar => sidebar(entity),
            Self::Profile => crate::profile::settings_page(entity, cx),
            Self::Spelling => crate::spelling::settings_page(entity),
            Self::Typst => typst(entity),
            Self::Voice => crate::voice::settings_page(entity, cx),
            Self::Graphs => graphs(entity),
            Self::Server => crate::server_settings::settings_page(entity, cx),
            Self::Security => crate::security::settings_page(entity, cx),
            Self::Plugins => crate::plugins::settings_page(entity, window, cx),
            Self::Updates => crate::updates::settings_page(entity, cx),
        }
    }
}

impl Row {
    /// A row whose control is `control`, drawn again on every frame.
    pub(crate) fn new<E: IntoElement + 'static>(
        title: impl Into<SharedString>, control: impl Fn(&mut Window, &mut App) -> E + 'static,
    ) -> Self {
        Self {
            title: title.into(),
            description: None,
            keywords: Vec::new(),
            reset: None,
            control: Rc::new(move |window, cx| control(window, cx).into_any_element()),
            below: false,
        }
    }

    /// Puts the control under the title and description at the row's full width.
    pub(crate) fn below(mut self) -> Self {
        self.below = true;
        self
    }

    /// A row with no control, only its title and description.
    pub(crate) fn text(title: impl Into<SharedString>) -> Self {
        Self::new(title, |_, _| div())
    }

    /// The muted line under the title.
    pub(crate) fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// More words search finds the row by, besides its title and description.
    pub(crate) fn keywords(mut self, keywords: impl IntoIterator<Item = &'static str>) -> Self {
        self.keywords.extend(keywords.into_iter().map(SharedString::from));
        self
    }

    /// Marks the row as changed while `modified` holds, with a reset arrow that runs `reset`.
    pub(crate) fn resets(mut self, modified: impl Fn(&App) -> bool + 'static, reset: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.reset = Some((Rc::new(modified), Rc::new(reset)));
        self
    }

    /// The hidden list controls each navigation switch in reverse.
    fn when_hidden(self, key: &str) -> Self {
        match crate::policy::get().locked("hidden") {
            Some(value) => self.locked(&format!("hidden.{key}"), value),
            None => self,
        }
    }

    pub(crate) fn managed(self, key: &str) -> Self {
        match crate::policy::get().locked(key) {
            Some(value) => self.locked(key, value),
            None => self,
        }
    }

    /// Replace the editor and its reset action together. No active menu or keyboard handler remains.
    pub(crate) fn locked(mut self, key: &str, value: &toml::Value) -> Self {
        let id = SharedString::from(format!("managed-{}", self.title));
        let mut description = self.description.take().map_or_else(String::new, |text| format!("{text} "));
        let checked = value.as_bool().or_else(|| {
            let entry = key.strip_prefix("hidden.")?;
            Some(!value.as_array()?.iter().any(|v| v.as_str() == Some(entry)))
        });
        self.control = if let Some(checked) = checked {
            Rc::new(move |_, _| Switch::new(id.clone()).checked(checked).disabled(true).into_any_element())
        } else {
            let label = match (key, value) {
                ("zoom", _) => format!("{value}%"),
                ("content_width", _) => format!("{value} px"),
                ("lock.after", toml::Value::Integer(0)) => "When Focus Is Lost".into(),
                ("lock.after", toml::Value::Integer(n)) if *n == i64::from(crate::settings::AppLock::NEVER) => "Only at Start".into(),
                ("lock.after", _) => format!("{value} min"),
                ("theme", toml::Value::Table(table)) => table.get("named").and_then(toml::Value::as_str).unwrap_or("System").to_owned(),
                (_, toml::Value::String(text)) => text.clone(),
                _ => value.to_string(),
            };
            let label = if label.chars().count() > 25 || key == "updates.feed" {
                if description.trim() != label {
                    description.push_str(&format!("{label} "));
                }
                "Locked".to_owned()
            } else {
                label
            };
            Rc::new(move |_, _| Button::new(id.clone()).label(label.clone()).small().outline().disabled(true).into_any_element())
        };
        self.reset = None;
        self.below = false;
        self.description(format!("{description}Managed by your organization"))
    }

    /// The row as an item of a settings group.
    pub(crate) fn item(self) -> SettingItem {
        let keywords: Vec<SharedString> =
            std::iter::once(self.title.clone()).chain(self.description.clone()).chain(self.keywords).collect();
        let (title, description, reset, control, below) = (self.title, self.description, self.reset, self.control, self.below);
        SettingItem::render(move |options, window, cx| {
            let palette = Palette::get(cx);
            let changed = reset.as_ref().filter(|(modified, _)| modified(cx)).map(|(_, reset)| reset.clone());
            let stacked = options.layout() == Axis::Vertical || page_width(window) < ui(BESIDE_WIDTH).to_pixels(window.rem_size());
            let dot = div().size(ui(6.)).flex_shrink_0().rounded_full().bg(palette.accent);
            let text = v_stack()
                .gap(ui(2.))
                .min_w_0()
                .map(|text| if stacked && !below { text.w_full() } else { text.flex_1() })
                .child(
                    h_stack()
                        .gap(ui(6.))
                        .child(div().text_size(ui(14.)).text_color(palette.ink).child(title.clone()))
                        .when(changed.is_some(), |this| this.child(dot)),
                )
                .when_some(description.clone(), |this, description| {
                    this.child(div().text_size(ui(13.)).text_color(palette.muted).child(description))
                });
            let undo = changed.map(|reset| {
                Button::new(SharedString::from(format!("reset-{title}")))
                    .icon(Icon::empty().path("icons/undo-2.svg"))
                    .ghost()
                    .xsmall()
                    .tooltip("Reset to Default")
                    .on_click(move |_, window, cx| reset(window, cx))
            });
            let control = control(window, cx);
            let row = if below {
                v_stack().gap_3().child(h_stack().w_full().gap_4().child(text).children(undo)).child(div().w_full().child(control))
            } else {
                let control = h_stack().gap_1().flex_shrink_0().children(undo).child(control);
                let row = if stacked { v_stack().items_start().gap_2() } else { h_stack().justify_between().gap_4() };
                row.child(text).child(control)
            };
            row.w_full().when(options.item_ix() > 0, |this| this.border_t_1().border_color(cx.theme().border).pt_4())
        })
        .keywords(keywords)
    }
}

/* === Public Functions === */

/// Opens the Settings dialog on `page`, or on the page it was last left on.
pub(crate) fn open(window: &mut Window, cx: &mut App, outliner: WeakEntity<Outliner>, page: Option<Page>) {
    {
        let owner = outliner.clone();
        window.defer(cx, move |window, cx| {
            owner
                .update(cx, |this, cx| {
                    this.refresh_models(cx);
                    if let Some(page_ix) = Page::all().position(|each| Some(each) == page) {
                        this.settings_state.update(cx, |state, cx| {
                            state.set_query("", window, cx);
                            state.set_selected_index(SelectIndex { page_ix, group_ix: None }, cx);
                        });
                    }
                })
                .ok();
        });
    }
    window.open_dialog(cx, move |dialog, window, cx| {
        let (viewport, rem) = (window.viewport_size(), window.rem_size());
        let height = ui(HEIGHT).to_pixels(rem).min(viewport.height - px(MARGIN * 4.));
        let body = match outliner.upgrade() {
            Some(entity) => {
                let state = entity.read(cx).settings_state.clone();
                let settings = Settings::new("settings")
                    .state(&state)
                    .sidebar_width(ui(SIDEBAR_WIDTH).to_pixels(rem))
                    .with_group_variant(GroupBoxVariant::Outline);
                let settings = SECTIONS.iter().fold(settings, |settings, (heading, pages)| {
                    let pages: Vec<_> = pages.iter().map(|page| page.build(&entity, window, cx)).collect();
                    settings.section(SettingSection::new(*heading).pages(pages))
                });
                settings.into_any_element()
            }
            None => div().into_any_element(),
        };
        let notice = cx.try_global::<crate::policy::Policy>().and_then(|policy| policy.notice());
        let error = outliner.upgrade().and_then(|entity| entity.read(cx).settings_error.clone());
        let title = v_stack()
            .child(div().font_family(crate::theme::serif_family()).text_size(ui(20.)).font_weight(FontWeight::SEMIBOLD).child("Settings"))
            .when_some(notice, |title, text| {
                title.child(div().text_size(ui(12.)).text_color(Palette::get(cx).muted).child(text.to_owned()))
            })
            .when_some(error, |title, text| {
                title.child(div().text_size(ui(12.)).font_weight(FontWeight::NORMAL).text_color(Palette::get(cx).danger).child(text))
            });
        dialog
            .title(title)
            .w(dialog_width(window))
            .overlay(true)
            .overlay_closable(true)
            .keyboard(true)
            .child(div().h(height).w_full().child(body))
    });
}

/* === Private Functions === */

/// The dialog's width: as wide as it grows, or what a smaller window leaves.
fn dialog_width(window: &Window) -> Pixels {
    ui(WIDTH).to_pixels(window.rem_size()).min(window.viewport_size().width - px(MARGIN))
}

/// The width of the open page, beside the page list.
fn page_width(window: &Window) -> Pixels {
    dialog_width(window) - ui(SIDEBAR_WIDTH).to_pixels(window.rem_size())
}

/// A page under a large title, with a divider inset from both sides of the content column.
pub(crate) fn page(title: &'static str) -> SettingPage {
    let mut header = StyleRefinement::default().mx_4().px_0().pt_5().pb_3().text_size(ui(20.)).font_weight(FontWeight::MEDIUM);
    header = header.font_family(crate::theme::serif_family());
    SettingPage::new(title).resettable(false).header_style(&header)
}

/// A switch that reads and flips one setting of the outliner.
pub(crate) fn switch(
    entity: &Entity<Outliner>, id: impl Into<SharedString>, read: impl Fn(&Outliner) -> bool + 'static,
    flip: impl Fn(&mut Outliner, &mut Context<Outliner>) + 'static,
) -> impl Fn(&mut Window, &mut App) -> Switch + 'static {
    let (outliner, id, read, flip) = (entity.downgrade(), id.into(), Rc::new(read), Rc::new(flip));
    move |_, cx| {
        let checked = outliner.upgrade().is_some_and(|entity| read(entity.read(cx)));
        let (writer, flip) = (outliner.clone(), flip.clone());
        Switch::new(id.clone()).checked(checked).on_click(move |_, _, cx| {
            writer.update(cx, |this, cx| flip(this, cx)).ok();
        })
    }
}

/// A button showing the current choice that opens a menu of every choice, the current one checked.
pub(crate) fn dropdown(id: &'static str, choices: Vec<(String, bool, Pick)>) -> impl IntoElement {
    let current = choices.iter().find(|(_, checked, _)| *checked).map(|(name, ..)| name.clone()).unwrap_or_else(|| "Choose…".into());
    Button::new(id).label(current).small().outline().dropdown_caret(true).dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
        choices.iter().fold(menu, |menu, (name, checked, pick)| {
            let pick = pick.clone();
            menu.item(PopupMenuItem::new(name.clone()).checked(*checked).on_click(move |_, window, cx| pick(window, cx)))
        })
    })
}

/// Reads one value of the outliner, or `fallback` once it is gone.
pub(crate) fn reader<T>(
    entity: &Entity<Outliner>, fallback: T, read: impl Fn(&Outliner, &App) -> T + 'static,
) -> impl Fn(&App) -> T + 'static
where
    T: Copy + 'static,
{
    let outliner = entity.downgrade();
    move |cx| outliner.upgrade().map_or(fallback, |entity| read(entity.read(cx), cx))
}

/// Runs `run` on the outliner, if it is still open.
pub(crate) fn writer(
    entity: &Entity<Outliner>, run: impl Fn(&mut Outliner, &mut Window, &mut Context<Outliner>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let outliner = entity.downgrade();
    move |window, cx| {
        outliner.update(cx, |this, cx| run(this, window, cx)).ok();
    }
}

/// The two size controls share their buttons and value display.
fn stepper(value: String, minus: Button, plus: Button, cx: &App) -> AnyElement {
    let button = |button: Button, icon: &str| button.icon(Icon::empty().path(format!("icons/{icon}.svg"))).ghost().small();
    h_stack()
        .gap_1()
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius)
        .child(button(minus, "minus"))
        .child(div().min_w(ui(48.)).flex().justify_center().font_family(mono_family()).text_size(ui(13.)).child(value))
        .child(button(plus, "plus"))
        .into_any_element()
}

/// Appearance: the theme, text size and page width.
fn appearance(entity: &Entity<Outliner>) -> SettingPage {
    let theme = {
        let outliner = entity.downgrade();
        Row::new("Theme", move |_, cx| {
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
        })
        .description("System follows your computer's light or dark mode. Theme files in the themes folder are listed by name.")
        .resets(
            reader(entity, false, |this, _| this.settings.theme != Choice::System),
            writer(entity, |this, window, cx| this.set_theme(Choice::System, window, cx)),
        )
    };
    let text_size = {
        let outliner = entity.downgrade();
        Row::new("Text Size", move |_, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            let zoom = crate::theme::zoom(cx);
            let (low, high) = crate::theme::ZOOM_RANGE;
            let step = |id: &'static str, by: f32, disabled: bool| {
                let outliner = entity.downgrade();
                Button::new(id).disabled(disabled).on_click(move |_, window, cx| {
                    outliner.update(cx, |this, cx| this.set_zoom(crate::theme::zoom(cx) + by, window, cx)).ok();
                })
            };
            stepper(
                format!("{:.0}%", zoom * 100.),
                step("zoom-out", -crate::theme::ZOOM_STEP, zoom <= low + 0.001),
                step("zoom-in", crate::theme::ZOOM_STEP, zoom >= high - 0.001),
                cx,
            )
        })
        .description("Scales all text in the app.")
        .keywords(["zoom", "font"])
        .resets(
            reader(entity, false, |_, cx| (crate::theme::zoom(cx) - 1.).abs() > 0.001),
            writer(entity, |this, window, cx| this.set_zoom(1., window, cx)),
        )
    };
    let content_width = {
        let outliner = entity.downgrade();
        Row::new("Content Width", move |_, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            let width = entity.read(cx).settings.content_width.unwrap_or(DEFAULT_CONTENT_WIDTH);
            let (low, high) = CONTENT_WIDTH_RANGE;
            let step = |id: &'static str, next: u16, disabled: bool| {
                let outliner = entity.downgrade();
                Button::new(id).disabled(disabled).on_click(move |_, _, cx| {
                    outliner.update(cx, |this, cx| this.set_content_width(next, cx)).ok();
                })
            };
            stepper(
                format!("{width} px"),
                step("width-decrease", width - CONTENT_WIDTH_STEP, width <= low),
                step("width-increase", width + CONTENT_WIDTH_STEP, width >= high),
                cx,
            )
        })
        .description("How wide the page text is. Wide Mode (View menu) fills the window instead.")
        .keywords(["width", "wide", "layout", "column"])
        .resets(
            reader(entity, false, |this, _| this.settings.content_width.is_some()),
            writer(entity, |this, _, cx| this.set_content_width(DEFAULT_CONTENT_WIDTH, cx)),
        )
    };
    let wide_mode = Row::new(
        "Wide Mode",
        switch(entity, "wide-mode", |this| this.settings.wide_mode, |this, cx| this.set_wide_mode(!this.settings.wide_mode, cx)),
    )
    .description("Fill the window width.")
    .resets(reader(entity, false, |this, _| this.settings.wide_mode), writer(entity, |this, _, cx| this.set_wide_mode(false, cx)));
    let file = {
        let outliner = entity.downgrade();
        Row::new("Personal Settings", move |_, _| {
            let outliner = outliner.clone();
            Button::new("open-settings-file").label("Open Settings File").small().outline().on_click(move |_, _, cx| {
                outliner.update(cx, |this, cx| this.open_settings_file(cx)).ok();
            })
        })
        .description("Changes to settings.toml are applied as soon as it is saved.")
        .keywords(["settings.toml", "file", "edit", "config"])
    };
    page(Page::Appearance.title())
        .group(
            SettingGroup::new()
                .item(theme.managed("theme").item())
                .item(text_size.managed("zoom").item())
                .item(content_width.managed("content_width").item())
                .item(wide_mode.managed("wide_mode").item()),
        )
        .group(playback(entity))
        .group(SettingGroup::new().item(file.item()))
}

fn playback(entity: &Entity<Outliner>) -> SettingGroup {
    let outliner = entity.downgrade();
    let speed = Row::new("Default Speed", move |_, cx| {
        let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
        let current = entity.read(cx).settings.playback.speed;
        let mut rates = kastalia_media::SPEEDS.to_vec();
        if !rates.contains(&current) {
            rates.push(current);
            rates.sort_by(f32::total_cmp);
        }
        let choices = rates
            .into_iter()
            .map(|rate| {
                let pick: Pick = Rc::new(writer(&entity, move |this, _, cx| this.playback_speed(rate, cx)));
                (format!("{rate}×"), rate == current, pick)
            })
            .collect();
        dropdown("playback-speed", choices).into_any_element()
    })
    .resets(reader(entity, false, |this, _| this.settings.playback.speed != 1.), writer(entity, |this, _, cx| this.playback_speed(1., cx)));
    let remember = Row::new(
        "Remember Positions",
        switch(
            entity,
            "remember-positions",
            |this| this.settings.playback.remember_positions,
            |this, cx| this.remember_positions(!this.settings.playback.remember_positions, cx),
        ),
    )
    .description("Resume recordings on this device. Turning this off clears saved positions.")
    .resets(
        reader(entity, false, |this, _| !this.settings.playback.remember_positions),
        writer(entity, |this, _, cx| this.remember_positions(true, cx)),
    );
    SettingGroup::new()
        .title("Playback")
        .item(speed.managed("playback.speed").item())
        .item(remember.managed("playback.remember_positions").item())
}

/// Editor: how tasks remind and how the outline behaves.
fn editor(entity: &Entity<Outliner>) -> SettingPage {
    let reminders = Row::new(
        "Task Reminders",
        switch(
            entity,
            "task-reminders",
            |this| this.settings.editor.reminders,
            |this, cx| this.set_reminders(!this.settings.editor.reminders, cx),
        ),
    )
    .description("Once a day, a notification lists open tasks scheduled for today or due by today.")
    .keywords(["notification", "deadline", "scheduled", "todo"])
    .resets(reader(entity, false, |this, _| !this.settings.editor.reminders), writer(entity, |this, _, cx| this.set_reminders(true, cx)));
    let outliner = entity.downgrade();
    let remind_at = Row::new("Remind From", move |_, cx| {
        let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
        let current = entity.read(cx).settings.editor.remind_at;
        let choices = (0..24u8)
            .map(|hour| {
                let pick: Pick = Rc::new(writer(&entity, move |this, _, cx| this.set_remind_at(hour, cx)));
                (format!("{hour:02}:00"), hour == current, pick)
            })
            .collect();
        dropdown("remind-at", choices).into_any_element()
    })
    .description("The reminder shows at this hour, or when Kastalia opens later in the day.")
    .resets(
        reader(entity, false, |this, _| this.settings.editor.remind_at != crate::settings::Editor::default().remind_at),
        writer(entity, |this, _, cx| this.set_remind_at(crate::settings::Editor::default().remind_at, cx)),
    );
    let collapsed = Row::new(
        "Collapse Blocks by Default",
        switch(
            entity,
            "collapse-by-default",
            |this| this.settings.editor.collapsed,
            |this, cx| this.set_collapse_by_default(!this.settings.editor.collapsed, cx),
        ),
    )
    .description("Opening a page folds every block with children, so long pages start as an overview.")
    .keywords(["fold", "outline", "expand"])
    .resets(
        reader(entity, false, |this, _| this.settings.editor.collapsed),
        writer(entity, |this, _, cx| this.set_collapse_by_default(false, cx)),
    );
    let prune = Row::new(
        "Delete Empty Journals",
        switch(
            entity,
            "prune-journals",
            |this| this.settings.editor.prune_journals,
            |this, cx| this.set_prune_journals(!this.settings.editor.prune_journals, cx),
        ),
    )
    .description("Past days with nothing written and nothing linking to them leave the journal when a graph opens.")
    .keywords(["journal", "daily", "clean"])
    .resets(
        reader(entity, false, |this, _| !this.settings.editor.prune_journals),
        writer(entity, |this, _, cx| this.set_prune_journals(true, cx)),
    );
    let vim = Row::new(
        "Vim Mode",
        switch(entity, "vim-mode", |this| this.settings.editor.vim, |this, cx| this.set_vim(!this.settings.editor.vim, cx)),
    )
    .description("Escape leaves a block for Normal mode, where j and k move between blocks and i, o, dd, yy and p act on them.")
    .keywords(["vim", "keyboard", "modal", "normal", "insert"])
    .resets(reader(entity, false, |this, _| this.settings.editor.vim), writer(entity, |this, _, cx| this.set_vim(false, cx)));
    page(Page::Editor.title())
        .group(SettingGroup::new().title("Keyboard").item(vim.managed("editor.vim").item()))
        .group(
            SettingGroup::new()
                .title("Outline")
                .item(collapsed.managed("editor.collapsed").item())
                .item(prune.managed("editor.prune_journals").item()),
        )
        .group(
            SettingGroup::new()
                .title("Tasks")
                .item(reminders.managed("editor.reminders").item())
                .item(remind_at.managed("editor.remind_at").item()),
        )
}

/// Sidebar: which entries the left sidebar lists, and whether the right sidebar is open.
fn sidebar(entity: &Entity<Outliner>) -> SettingPage {
    let navigation = NAVIGATION.iter().map(|&(key, title, ..)| {
        Row::new(
            title,
            switch(
                entity,
                format!("show-{key}"),
                move |this| !this.settings.hidden.contains(key),
                move |this, cx| this.toggle_hidden(key, cx),
            ),
        )
        .keywords(["navigation", "left sidebar"])
        .resets(
            reader(entity, false, move |this, _| this.settings.hidden.contains(key)),
            writer(entity, move |this, _, cx| this.toggle_hidden(key, cx)),
        )
        .when_hidden(key)
        .item()
    });
    let right = Row::new(
        "Show Right Sidebar",
        switch(entity, "show-right-sidebar", |this| this.settings.right_sidebar, |this, cx| this.toggle_right(cx)),
    )
    .description("Panels such as Pages and Agent Edits, beside the page.");
    page(Page::Sidebar.title())
        .group(SettingGroup::new().title("Navigation").description("Entries listed in the left sidebar.").items(navigation))
        .group(SettingGroup::new().title("Right Sidebar").item(right.managed("right_sidebar").item()))
}

/// Typst: the editor Typst folders open in, and the folders themselves.
fn typst(entity: &Entity<Outliner>) -> SettingPage {
    let editor = {
        let outliner = entity.downgrade();
        Row::new("Open Typst Files In", move |_, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            let current = entity.read(cx).settings.typst_editor;
            let choices = TypstEditor::ALL
                .map(|choice| {
                    let outliner = entity.downgrade();
                    let pick: Pick = Rc::new(move |_, cx| {
                        outliner.update(cx, |this, cx| this.set_typst_editor(choice, cx)).ok();
                    });
                    (choice.title().to_owned(), choice == current, pick)
                })
                .into();
            dropdown("typst-editor", choices).into_any_element()
        })
        .description("The editor the folders below open in.")
        .keywords(["editor", "zed", "vs code", "vscode"])
        .resets(
            reader(entity, false, |this, _| this.settings.typst_editor != TypstEditor::default()),
            writer(entity, |this, _, cx| this.set_typst_editor(TypstEditor::default(), cx)),
        )
    };
    let folder = |title, id: &'static str, description, open: fn(&mut Outliner, &mut Context<Outliner>)| {
        let outliner = entity.downgrade();
        Row::new(title, move |_, _| {
            let outliner = outliner.clone();
            Button::new(id).label("Open Folder").small().outline().on_click(move |_, _, cx| {
                outliner.update(cx, open).ok();
            })
        })
        .description(description)
        .keywords(["pdf", "template", "lib.typ"])
    };
    let graph = folder(
        "This Graph's Typst Folder",
        "open-graph-typst",
        "lib.typ is imported into every block and template.typ sets PDF exports. Syncs with the graph.",
        Outliner::open_typst_folder,
    );
    let user = folder(
        "My Typst Folder",
        "open-user-typst",
        "The same files for all your graphs on this device. A graph's own files win.",
        Outliner::open_user_typst_folder,
    );
    page(Page::Typst.title()).group(SettingGroup::new().item(editor.managed("typst_editor").item()).item(graph.item()).item(user.item()))
}

/// Graphs: which pages of the open graph websites show, and a way to Manage Graphs, where each
/// graph's other settings live.
fn graphs(entity: &Entity<Outliner>) -> SettingPage {
    let manage = {
        let outliner = entity.downgrade();
        Row::new("Manage Graphs", move |_, _| {
            let outliner = outliner.clone();
            Button::new("manage-graphs").label("Open").small().outline().on_click(move |_, window, cx| {
                window.close_dialog(cx);
                outliner.update(cx, |this, cx| this.navigate(Route::Graphs, window, cx)).ok();
            })
        })
        .description("Each graph's settings, the default graph and the graph library folder.")
    };
    let public = {
        let outliner = entity.downgrade();
        Row::new("Pages on Websites", move |_, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            let current = entity.read(cx).workspace.read(|graph| graph.public_by_default());
            let choices = [("Private Unless Marked Public", false), ("Public Unless Marked Private", true)]
                .map(|(label, choice)| {
                    let outliner = outliner.clone();
                    let pick: Pick = Rc::new(move |_, cx| {
                        outliner.update(cx, |this, cx| this.set_public_by_default(choice, cx)).ok();
                    });
                    (label.to_owned(), choice == current, pick)
                })
                .to_vec();
            dropdown("public-by-default", choices).into_any_element()
        })
        .description(
            "Which pages of the open graph an exported website shows, journals included. \
             A page's own menu makes it an exception, and the choice syncs with the graph.",
        )
        .keywords(["publish", "public", "private", "html", "export"])
    };
    page(Page::Graphs.title()).group(SettingGroup::new().item(manage.item()).item(public.item()))
}
