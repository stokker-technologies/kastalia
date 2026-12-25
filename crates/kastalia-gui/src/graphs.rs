/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Graphs view: a section per place that keeps graphs, this device first, then every server account.
// A graph that syncs with two servers shows in both.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kastalia_engine::sync::{Role, ServerGraph, login};
use kastalia_registry::{Auth, Remote};
use kastalia_server::plans::show_size;

// Local Imports
use crate::add_graph::AddMode;
use crate::app::Outliner;
use crate::components::{LIST_ROW, ListRow, LongList, h_stack, icon, label, matches_words, v_stack};
use crate::page::column;
use crate::server_settings::{ms, now, until};
use crate::theme::{Palette, mono_family, ui};
use crate::views::heading;

/* === Constants === */

/// Lists longer than this get a filter line.
pub(crate) const FILTER_FROM: usize = 8;

/// The window height above and below the list of the only place: the toolbar, heading and the place's
/// own lines.
const RESERVED: f32 = 300.;

/// How many graphs each of several places shows before its list scrolls.
const SHOWN: usize = 8;

/// The widths of a row's size, button and menu, so they line up from row to row and place to place.
const SIZE: f32 = 76.;
const ACTION: f32 = 88.;
const MENU: f32 = 28.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The Graphs view and its Remove Graph dialog.
pub struct GraphsView {
    /// The filter line, shown once the list is long.
    pub(crate) filter: Entity<InputState>,

    /// The graph name typed to confirm deleting it.
    confirm: Entity<InputState>,

    /// How the dialog removes its graph.
    removal: Removal,
}

/// Somewhere graphs are kept: this device or a server account.
#[derive(Clone, Debug, Default)]
struct Place {
    /// The server account, by url and account id; `None` for this device.
    key: Option<(String, String)>,
    name: String,
    description: String,

    /// The server's address, or the folder new graphs go to.
    address: String,

    /// The operator's own words about the server.
    tags: Vec<String>,

    /// The bytes used, and the most a plan allows.
    used: u64,
    limit: Option<u64>,

    /// When graphs beyond what a plan that ended keeps are deleted, in Unix milliseconds; 0 when none
    /// are.
    goes_at: i64,

    /// Where to choose a plan; empty when there are none.
    plans: String,
    logged_out: bool,
}

/* === Enums === */

/// A graph in a place.
enum Kept {
    /// On this device, with its place in the registry.
    Here(usize, kastalia_registry::Graph),

    /// On the server only.
    There(ServerGraph),
}

/* === Traits === */

/* === Implementations === */

impl GraphsView {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            filter: cx.new(|cx| InputState::new(window, cx).placeholder("Filter graphs by name")),
            confirm: cx.new(|cx| InputState::new(window, cx).placeholder("Graph name")),
            removal: Removal::default(),
        }
    }
}

impl Place {
    /// How much is used there, such as `6 GiB / 128 GiB`: the limit shows only where there is one.
    fn room(&self) -> String {
        match self.limit {
            Some(limit) => format!("{} / {}", show_size(self.used), show_size(limit)),
            None => show_size(self.used),
        }
    }
}

impl Outliner {
    /// One section per place that keeps graphs: this device, then each server.
    pub(crate) fn render_graphs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let total = self.registry.graphs.len();
        let places = self.places();
        let filter = Input::new(&self.graphs.filter).small();
        let filtered = total > FILTER_FROM || self.server.facts.values().any(|facts| facts.graphs.len() > FILTER_FROM);
        let only = places.len() == 1;
        let sections: Vec<_> = places.into_iter().enumerate().map(|(index, place)| self.render_place(index, place, only, cx)).collect();
        column(cx)
            .pt_10()
            .child(
                h_stack().child(div().flex_1().child(heading("Graphs", &count(total, "graph here", "graphs here")))).child(
                    h_stack().pb_6().gap_2().when(filtered, |tools| tools.child(div().w(ui(200.)).child(filter))).child(
                        Button::new("graphs-add-server")
                            .label("Add Server…")
                            .small()
                            .outline()
                            .on_click(cx.listener(|this, _, window, cx| this.open_add_server(window, cx))),
                    ),
                ),
            )
            .children(self.server.error.clone().map(|error| div().pb_4().text_size(ui(13.)).text_color(palette.danger).child(error)))
            .child(v_stack().gap_8().pb_10().children(sections))
    }

    /// Where graphs can be kept: this device, then the servers it knows, in the order they were added.
    fn places(&self) -> Vec<Place> {
        let sizes = |graph: &kastalia_registry::Graph| self.server.sizes.get(&graph.path).copied().unwrap_or(0);
        let device = Place {
            key: None,
            name: "On This Device".into(),
            description: "Graphs that stay on this computer.".into(),
            address: self.library().display().to_string(),
            used: self.registry.graphs.iter().filter(|graph| !self.is_kept_elsewhere(graph)).map(sizes).sum(),
            ..Place::default()
        };
        let servers = self.registry.servers.iter().map(|server| {
            let facts = self.server.facts.get(&(server.url.clone(), server.account.clone())).cloned().unwrap_or_default();
            let named =
                |text: String| if text.is_empty() { format!("Graphs of {} that sync with this server.", server.name) } else { text };
            Place {
                key: Some((server.url.clone(), server.account.clone())),
                name: server.label().to_owned(),
                description: named(facts.description),
                address: server.url.clone(),
                tags: facts.tags,
                used: facts.plan.used,
                limit: facts.plan.storage,
                goes_at: facts.plan.deleted_at,
                plans: facts.plan.url,
                logged_out: server.logged_out,
            }
        });
        std::iter::once(device).chain(servers).collect()
    }

    /// Whether a graph shows in the section of a server, rather than under On This Device.
    fn is_kept_elsewhere(&self, graph: &kastalia_registry::Graph) -> bool {
        graph.remotes.iter().any(|remote| remote.is_server() && self.registry.server(&remote.url, &remote.account).is_some())
    }

    /// The graphs of a place whose names hold the filter's text: those here first, then the ones that
    /// are only on the server.
    fn kept_in(&self, key: Option<&(String, String)>, cx: &App) -> Vec<Kept> {
        let filter = self.graphs.filter.read(cx).value();
        let here = self.shown_graphs(cx).into_iter().filter(|(_, graph)| match key {
            None => !self.is_kept_elsewhere(graph),
            Some((url, account)) => {
                graph.remotes.iter().any(|remote| remote.is_server() && remote.url == *url && remote.account == *account)
            }
        });
        let mut kept: Vec<Kept> = here.map(|(index, graph)| Kept::Here(index, graph)).collect();
        if let Some((url, account)) = key
            && let Some(facts) = self.server.facts.get(&(url.clone(), account.clone()))
        {
            let there = facts.graphs.iter().filter(|graph| self.registry.synced(url, account, &graph.id, &graph.name).is_none());
            kept.extend(there.filter(|graph| matches_words(&filter, &[&graph.name])).cloned().map(Kept::There));
        }
        kept
    }

    /// The registered graphs whose names hold the filter's text, with their places in the registry.
    pub(crate) fn shown_graphs(&self, cx: &App) -> Vec<(usize, kastalia_registry::Graph)> {
        let filter = self.graphs.filter.read(cx).value();
        self.registry
            .graphs
            .iter()
            .enumerate()
            .filter(|(_, graph)| matches_words(&filter, &[&graph.name]))
            .map(|(index, graph)| (index, graph.clone()))
            .collect()
    }

    /// A place with its name, what it is for, its size and its graphs. The only one there is takes the
    /// window's height.
    fn render_place(&self, index: usize, place: Place, only: bool, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        let note = |text: String| div().text_size(ui(13.)).text_color(palette.muted).child(text);
        let key = place.key.clone();
        let rows = self.kept_in(key.as_ref(), cx).len();
        let list = LongList::new(
            ("graph-rows", index),
            rows,
            LIST_ROW,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let kept = this.kept_in(key.as_ref(), cx);
                range.map(|row| this.render_kept(row, &kept[row], key.as_ref(), cx)).collect::<Vec<_>>()
            }),
        )
        .empty(match (self.graphs.filter.read(cx).value().is_empty(), place.logged_out) {
            (false, _) => "No graph matches the filter.",
            (true, true) => "Log in to see the graphs on this server.",
            (true, false) => "No graphs yet.",
        });
        let list = if only { list.fill_window(RESERVED) } else { list.visible(SHOWN) };
        let goes = (place.goes_at != 0).then(|| {
            note(format!(
                "Your plan ended. The newest graphs, beyond the ones it keeps, are deleted here {}.",
                until(now(), ms(place.goes_at))
            ))
            .text_color(palette.danger)
        });
        v_stack()
            .gap_1()
            .child(
                h_stack()
                    .gap_2()
                    .child(div().min_w_0().truncate().text_size(ui(16.)).font_weight(FontWeight::SEMIBOLD).child(place.name.clone()))
                    .children(place.tags.iter().map(|tag| {
                        div()
                            .flex_none()
                            .px_1p5()
                            .rounded_sm()
                            .bg(palette.plate)
                            .text_size(ui(11.))
                            .text_color(palette.muted)
                            .child(tag.clone())
                    }))
                    .child(div().flex_1())
                    .child(div().flex_none().text_size(ui(13.)).text_color(palette.muted).child(place.room()))
                    .child(self.place_action(index, &place, cx))
                    .child(self.place_menu(index, &place, cx)),
            )
            .child(note(place.description.clone()))
            .child(
                div()
                    .truncate()
                    .pb_1()
                    .font_family(mono_family())
                    .text_size(ui(12.))
                    .text_color(palette.faint)
                    .child(place.address.clone()),
            )
            .children(goes)
            .child(list)
    }

    /// The button of a place: New Graph, or Log In where this device is logged out.
    fn place_action(&self, index: usize, place: &Place, cx: &mut Context<Self>) -> Button {
        let key = place.key.clone();
        let button = Button::new(("graph-place", index)).small().outline();
        match key {
            None => {
                button.label("New Graph…").on_click(cx.listener(|this, _, window, cx| this.open_add_graph(AddMode::Create, window, cx)))
            }
            Some((url, account)) if place.logged_out => button.label("Log In").on_click(cx.listener(move |this, _, window, cx| {
                if !this.log_in_again(&url, &account, window, cx) {
                    this.open_add_server(window, cx);
                    this.use_server_preset(&url, window, cx);
                    // The Honest Answer Would Be Yes, but That Account Is Gone.
                    if this.is_unreadable(&url, &account) {
                        this.sign_in.returning = Some(false);
                    }
                }
            })),
            Some((url, account)) => button.label("New Graph…").on_click(cx.listener(move |this, _, window, cx| {
                this.server.session = this.account_session(&url, &account);
                this.open_add_graph(AddMode::Connect, window, cx);
            })),
        }
    }

    /// What else can be done about a place.
    fn place_menu(&self, index: usize, place: &Place, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        type Act = fn(&mut Outliner, &(String, String), &mut Window, &mut Context<Outliner>);
        let plans = place.plans.clone();
        let mut items: Vec<(&'static str, Act)> = match &place.key {
            None => vec![("Choose Library Folder…", |this, _, window, cx| this.choose_library(window, cx))],
            Some(_) if place.logged_out => {
                vec![("Remove Server…", |this, (url, account), window, cx| this.open_forget_account(url, account, window, cx))]
            }
            Some(_) => vec![
                ("Devices…", |this, (url, account), window, cx| this.open_devices(url, account, window, cx)),
                ("Add a Device…", |this, (url, account), window, cx| this.open_add_device(url, account, window, cx)),
                ("Log Out…", |this, (url, account), window, cx| this.open_log_out(url, account, window, cx)),
            ],
        };
        if login::is_web(&plans) && !place.logged_out {
            items.insert(0, ("Choose a Plan", |this, key, _, cx| this.choose_plan(key, cx)));
        }
        let (outliner, key) = (cx.entity().downgrade(), place.key.clone().unwrap_or_default());
        Button::new(("graph-place-menu", index)).icon(Icon::empty().path("icons/ellipsis.svg")).small().ghost().dropdown_menu_with_anchor(
            Anchor::TopRight,
            move |menu, _, _| {
                items.iter().fold(menu, |menu, (title, act)| {
                    let (outliner, key, act) = (outliner.clone(), key.clone(), *act);
                    menu.item(PopupMenuItem::new(*title).on_click(move |_, window, cx| {
                        outliner.update(cx, |this, cx| act(this, &key, window, cx)).ok();
                    }))
                })
            },
        )
    }

    /// Opens the page of the login service where people choose a plan.
    pub(crate) fn choose_plan(&mut self, key: &(String, String), cx: &mut Context<Self>) {
        // The Server Names This Address, So Only a Web Page Opens.
        if let Some(facts) = self.server.facts.get(key)
            && login::is_web(&facts.plan.url)
        {
            cx.open_url(&facts.plan.url);
        }
    }

    fn render_kept(&self, row: usize, kept: &Kept, key: Option<&(String, String)>, cx: &mut Context<Self>) -> AnyElement {
        match (kept, key) {
            (Kept::Here(index, graph), _) => self.render_graph_row(row, *index, graph, key, cx),
            (Kept::There(graph), Some(key)) => self.render_server_row(row, graph, key, cx),
            (Kept::There(_), None) => div().into_any_element(),
        }
    }

    /// A graph that is on the server only, with Sync Here.
    fn render_server_row(&self, row: usize, graph: &ServerGraph, key: &(String, String), cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let arriving = self.is_arriving(&graph.id);
        let state = if arriving { "Copying it here…" } else { "Not on this device" };
        let detail = if graph.role == Role::Owner { state.to_owned() } else { format!("Shared with you · {state}") };
        let (key, id, name) = (key.clone(), graph.id.clone(), graph.name.clone());
        let sync = Button::new(SharedString::from(format!("graph-sync-{id}")))
            .label("Sync Here")
            .small()
            .outline()
            .w_full()
            .disabled(arriving)
            .on_click(cx.listener(move |this, _, window, cx| this.sync_here(&key, id.clone(), name.clone(), window, cx)));
        ListRow::new(row, graph.name.clone())
            .detail(detail)
            .leading(div().w(ui(16.)))
            .trailing(size_cell(graph.size, &palette))
            .trailing(div().w(ui(ACTION)).child(sync))
            // Where the Rows of Graphs Here Have Their Menu, So the Buttons Line Up.
            .trailing(div().w(ui(MENU)))
            .into_any_element()
    }

    /// The graph at `index` of the registry, drawn as row `row` of the section `key`: the default star,
    /// its name, where else it syncs, its size, Open and a menu.
    fn render_graph_row(
        &self, row: usize, index: usize, graph: &kastalia_registry::Graph, key: Option<&(String, String)>, cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.palette;
        let current = graph.name.eq_ignore_ascii_case(&self.graph_name);
        let default = self.registry.is_default(&graph.name);
        let (star, open) = (graph.name.clone(), graph.name.clone());
        let star = div()
            .id(("graph-default", index))
            .cursor_pointer()
            .when(!default, |star| star.opacity(0.).group_hover("graph-row", |style| style.opacity(1.)))
            .child(icon(if default { "star-fill" } else { "star" }, if default { palette.bronze } else { palette.faint }, 16.))
            .tooltip(move |window, cx| Tooltip::new(if default { "Default Graph" } else { "Set as Default Graph" }).build(window, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.set_default_graph(&star, cx)));
        let open = match current {
            true => h_stack().justify_center().child(label("Current", &palette)).into_any_element(),
            false => Button::new(("graph-open", index))
                .label("Open")
                .small()
                .outline()
                .w_full()
                .on_click(cx.listener(move |this, _, window, cx| this.switch_graph(&open, window, cx)))
                .into_any_element(),
        };
        let on_server = key.and_then(|key| {
            let remote = graph.remotes.iter().find(|remote| remote.is_server() && remote.url == key.0 && remote.account == key.1)?;
            self.server.facts.get(key)?.graphs.iter().find(|on_server| on_server.id == remote.graph)
        });
        let size = on_server.map_or_else(|| self.server.sizes.get(&graph.path).copied().unwrap_or(0), |on_server| on_server.size);
        let detail = self.where_else(graph, key, current, on_server.is_some_and(|on_server| on_server.role != Role::Owner));
        let mut row = ListRow::new(row, graph.name.clone()).detail(detail).leading(star);
        if let Some(badge) = crate::security::encryption_badge(("graph-encrypted", index), graph, &palette) {
            row = row.trailing(badge);
        }
        div()
            .group("graph-row")
            .child(
                row.trailing(size_cell(size, &palette))
                    .trailing(div().w(ui(ACTION)).child(open))
                    .trailing(div().w(ui(MENU)).child(self.graph_menu(index, graph, current, cx))),
            )
            .into_any_element()
    }

    /// Where a graph on this device stands, in the section `key`: how syncing goes while it is open,
    /// and which other places have it.
    fn where_else(&self, graph: &kastalia_registry::Graph, key: Option<&(String, String)>, current: bool, shared: bool) -> String {
        let is_here = |remote: &Remote| key.is_some_and(|key| remote.url == key.0 && remote.account == key.1);
        let mut parts = Vec::new();
        if shared {
            parts.push("Shared with you".to_owned());
        }
        if let Some(remote) = graph.remotes.iter().find(|remote| is_here(remote)) {
            let logged_out = self.registry.server(&remote.url, &remote.account).is_some_and(|server| server.logged_out);
            let state = match current {
                true => self.peers.describe(remote),
                false => logged_out.then(|| "Logged out".to_owned()),
            };
            parts.push(state.unwrap_or_else(|| "On this device".to_owned()));
        }
        parts.extend(graph.remotes.iter().filter(|remote| !is_here(remote)).map(|remote| {
            match self.registry.server(&remote.url, &remote.account).filter(|_| remote.is_server()) {
                Some(server) => format!("Also on {}", server.label()),
                None => describe_remote(remote),
            }
        }));
        if parts.is_empty() {
            return graph.path.parent().unwrap_or(&graph.path).display().to_string();
        }
        parts.join(" · ")
    }

    /// What else can be done with a graph on this device.
    fn graph_menu(
        &self, index: usize, graph: &kastalia_registry::Graph, current: bool, cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        // The Open Graph Can Be Removed When Another Can Take Its Place; the Only Graph Cannot.
        let removable = !current || self.fallback_graph(&graph.name).is_some();
        let remotes: Vec<Remote> = graph.remotes.iter().filter(|remote| remote.auth != Auth::Invite).cloned().collect();
        let (outliner, name) = (cx.entity().downgrade(), graph.name.clone());
        Button::new(("graph-menu", index)).icon(Icon::empty().path("icons/ellipsis.svg")).small().ghost().dropdown_menu_with_anchor(
            Anchor::TopRight,
            move |menu, _, _| {
                let item = |title: &'static str, act: fn(&mut Self, &str, &mut Window, &mut Context<Self>)| {
                    let (outliner, name) = (outliner.clone(), name.clone());
                    PopupMenuItem::new(title).on_click(move |_, window, cx| {
                        outliner.update(cx, |this, cx| act(this, &name, window, cx)).ok();
                    })
                };
                let menu = menu.item(item("Publish to Server…", Self::open_publish)).item(item("Rename…", Self::open_rename_graph));
                let menu = remotes.iter().fold(menu, |menu, remote| {
                    let (outliner, name, remote) = (outliner.clone(), name.clone(), remote.clone());
                    let title = format!("Disconnect from {}", remote.host());
                    menu.item(PopupMenuItem::new(title).on_click(move |_, window, cx| {
                        outliner.update(cx, |this, cx| this.disconnect_remote(&name, &remote, window, cx)).ok();
                    }))
                });
                menu.separator().item(item("Remove…", Self::confirm_remove).disabled(!removable))
            },
        )
    }

    /// Asks for a new name for the graph `name`.
    pub(crate) fn open_rename_graph(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(graph) = self.registry.get(name).cloned() else { return };
        self.graph_form.error = None;
        self.graph_form.name.update(cx, |input, cx| input.set_value(graph.name.clone(), window, cx));
        let outliner = cx.entity().downgrade();
        let (body, confirm, run) = (outliner.clone(), outliner.clone(), outliner);
        let (old, body_name) = (graph.name.clone(), graph.name.clone());
        let synced = (!graph.remotes.is_empty()).then(|| graph.remotes.iter().map(Remote::host).collect::<Vec<_>>().join(", "));
        crate::dialog::Form::new("Rename Graph", move |window, cx| {
            run.update(cx, |this, cx| {
                let to = this.graph_form.name.read(cx).value().trim().to_owned();
                if this.rename_graph(&old, &to, cx) {
                    window.close_dialog(cx);
                }
            })
            .ok();
        })
        .body(move |_, cx| {
            let Some(this) = body.upgrade() else { return div().into_any_element() };
            let this = this.read(cx);
            let palette = this.palette;
            let open = body_name.eq_ignore_ascii_case(&this.graph_name);
            let note = match (&synced, open) {
                (Some(server), _) => format!("Only its name on this device changes. On {server} it keeps its own name."),
                (None, true) => "Its folder keeps its name while the graph is open.".to_owned(),
                (None, false) => "Its folder is renamed too, when it is named after the graph.".to_owned(),
            };
            v_stack()
                .gap_2()
                .text_size(ui(14.))
                .child(Input::new(&this.graph_form.name).small())
                .child(div().text_size(ui(12.)).text_color(palette.faint).child(note))
                .when_some(this.graph_form.error.clone(), |body, error| {
                    body.child(div().text_size(ui(13.)).text_color(palette.danger).child(error))
                })
                .into_any_element()
        })
        .confirm(move |cx| {
            let this = confirm.upgrade()?;
            let empty = this.read(cx).graph_form.name.read(cx).value().trim().is_empty();
            Some(crate::dialog::Confirm::primary("Rename").enabled(!empty))
        })
        .keep_open()
        .open(window, cx);
        self.graph_form.name.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Renames the graph `name` to `to`, with everything kept under its name: its sign-ins, its
    /// recent pages, its approved agents and whether it opens on start. A closed graph's own folder
    /// is renamed too. Whether it was renamed; a failure shows in the dialog.
    pub(crate) fn rename_graph(&mut self, name: &str, to: &str, cx: &mut Context<Self>) -> bool {
        if self.refuse_busy(name, cx) {
            return false;
        }
        let open = name.eq_ignore_ascii_case(&self.graph_name);
        let Some(was) = self.registry.get(name).map(|graph| graph.name.clone()) else { return false };
        let renamed = match self.registry.rename(name, to, !open) {
            Ok(graph) => graph.clone(),
            Err(error) => {
                self.graph_form.error = Some(error.to_string());
                cx.notify();
                return false;
            }
        };
        let old = self.settings_key(name);
        for remote in &renamed.remotes {
            let (from, into) = (remote.secret_key(&was), remote.secret_key(&renamed.name));
            if let Some(secret) = self.secrets.get(&from)
                && from != into
            {
                match self.secrets.set(&into, &secret) {
                    Ok(_) => {
                        if let Err(error) = self.secrets.delete(&from) {
                            tracing::warn!(%error, "cannot delete a renamed graph's old secret");
                        }
                    }
                    Err(error) => tracing::warn!(%error, "cannot move a renamed graph's secret"),
                }
            }
        }
        if let Some(recent) = self.settings.recent.remove(&old) {
            self.settings.recent.insert(renamed.name.clone(), recent);
        }
        if let Some(agents) = self.settings.agents.remove(&old) {
            self.settings.agents.insert(renamed.name.clone(), agents);
        }
        if let Some(pair) = self.settings.translate.remove(&old) {
            self.settings.translate.insert(renamed.name.clone(), pair);
        }
        if let Some(filter) = self.settings.graph_view.remove(&old) {
            self.settings.graph_view.insert(renamed.name.clone(), filter);
        }
        if self.settings.graph.as_deref().is_some_and(|graph| graph.eq_ignore_ascii_case(name)) {
            self.settings.graph = Some(renamed.name.clone());
        }
        if open {
            self.graph_name.clone_from(&renamed.name);
        }
        self.save_registry();
        self.save_settings();
        self.graph_form.error = None;
        self.inform(format!("Renamed {was} to {}.", renamed.name));
        cx.notify();
        true
    }

    /// The name `name` is stored under in the settings and the keychain: the graph's own spelling.
    fn settings_key(&self, name: &str) -> String {
        let keys = self.settings.recent.keys().chain(self.settings.agents.keys());
        keys.chain(self.settings.graph.iter()).find(|key| key.eq_ignore_ascii_case(name)).cloned().unwrap_or_else(|| name.to_owned())
    }

    /// The graph to open in place of `name` when `name` is removed while open: the default graph,
    /// or else the first other one on the list.
    pub(crate) fn fallback_graph(&self, name: &str) -> Option<String> {
        let others = || self.registry.graphs.iter().filter(|graph| !graph.name.eq_ignore_ascii_case(name));
        others().find(|graph| self.registry.is_default(&graph.name)).or_else(|| others().next()).map(|graph| graph.name.clone())
    }

    /// Opens another graph when `name` is the open one, then calls `then` to remove `name`. It is not
    /// called when there is no other graph or the open one cannot be left yet.
    fn leave_graph(
        &mut self, name: &str, window: &mut Window, cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if !name.eq_ignore_ascii_case(&self.graph_name) {
            return then(self, window, cx);
        }
        let Some(fallback) = self.fallback_graph(name) else {
            self.status = Some("Add another graph before removing the only one.".into());
            return cx.notify();
        };
        self.switch_then(&fallback, window, cx, move |this, opened, window, cx| {
            if opened {
                then(this, window, cx);
            }
        });
    }

    /// Asks how to remove a graph. A local graph comes off the list with its files kept, or is
    /// deleted with all its data; a graph synced with a server leaves this device only, or is
    /// deleted everywhere. Only the permanent choice asks for the graph's name. Removing the open
    /// graph opens the default graph, or another one, first.
    pub(crate) fn confirm_remove(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.graphs.confirm.update(cx, |input, cx| input.set_value("", window, cx));
        self.graphs.removal = Removal::default();
        let servers =
            self.registry.get(name).into_iter().flat_map(|g| &g.remotes).filter(|r| r.is_server()).map(Remote::host).collect::<Vec<_>>();
        let server = (!servers.is_empty()).then(|| servers.join(", "));
        let synced = server.is_some();
        let outliner = cx.entity().downgrade();
        let (body, confirm, run) = (outliner.clone(), outliner.clone(), outliner);
        let (name, confirm_name, run_name) = (name.to_owned(), name.to_owned(), name.to_owned());
        crate::dialog::Form::new("Remove Graph", move |window, cx| {
            run.update(cx, |this, cx| {
                let (name, removal) = (run_name.clone(), this.graphs.removal);
                this.leave_graph(&run_name, window, cx, move |this, window, cx| match (removal, synced) {
                    (Removal::Keep, false) => this.forget_graph(&name, cx),
                    (Removal::Destroy, false) => this.delete_graph(&name, format!("Deleted {name}; its data is in the trash."), cx),
                    (Removal::Keep, true) => this.leave_server_graph(&name, cx),
                    (Removal::Destroy, true) => this.delete_server_graph(&name, window, cx),
                });
            })
            .ok();
        })
        .body(move |_, cx| {
            body.upgrade().map_or_else(
                || div().into_any_element(),
                |this| this.read(cx).render_remove(&name, server.as_deref(), this.downgrade(), cx),
            )
        })
        .confirm(move |cx| {
            let this = confirm.upgrade()?;
            let this = this.read(cx);
            let (keep, destroy) = Removal::labels(synced);
            Some(match this.graphs.removal {
                Removal::Keep => crate::dialog::Confirm::primary(keep),
                Removal::Destroy => {
                    crate::dialog::Confirm::danger(destroy).enabled(this.graphs.confirm.read(cx).value().trim() == confirm_name)
                }
            })
        })
        .open(window, cx);
    }

    /// The graph that opens in place of `name` when it is removed, if `name` is the open one.
    fn replacing(&self, name: &str) -> Option<String> {
        name.eq_ignore_ascii_case(&self.graph_name).then(|| self.fallback_graph(name)).flatten()
    }

    /// The Remove Graph dialog's body: the two ways to remove `name`, and the name to type for the
    /// permanent one. `server` names the server a synced graph lives on.
    fn render_remove(&self, name: &str, server: Option<&str>, outliner: WeakEntity<Self>, _: &App) -> AnyElement {
        let palette = self.palette;
        let multiple = self.registry.get(name).is_some_and(|g| g.remotes.len() > 1);
        let removal = self.graphs.removal;
        let (keep, destroy) = Removal::labels(server.is_some());
        let (keep_text, destroy_text) = match server {
            None => (
                "Kastalia forgets it. Its folder and files stay where they are, so Add Graph can open it again.".to_owned(),
                "Moves the database, attached files and backups to the trash, and forgets its sign-in.".to_owned(),
            ),
            Some(server) => (
                format!(
                    "Stops syncing it here and moves this copy to the trash. It stays on {server}, so Add Graph > From Server can bring it back."
                ),
                format!("Deletes it on {server} for every device, then moves this copy to the trash. Only its owner can."),
            ),
        };
        let option = |id: &'static str, title: &'static str, text: String| {
            // The Radio's Text Column Is as Wide as the Radio, Beside Its Indicator, So the Text Leaves That Room.
            Radio::new(id).w_full().label(title).child(div().pr_6().text_size(ui(13.)).text_color(palette.muted).child(text))
        };
        let choose = outliner.clone();
        v_stack()
            .gap_3()
            .pt_1()
            .text_size(ui(14.))
            .child(div().child(format!("How should Kastalia remove {name}?")))
            .when_some(self.replacing(name), |body, fallback| {
                body.child(
                    div()
                        .text_size(ui(13.))
                        .text_color(palette.muted)
                        .child(format!("{name} is open, so Kastalia opens {fallback} first.")),
                )
            })
            .child(
                RadioGroup::vertical("removal")
                    .selected_index(Some(removal as usize))
                    .child(option("removal-keep", keep, keep_text))
                    .when(!multiple, |group| group.child(option("removal-destroy", destroy, destroy_text)))
                    .on_click(move |index, window, cx| {
                        let removal = if *index == Removal::Destroy as usize { Removal::Destroy } else { Removal::Keep };
                        choose
                            .update(cx, |this, cx| {
                                this.graphs.removal = removal;
                                if removal == Removal::Destroy {
                                    this.graphs.confirm.update(cx, |input, cx| input.focus(window, cx));
                                }
                                cx.notify();
                            })
                            .ok();
                    }),
            )
            .when(removal == Removal::Destroy, |body| {
                body.child(
                    v_stack()
                        .gap_1()
                        .child(div().text_size(ui(13.)).child(format!("Type {name} to confirm.")))
                        .child(Input::new(&self.graphs.confirm).small()),
                )
            })
            .into_any_element()
    }
}

/// How the Remove Graph dialog removes its graph, in the order it offers them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Removal {
    /// Keeps the graph's data: off the list for a local graph, off this device for a synced one.
    #[default]
    Keep = 0,
    /// Deletes the graph's data: here for a local graph, everywhere for a synced one.
    Destroy = 1,
}

impl Removal {
    /// The two choices' names, for a local or a server-synced graph.
    fn labels(synced: bool) -> (&'static str, &'static str) {
        if synced { ("Remove From This Device", "Delete Everywhere") } else { ("Remove From List", "Delete Permanently") }
    }
}

/* === Public Functions === */

/// `1 graph`, `2 graphs`: a count with its noun in the right number.
pub fn count(value: usize, one: &str, many: &str) -> String {
    format!("{value} {}", if value == 1 { one } else { many })
}

/* === Private Functions === */

/// A row's size, in a column of its own.
fn size_cell(size: u64, palette: &Palette) -> Div {
    let text = if size == 0 { String::new() } else { show_size(size) };
    div().w(ui(SIZE)).flex_none().text_right().text_size(ui(12.)).text_color(palette.muted).child(text)
}

/// Where a graph syncs, in a line: a server and who it syncs as, the PC it was joined from, or a
/// remote that never finished signing in, which Disconnect clears.
fn describe_remote(remote: &Remote) -> String {
    match remote.auth {
        Auth::Token if !remote.account.is_empty() => format!("Syncs with {} as {}", remote.host(), remote.who()),
        Auth::Invite if !remote.name.is_empty() => format!("Joined from {}", remote.name),
        Auth::Invite => "Joined from another PC".to_owned(),
        _ => format!("Not logged in to {}. Log in with File > Add Server…", remote.host()),
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::{Kept, Place};
    use gpui_kit::TestAppContext;
    use kastalia_engine::sync::{Role, ServerGraph};
    use kastalia_registry::{Auth, Remote, Server};

    #[test]
    fn a_limit_shows_only_where_there_is_one() {
        let mut place = Place { used: 6 << 30, ..Place::default() };
        assert_eq!(place.room(), "6 GiB");
        place.limit = Some(128 << 30);
        assert_eq!(place.room(), "6 GiB / 128 GiB");
    }

    #[gpui_kit::test]
    fn a_synced_graph_shows_under_each_of_its_servers(cx: &mut TestAppContext) {
        let (_, outliner) = crate::app::tests::open(cx);
        outliner.update(cx, |this, _| {
            let remote = |url: &str, graph: &str| Remote {
                url: url.into(),
                account: "ana".into(),
                auth: Auth::Token,
                graph: graph.into(),
                ..Remote::default()
            };
            for url in ["https://home.example", "https://cloud.example"] {
                this.registry.sign_in(Server {
                    url: url.into(),
                    account: "ana".into(),
                    ..Server::default()
                });
            }
            this.registry.add("Research", &std::path::PathBuf::from("/graphs/research/graph.db")).unwrap();
            let graph = this.registry.get_mut("Research").unwrap();
            graph.remotes = vec![remote("https://home.example", "g1"), remote("https://cloud.example", "g1")];
            let there = |id: &str, name: &str| ServerGraph {
                id: id.into(),
                name: name.into(),
                role: Role::Owner,
                owner: "ana".into(),
                created_at: 0,
                version: 1,
                size: 1024,
            };
            let facts = this.server.facts.entry(("https://home.example".into(), "ana".into())).or_default();
            facts.graphs = vec![there("g1", "Research"), there("g2", "Recipes")];
        });
        outliner.read_with(cx, |this, cx| {
            let names = |key: Option<&str>| -> Vec<String> {
                let key = key.map(|url| (url.to_owned(), "ana".to_owned()));
                let kept = this.kept_in(key.as_ref(), cx).into_iter();
                kept.map(|kept| match kept {
                    Kept::Here(_, graph) => graph.name,
                    Kept::There(graph) => format!("{} (server)", graph.name),
                })
                .collect()
            };
            assert_eq!(this.places().len(), 3);
            assert!(!names(None).contains(&"Research".to_owned()), "it does not stay on this device only");
            assert_eq!(names(Some("https://home.example")), ["Research", "Recipes (server)"]);
            assert_eq!(names(Some("https://cloud.example")), ["Research"]);
            let (_, graph) = this.shown_graphs(cx).into_iter().find(|(_, graph)| graph.name == "Research").unwrap();
            let home = ("https://home.example".to_owned(), "ana".to_owned());
            assert_eq!(this.where_else(&graph, Some(&home), false, false), "On this device · Also on cloud.example");
        });
    }
}
