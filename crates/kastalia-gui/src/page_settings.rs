/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Page Settings dialog: one page's title, aliases, description, tags, free attributes, layout and
// export template, laid out like the app's Settings dialog (a page list on the left, cards of rows
// on the right). It opens from the cog beside a page's title, the page menu, the command palette and
// the summary chips under the title. Every change is an edit of the page, so Undo takes it back.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

use std::rc::Rc;

// Third Party Imports

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::group_box::GroupBoxVariant;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::setting::{SelectIndex, SettingGroup, SettingPage, SettingSection, Settings, SettingsState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, Sizable as _, WindowExt as _};
use gpui_kit::*;

// Local Imports

use crate::app::Outliner;
use crate::components::{h_stack, v_stack};
use crate::settings_dialog::{Pick, Row, dropdown, page};
use crate::theme::{Palette, ui};
use kastalia_domain::alias::ALIAS;
use kastalia_domain::edits::SetProperty;
use kastalia_domain::graph::{FAVORITE, Property, PropertyKind};
use kastalia_domain::layout::{self, BUILT_IN_TEMPLATE, COLLAPSE, COLLAPSED, EXPANDED, EXPORT_TEMPLATE};
use kastalia_domain::namespace::PARENT;
use kastalia_domain::{NodeId, metadata, website};

/* === Constants === */

gpui_kit::actions!(kastalia, [OpenPageSettings]);

/// The widest and tallest the dialog grows; a smaller window shrinks it.
const WIDTH: f32 = 820.;
const HEIGHT: f32 = 520.;

/// The room left around the dialog when the window is small.
const MARGIN: f32 = 48.;

/// The width of the page list.
const SIDEBAR_WIDTH: f32 = 180.;

/// The width of a text field in a row.
const FIELD: f32 = 260.;

/// The kinds an attribute can have, as the Type menu lists them.
const KINDS: [(PropertyKind, &str); 5] = [
    (PropertyKind::Text, "Text"),
    (PropertyKind::Number, "Number"),
    (PropertyKind::Date, "Date"),
    (PropertyKind::Node, "Page"),
    (PropertyKind::Checkbox, "Checkbox"),
];

/* === Enums === */

/// The dialog's pages it can open on; Layout and Export follow them in its list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Section {
    General,
    Attributes,
}

/// A field the dialog can open with the caret in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    Aliases,
    Description,
}

/* === Structs === */

/// The dialog's fields and the page they edit. The fields are filled from the page each time the
/// dialog opens, and each one is saved when Enter is pressed or it loses focus.
pub(crate) struct PageForm {
    pub(crate) page: Option<NodeId>,
    pub(crate) state: Entity<SettingsState>,
    pub(crate) title: Entity<InputState>,
    pub(crate) aliases: Entity<InputState>,
    pub(crate) description: Entity<InputState>,
    pub(crate) tags: Entity<InputState>,
    pub(crate) new_key: Entity<InputState>,
    pub(crate) new_value: Entity<InputState>,
    pub(crate) new_kind: PropertyKind,
    /// One field per text-like attribute, by key.
    values: Vec<(String, Entity<InputState>, Subscription)>,
    /// Why the last change was refused, shown on the Attributes page.
    pub(crate) error: Option<SharedString>,
}

/* === Implementations === */

impl Section {
    fn index(self) -> usize {
        match self {
            Self::General => 0,
            Self::Attributes => 1,
        }
    }
}

impl PageForm {
    pub(crate) fn new(window: &mut Window, cx: &mut App) -> Self {
        let field = |placeholder: &'static str, window: &mut Window, cx: &mut App| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        Self {
            page: None,
            state: cx.new(|cx| SettingsState::new(window, cx)),
            title: field("Page Title", window, cx),
            aliases: field("Other Names, Separated by Commas", window, cx),
            description: field("One Line About This Page", window, cx),
            tags: field("Tags, Separated by Commas", window, cx),
            new_key: field("Name", window, cx),
            new_value: field("Value", window, cx),
            new_kind: PropertyKind::Text,
            values: Vec::new(),
            error: None,
        }
    }

    /// The fixed fields, which the outliner subscribes to once.
    pub(crate) fn fields(&self) -> [Entity<InputState>; 6] {
        [
            self.title.clone(),
            self.aliases.clone(),
            self.description.clone(),
            self.tags.clone(),
            self.new_key.clone(),
            self.new_value.clone(),
        ]
    }

    fn value_field(&self, key: &str) -> Option<Entity<InputState>> {
        self.values.iter().find(|(name, ..)| name == key).map(|(_, input, _)| input.clone())
    }
}

impl Outliner {
    /// Opens Page Settings for `page` on `section`, with the caret in `field` when one is given.
    pub(crate) fn open_page_settings(
        &mut self, page: NodeId, section: Section, field: Option<Field>, window: &mut Window, cx: &mut Context<Self>,
    ) {
        if self.workspace.read(|graph| graph.node(page).is_none()) {
            return;
        }
        self.commit_text(window, cx);
        self.stop_editing();
        self.page_form.page = Some(page);
        self.page_form.error = None;
        self.fill_page_form(window, cx);
        let state = self.page_form.state.clone();
        state.update(cx, |state, cx| {
            state.set_query("", window, cx);
            state.set_selected_index(SelectIndex { page_ix: section.index(), group_ix: None }, cx);
        });
        let outliner = cx.entity().downgrade();
        open(window, cx, outliner);
        let input = match field {
            Some(Field::Aliases) => Some(self.page_form.aliases.clone()),
            Some(Field::Description) => Some(self.page_form.description.clone()),
            None => None,
        };
        if let Some(input) = input {
            window.defer(cx, move |window, cx| input.update(cx, |input, cx| input.focus(window, cx)));
        }
        cx.notify();
    }

    /// Opens Page Settings for the open page, from the menu or the command palette.
    pub(crate) fn open_current_page_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.shown_page().filter(|_| !self.reader) {
            Some(page) => self.open_page_settings(page, Section::General, None, window, cx),
            None => {
                self.status = Some("Open a page to change its settings".into());
                cx.notify();
            }
        }
    }

    /// Fills the fields from the page, and makes one field per text-like attribute.
    fn fill_page_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.page_form.page else { return };
        let Some((title, aliases, description, tags, attributes)) = self.workspace.read(|graph| {
            let node = graph.node(page)?;
            let attributes: Vec<(String, String)> = attributes(node)
                .into_iter()
                .filter(|(_, property)| property.kind != PropertyKind::Checkbox)
                .map(|(key, property)| (key, shown_value(graph, &property)))
                .collect();
            Some((
                graph.page_title(page),
                kastalia_domain::alias::aliases(node).join(", "),
                node.properties.get(metadata::DESCRIPTION).map(|property| property.value.clone()).unwrap_or_default(),
                metadata::tags(node).join(", "),
                attributes,
            ))
        }) else {
            return;
        };
        let set = |input: &Entity<InputState>, value: String, window: &mut Window, cx: &mut Context<Self>| {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        };
        set(&self.page_form.title.clone(), title, window, cx);
        set(&self.page_form.aliases.clone(), aliases, window, cx);
        set(&self.page_form.description.clone(), description, window, cx);
        set(&self.page_form.tags.clone(), tags, window, cx);
        let mut values = Vec::new();
        for (key, value) in attributes {
            let input = match self.page_form.value_field(&key) {
                Some(input) => input,
                None => cx.new(|cx| InputState::new(window, cx)),
            };
            input.update(cx, |input, cx| input.set_value(value, window, cx));
            let name = key.clone();
            let subscription = cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, window, cx| {
                this.on_attribute_value(&name, event, window, cx)
            });
            values.push((key, input, subscription));
        }
        self.page_form.values = values;
    }

    /// A fixed field of the dialog: Enter or leaving it saves it; Enter in the new attribute's
    /// fields adds the attribute.
    pub(crate) fn on_page_field(&mut self, input: &Entity<InputState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        let enter = matches!(event, InputEvent::PressEnter { .. });
        if !enter && !matches!(event, InputEvent::Blur) {
            return;
        }
        let Some(page) = self.page_form.page else { return };
        let text = input.read(cx).value().trim().to_owned();
        let form = &self.page_form;
        if input == &form.title {
            let journal = self.workspace.read(|graph| graph.node(page).is_none_or(|node| node.journal.is_some()));
            let unchanged = self.workspace.read(|graph| graph.page_title(page) == text);
            if !journal && !unchanged && !text.is_empty() {
                self.rename_page(page, &text);
            }
        } else if input == &form.aliases {
            let current = self.workspace.read(|graph| graph.node(page).map(kastalia_domain::alias::aliases).unwrap_or_default());
            let wanted = kastalia_domain::alias::parse(&text);
            if current != wanted {
                let value = (!wanted.is_empty()).then(|| Property {
                    kind: PropertyKind::Text,
                    value: wanted.join(", "),
                });
                let result = self.workspace.apply(SetProperty { node: page, key: ALIAS.into(), value });
                self.report(result);
            }
        } else if input == &form.description {
            let current = self.workspace.read(|graph| {
                graph.node(page).and_then(|node| node.properties.get(metadata::DESCRIPTION)).map(|property| property.value.clone())
            });
            if current.unwrap_or_default() != text {
                self.set_description(page, &text, cx);
            }
        } else if input == &form.tags {
            let wanted: Vec<String> =
                text.split(',').map(|tag| tag.trim().trim_start_matches('#').trim().to_owned()).filter(|tag| !tag.is_empty()).collect();
            let current = self.workspace.read(|graph| graph.node(page).map(metadata::tags).unwrap_or_default());
            let keys = |tags: &[String]| tags.iter().map(|tag| metadata::tag_key(tag)).collect::<std::collections::BTreeSet<_>>();
            if keys(&current) != keys(&wanted)
                && let Some(edit) = self.workspace.read(|graph| metadata::set_tags(graph, page, &wanted))
            {
                let result = self.workspace.apply(edit);
                self.report(result);
            }
        } else if enter && (input == &form.new_key || input == &form.new_value) {
            self.add_attribute(window, cx);
            return;
        } else {
            return;
        }
        self.fill_page_form(window, cx);
        cx.notify();
    }

    /// An attribute's value field: Enter or leaving it saves the value, read as its kind.
    fn on_attribute_value(&mut self, key: &str, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
            return;
        }
        let (Some(page), Some(input)) = (self.page_form.page, self.page_form.value_field(key)) else { return };
        let text = input.read(cx).value().trim().to_owned();
        let Some(current) = self.workspace.read(|graph| graph.node(page).and_then(|node| node.properties.get(key)).cloned()) else {
            return;
        };
        let shown = self.workspace.read(|graph| shown_value(graph, &current));
        if shown == text {
            return;
        }
        if text.is_empty() {
            // A Cleared Field Keeps the Value; the Remove Button Takes It Off.
            input.update(cx, |input, cx| input.set_value(shown, window, cx));
            return;
        }
        self.set_attribute(page, key, current.kind, &text, window, cx);
    }

    /// Sets `key` on `page` to `text` read as `kind`, or says why it cannot be.
    fn set_attribute(
        &mut self, page: NodeId, key: &str, kind: PropertyKind, text: &str, window: &mut Window, cx: &mut Context<Self>,
    ) -> bool {
        let value = match self.workspace.read(|graph| stored_value(graph, kind, text)) {
            Ok(value) => value,
            Err(error) => {
                self.page_form.error = Some(error.into());
                cx.notify();
                return false;
            }
        };
        let result = self.workspace.apply(SetProperty {
            node: page,
            key: key.to_owned(),
            value: Some(Property { kind, value }),
        });
        let done = self.report(result).is_some();
        if done {
            self.page_form.error = None;
        }
        self.fill_page_form(window, cx);
        cx.notify();
        done
    }

    /// Adds the attribute in the Add Attribute fields.
    pub(crate) fn add_attribute(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.page_form.page else { return };
        let key = self.page_form.new_key.read(cx).value().trim().to_lowercase();
        let text = self.page_form.new_value.read(cx).value().trim().to_owned();
        let kind = self.page_form.new_kind;
        let refused = if key.is_empty() {
            Some("Give the attribute a name.")
        } else if key.contains('/') || key.contains(':') {
            Some("An attribute name cannot hold / or :.")
        } else if is_hidden(&key) {
            Some("That name is a page setting: change it on its own page of this dialog.")
        } else {
            None
        };
        if let Some(refused) = refused {
            self.page_form.error = Some(refused.into());
            return cx.notify();
        }
        let text = match (kind, text.is_empty()) {
            (PropertyKind::Checkbox, true) => "true".to_owned(),
            (_, true) => {
                self.page_form.error = Some("Give the attribute a value.".into());
                return cx.notify();
            }
            (_, false) => text,
        };
        if self.set_attribute(page, &key, kind, &text, window, cx) {
            let (name, value) = (self.page_form.new_key.clone(), self.page_form.new_value.clone());
            name.update(cx, |input, cx| input.set_value("", window, cx));
            value.update(cx, |input, cx| input.set_value("", window, cx));
            name.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    /// Changes the kind of `key`, keeping its value when it reads as the new kind.
    fn retype_attribute(&mut self, key: &str, kind: PropertyKind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.page_form.page else { return };
        let Some(current) = self.workspace.read(|graph| graph.node(page).and_then(|node| node.properties.get(key)).cloned()) else {
            return;
        };
        if current.kind == kind {
            return;
        }
        let text = match kind {
            PropertyKind::Checkbox => {
                if matches!(current.value.trim(), "true" | "false") {
                    current.value.trim().to_owned()
                } else {
                    "false".to_owned()
                }
            }
            _ => self.workspace.read(|graph| shown_value(graph, &current)),
        };
        self.set_attribute(page, key, kind, &text, window, cx);
    }

    /// Takes `key` off the page.
    fn remove_attribute(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.page_form.page else { return };
        self.remove_property(page, key.to_owned(), cx);
        self.page_form.error = None;
        self.fill_page_form(window, cx);
        cx.notify();
    }

    /// Sets a page-setting property, or removes it with `None`.
    fn set_page_setting(&mut self, key: &str, value: Option<&str>, cx: &mut Context<Self>) {
        let Some(page) = self.page_form.page else { return };
        let value = value.map(|value| Property {
            kind: PropertyKind::Text,
            value: value.to_owned(),
        });
        let result = self.workspace.apply(SetProperty { node: page, key: key.to_owned(), value });
        self.report(result);
        cx.notify();
    }
}

/* === Public Functions === */

/// The page's free attributes, by key: every property that is not shown elsewhere, such as the
/// description, tags, aliases, the favourite star or a page setting, and not a multi-valued member.
pub(crate) fn attributes(node: &kastalia_domain::graph::Node) -> Vec<(String, Property)> {
    node.visible_properties().filter(|(key, _)| !is_hidden(key)).map(|(key, property)| (key.clone(), property.clone())).collect()
}

/// A property's value as a person reads and types it: a page's title rather than its id.
pub(crate) fn shown_value(graph: &kastalia_domain::Graph, property: &Property) -> String {
    match property.kind {
        PropertyKind::Node => NodeId::parse(property.value.trim())
            .filter(|id| graph.node(*id).is_some())
            .map_or_else(|| property.value.clone(), |id| graph.page_title(id)),
        _ => property.value.clone(),
    }
}

/* === Private Functions === */

/// Whether `key` has its own place, so the Attributes table leaves it out.
fn is_hidden(key: &str) -> bool {
    key == FAVORITE || key == PARENT || key == ALIAS || key.contains('/') || metadata::is_reserved(key) || layout::is_setting(key)
}

/// What to store for `text` typed as `kind`, or why it does not read as that kind.
fn stored_value(graph: &kastalia_domain::Graph, kind: PropertyKind, text: &str) -> Result<String, String> {
    match kind {
        PropertyKind::Number => text.parse::<f64>().map(|_| text.to_owned()).map_err(|_| format!("“{text}” is not a number.")),
        PropertyKind::Date => is_date(text).then(|| text.to_owned()).ok_or_else(|| format!("Write a date as YYYY-MM-DD, not “{text}”.")),
        PropertyKind::Checkbox => match text {
            "true" | "false" => Ok(text.to_owned()),
            _ => Err("A checkbox is true or false.".to_owned()),
        },
        PropertyKind::Node => {
            let title = text.trim_start_matches("[[").trim_end_matches("]]").trim();
            graph.find_page(title).map(|id| id.to_string()).ok_or_else(|| format!("No page is named “{title}”."))
        }
        PropertyKind::Text | PropertyKind::Clock => Ok(text.to_owned()),
    }
}

/// Whether `text` is a calendar date written as `YYYY-MM-DD`.
fn is_date(text: &str) -> bool {
    let mut parts = text.split('-');
    let (Some(year), Some(month), Some(day), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else { return false };
    if year.len() != 4 || month.len() != 2 || day.len() != 2 {
        return false;
    }
    let (Ok(year), Ok(month), Ok(day)) = (year.parse::<i32>(), month.parse::<u8>(), day.parse::<u8>()) else { return false };
    time::Month::try_from(month).is_ok_and(|month| time::Date::from_calendar_date(year, month, day).is_ok())
}

/// Opens the dialog for the form's page.
fn open(window: &mut Window, cx: &mut App, outliner: WeakEntity<Outliner>) {
    window.open_dialog(cx, move |dialog, window, cx| {
        let (viewport, rem) = (window.viewport_size(), window.rem_size());
        let width = ui(WIDTH).to_pixels(rem).min(viewport.width - px(MARGIN));
        let height = ui(HEIGHT).to_pixels(rem).min(viewport.height - px(MARGIN * 4.));
        let sidebar = ui(SIDEBAR_WIDTH).to_pixels(rem);
        let palette = Palette::get(cx);
        let (body, title) = match outliner.upgrade() {
            Some(entity) => {
                let this = entity.read(cx);
                let title = this.page_form.page.map(|page| this.workspace.read(|graph| graph.display_title(page))).unwrap_or_default();
                let state = this.page_form.state.clone();
                let [general, attributes, layout, export] = pages(&entity, cx);
                let body = Settings::new("page-settings")
                    .state(&state)
                    .sidebar_width(sidebar)
                    .with_group_variant(GroupBoxVariant::Outline)
                    .section(SettingSection::new("Page").page(general).page(attributes).page(layout).page(export))
                    .into_any_element();
                (body, title)
            }
            None => (div().into_any_element(), String::new()),
        };
        dialog
            .title(
                h_stack()
                    .min_w_0()
                    .gap_3()
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family(crate::theme::serif_family())
                            .text_size(ui(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Page Settings"),
                    )
                    .child(div().min_w_0().truncate().text_size(ui(14.)).text_color(palette.muted).child(title)),
            )
            .w(width)
            .overlay(true)
            .overlay_closable(true)
            .keyboard(true)
            .child(div().h(height).w_full().child(body))
    });
}

/// Every page of the dialog, in the order the page list shows them.
fn pages(entity: &Entity<Outliner>, cx: &App) -> [SettingPage; 4] {
    [general(entity, cx), attributes_page(entity, cx), layout_page(entity), export_page(entity)]
}

/// A text field in a row.
fn field(input: Entity<InputState>, disabled: bool) -> impl Fn(&mut Window, &mut App) -> AnyElement + 'static {
    move |_, _| div().w(ui(FIELD)).child(Input::new(&input).small().disabled(disabled)).into_any_element()
}

/// General: the title, other names, description and tags.
fn general(entity: &Entity<Outliner>, cx: &App) -> SettingPage {
    let this = entity.read(cx);
    let form = &this.page_form;
    let journal = form.page.is_none_or(|page| this.workspace.read(|graph| graph.node(page).is_none_or(|node| node.journal.is_some())));
    let title = Row::new("Title", field(form.title.clone(), journal))
        .description(if journal { "A journal page is named by its date." } else { "Renaming updates every link to this page." })
        .keywords(["name", "rename"]);
    let aliases = Row::new("Aliases", field(form.aliases.clone(), false))
        .description("Other names that link here, such as an abbreviation.")
        .keywords(["alias", "names"]);
    let description = Row::new("Description", field(form.description.clone(), false))
        .description("Shown under the title and in All Pages.")
        .keywords(["summary"]);
    let tags = Row::new("Tags", field(form.tags.clone(), false)).description("The kinds of thing this page is.").keywords(["tag", "class"]);
    page("General").group(SettingGroup::new().item(title.item()).item(aliases.item()).item(description.item()).item(tags.item()))
}

/// Attributes: a row per attribute with its value, its type and a Remove button, then a row to
/// add one.
fn attributes_page(entity: &Entity<Outliner>, cx: &App) -> SettingPage {
    let this = entity.read(cx);
    let form = &this.page_form;
    let listed: Vec<(String, Property)> =
        form.page.and_then(|page| this.workspace.read(|graph| graph.node(page).map(attributes))).unwrap_or_default();
    let rows = listed.into_iter().map(|(key, property)| {
        let input = form.value_field(&key);
        let outliner = entity.downgrade();
        let (name, kind) = (key.clone(), property.kind);
        let fallback = property.value.clone();
        Row::new(key.clone(), move |_, _| {
            let value = match (kind, input.clone()) {
                (PropertyKind::Checkbox, _) => {
                    let (outliner, name) = (outliner.clone(), name.clone());
                    let checked = fallback.trim() == "true";
                    Switch::new(SharedString::from(format!("attribute-{name}")))
                        .checked(checked)
                        .on_click(move |on: &bool, window, cx| {
                            let (name, text) = (name.clone(), on.to_string());
                            outliner
                                .update(cx, |this, cx| {
                                    if let Some(page) = this.page_form.page {
                                        this.set_attribute(page, &name, PropertyKind::Checkbox, &text, window, cx);
                                    }
                                })
                                .ok();
                        })
                        .into_any_element()
                }
                (_, Some(input)) => div().w(ui(180.)).child(Input::new(&input).small()).into_any_element(),
                (_, None) => div().w(ui(180.)).truncate().child(fallback.clone()).into_any_element(),
            };
            let choices = KINDS
                .iter()
                .map(|&(each, label)| {
                    let (outliner, name) = (outliner.clone(), name.clone());
                    let pick: Pick = Rc::new(move |window, cx| {
                        outliner.update(cx, |this, cx| this.retype_attribute(&name, each, window, cx)).ok();
                    });
                    (label.to_owned(), each == kind, pick)
                })
                .collect();
            let remove = {
                let (outliner, name) = (outliner.clone(), name.clone());
                Button::new(SharedString::from(format!("remove-attribute-{name}")))
                    .icon(Icon::empty().path("icons/trash.svg"))
                    .ghost()
                    .xsmall()
                    .tooltip("Remove Attribute")
                    .on_click(move |_, window, cx| {
                        outliner.update(cx, |this, cx| this.remove_attribute(&name, window, cx)).ok();
                    })
            };
            h_stack()
                .gap_2()
                .child(value)
                .child(h_stack().w(ui(112.)).justify_end().child(dropdown_owned(format!("attribute-kind-{name}"), choices)))
                .child(remove)
                .into_any_element()
        })
        .item()
    });
    let add = {
        let outliner = entity.downgrade();
        let (key, value, kind) = (form.new_key.clone(), form.new_value.clone(), form.new_kind);
        Row::new("Add Attribute", move |_, _| {
            let choices = KINDS
                .iter()
                .map(|&(each, label)| {
                    let outliner = outliner.clone();
                    let pick: Pick = Rc::new(move |_, cx| {
                        outliner
                            .update(cx, |this, cx| {
                                this.page_form.new_kind = each;
                                cx.notify();
                            })
                            .ok();
                    });
                    (label.to_owned(), each == kind, pick)
                })
                .collect();
            let adder = outliner.clone();
            v_stack()
                .gap_2()
                .items_end()
                .child(
                    h_stack()
                        .gap_2()
                        .child(div().w(ui(120.)).child(Input::new(&key).small()))
                        .child(div().w(ui(140.)).child(Input::new(&value).small())),
                )
                .child(h_stack().gap_2().child(dropdown("new-attribute-kind", choices)).child(
                    Button::new("add-attribute").label("Add").small().outline().on_click(move |_, window, cx| {
                        adder.update(cx, |this, cx| this.add_attribute(window, cx)).ok();
                    }),
                ))
                .into_any_element()
        })
        .description("A page can be the value of a Page attribute; type its title.")
        .keywords(["property", "new", "key", "value"])
    };
    let error = form.error.clone();
    let group = SettingGroup::new().items(rows);
    let page = page("Attributes");
    let page = match group_is_empty(&this.page_form, &this.workspace) {
        true => page,
        false => page.group(group),
    };
    let adding = SettingGroup::new().item(add.item());
    let adding = match error {
        Some(error) => adding.description(error),
        None => adding,
    };
    page.group(adding)
}

/// Whether the page has no attributes to list.
fn group_is_empty(form: &PageForm, workspace: &kastalia_runtime::Workspace) -> bool {
    form.page.is_none_or(|page| workspace.read(|graph| graph.node(page).is_none_or(|node| attributes(node).is_empty())))
}

/// [`dropdown`] with an id made at run time.
fn dropdown_owned(id: String, choices: Vec<(String, bool, Pick)>) -> impl IntoElement {
    let current = choices.iter().find(|(_, checked, _)| *checked).map(|(name, ..)| name.clone()).unwrap_or_default();
    use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
    Button::new(SharedString::from(id)).label(current).small().outline().dropdown_caret(true).dropdown_menu_with_anchor(
        Anchor::TopRight,
        move |menu, _, _| {
            choices.iter().fold(menu, |menu, (name, checked, pick)| {
                let pick = pick.clone();
                menu.item(PopupMenuItem::new(name.clone()).checked(*checked).on_click(move |_, window, cx| pick(window, cx)))
            })
        },
    )
}

/// Layout: Document Layout and whether blocks start folded.
fn layout_page(entity: &Entity<Outliner>) -> SettingPage {
    let document = {
        let outliner = entity.downgrade();
        Row::new("Document Layout", move |_, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            let this = entity.read(cx);
            let Some(page) = this.page_form.page else { return div().into_any_element() };
            let checked = this.is_document(page);
            let outliner = outliner.clone();
            Switch::new("page-document-layout")
                .checked(checked)
                .on_click(move |_, _, cx| {
                    outliner.update(cx, |this, cx| this.toggle_document(page, cx)).ok();
                })
                .into_any_element()
        })
        .description("Blocks show as paragraphs, without bullets, as PDF export prints them.")
        .keywords(["paragraphs", "bullets", "outline"])
    };
    let collapse = {
        let outliner = entity.downgrade();
        Row::new("Collapse Blocks", move |_, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            let this = entity.read(cx);
            let own = this.page_form.page.and_then(|page| this.workspace.read(|graph| graph.node(page).and_then(layout::collapse)));
            let app = if this.settings.editor.collapsed { "App Setting (Collapsed)" } else { "App Setting (Expanded)" };
            let choices = [(app, None), ("Collapsed", Some(true)), ("Expanded", Some(false))]
                .into_iter()
                .map(|(label, choice)| {
                    let outliner = outliner.clone();
                    let pick: Pick = Rc::new(move |_, cx| {
                        let value = choice.map(|folded| if folded { COLLAPSED } else { EXPANDED });
                        outliner.update(cx, |this, cx| this.set_page_setting(COLLAPSE, value, cx)).ok();
                    });
                    (label.to_owned(), choice == own, pick)
                })
                .collect();
            dropdown("page-collapse", choices).into_any_element()
        })
        .description("Whether blocks with children start folded when this page opens.")
        .keywords(["fold", "expand", "default"])
    };
    page("Layout").group(SettingGroup::new().item(document.item()).item(collapse.item()))
}

/// Export: the PDF template for this page, whether websites show it, and a way to export it.
fn export_page(entity: &Entity<Outliner>) -> SettingPage {
    let template = {
        let outliner = entity.downgrade();
        Row::new("PDF Template", move |_, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            let this = entity.read(cx);
            let own = this.page_form.page.and_then(|page| this.page_export_template(page));
            let app = "Default (template.typ)".to_owned();
            let mut names = kastalia_export::template::names(&this.typst.project);
            if let Some(missing) = own.clone().filter(|name| name != BUILT_IN_TEMPLATE && !names.contains(name)) {
                names.push(missing);
            }
            let choices = std::iter::once((app, None))
                .chain(std::iter::once(("Built-In".to_owned(), Some(BUILT_IN_TEMPLATE.to_owned()))))
                .chain(names.into_iter().map(|name| (name.clone(), Some(name))))
                .map(|(label, choice)| {
                    let (outliner, checked) = (outliner.clone(), choice == own);
                    let pick: Pick = Rc::new(move |_, cx| {
                        let choice = choice.clone();
                        outliner.update(cx, |this, cx| this.set_page_setting(EXPORT_TEMPLATE, choice.as_deref(), cx)).ok();
                    });
                    (label, checked, pick)
                })
                .collect();
            dropdown("page-export-template", choices).into_any_element()
        })
        .description("The Typst template this page is exported with. Add more in the templates folder of Graph > Open Typst Folder.")
        .keywords(["pdf", "typst"])
    };
    let export = {
        let outliner = entity.downgrade();
        Row::new("Export as PDF", move |_, _| {
            let outliner = outliner.clone();
            Button::new("page-export-pdf").label("Export…").small().outline().on_click(move |_, window, cx| {
                window.close_dialog(cx);
                outliner
                    .update(cx, |this, cx| {
                        let page = this.page_form.page;
                        this.open_export(page, crate::export::Format::Pdf, window, cx);
                    })
                    .ok();
            })
        })
        .description("Choose the pages under it and the PDF standard in the next step.")
    };
    let public = {
        let outliner = entity.downgrade();
        Row::new("Public on Website", move |_, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            let this = entity.read(cx);
            let (own, by_default) = this.workspace.read(|graph| {
                let node = this.page_form.page.and_then(|page| graph.node(page));
                (node.and_then(website::public), graph.public_by_default())
            });
            let default = if by_default { "Graph Default (Public)" } else { "Graph Default (Private)" };
            let choices = [(default, None), ("Public", Some(true)), ("Private", Some(false))]
                .map(|(label, choice)| {
                    let outliner = outliner.clone();
                    let pick: Pick = Rc::new(move |_, cx| {
                        outliner
                            .update(cx, |this, cx| {
                                let Some(page) = this.page_form.page else { return };
                                let result = this.workspace.apply(website::set_public(page, choice));
                                this.report(result);
                                cx.notify();
                            })
                            .ok();
                    });
                    (label.to_owned(), choice == own, pick)
                })
                .to_vec();
            dropdown("page-public", choices).into_any_element()
        })
        .description("Whether a website exported from this graph shows the page. The graph's default is in Settings > Graphs.")
        .keywords(["private", "publish", "html"])
    };
    page("Export").group(SettingGroup::new().item(template.item()).item(export.item()).item(public.item()))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    // Explicit Imports: GPUI's Glob Would Shadow the Built-In Test Attribute.
    use super::{ALIAS, COLLAPSE, EXPORT_TEMPLATE, FAVORITE, PARENT, is_date, is_hidden, layout, metadata};

    #[test]
    fn dates_must_be_real_calendar_days() {
        assert!(is_date("2026-12-20"));
        assert!(is_date("2024-02-29"));
        assert!(!is_date("2026-02-30"));
        assert!(!is_date("2026-1-2"));
        assert!(!is_date("today"));
    }

    #[test]
    fn page_settings_and_metadata_are_not_free_attributes() {
        for key in [FAVORITE, PARENT, ALIAS, metadata::DESCRIPTION, metadata::TAGS, "tags/acme", layout::LAYOUT, COLLAPSE, EXPORT_TEMPLATE]
        {
            assert!(is_hidden(key), "{key} has its own place");
        }
        assert!(!is_hidden("status"));
    }
}
