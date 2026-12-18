/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Server page of Settings: which server it shows, how the server is reached, who and what is
// on it, and how long it keeps history. The page reads through a [`Source`], so the same page can
// show a server this device signed in to today and the server built into the app later. Lists can
// run to hundreds of entries, so they are searched, filtered by kind and drawn as a virtual list:
// only the rows in view are built.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

// Third Party Imports

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use kastalia_protocol::server::v1 as pb;

// Local Imports

use crate::add_graph::AddMode;
use crate::app::Outliner;
use crate::components::{h_stack, v_stack};
use crate::settings_dialog::{Row, page};
use crate::theme::{Palette, ui};

/* === Constants === */

/// The height of one entry in a list.
const ENTRY_HEIGHT: f32 = 48.;

/// How many entries the list shows before it scrolls.
const VISIBLE_ENTRIES: f32 = 6.;

/* === Macros === */

/* === Type Aliases === */

/// A call to a server, run on the sync runtime.
pub(crate) type Call<T> = Pin<Box<dyn Future<Output = Result<T, String>> + Send>>;

/* === Structs === */

/// One entry of a list: a graph, a person, a device or an invite.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) detail: String,
    /// A short mark beside the title, such as "This Device".
    pub(crate) badge: Option<&'static str>,
    pub(crate) revocable: bool,
}

/// A server account this device signed in to, read with the account's device token.
pub(crate) struct Account {
    url: String,
    token: String,
}

/// The Server page's own state, kept by the outliner between frames.
pub(crate) struct ServerSettings {
    pub(crate) search: Entity<InputState>,
    pub(crate) kind: Kind,

    /// The server account shown, by url and account id; none is the first one signed in.
    pub(crate) chosen: Option<(String, String)>,

    /// The list shown, and the server url and kind it was loaded for.
    listing: Listing,
    loaded: Option<(String, Kind)>,

    /// The entry whose Revoke was pressed once and waits for a second press.
    arming: Option<String>,
    scroll: UniformListScrollHandle,
}

/* === Enums === */

/// What a list shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    #[default]
    Graphs,
    People,
    Devices,
    Invites,
}

/// Where a list stands.
#[derive(Clone, Debug, Default)]
enum Listing {
    #[default]
    Idle,
    Loading,
    Ready(Rc<Vec<Entry>>),
    Failed(String),
}

/* === Traits === */

/// Where the Server page reads from: a server this device signed in to, or the built-in one.
pub(crate) trait Source {
    /// Every entry of one kind, newest first.
    fn list(&self, kind: Kind) -> Call<Vec<Entry>>;

    /// Signs a device out, or withdraws an invite.
    fn revoke(&self, kind: Kind, id: String) -> Call<()>;
}

/* === Implementations === */

impl Kind {
    const ALL: [Self; 4] = [Self::Graphs, Self::People, Self::Devices, Self::Invites];

    fn label(self) -> &'static str {
        match self {
            Self::Graphs => "Graphs",
            Self::People => "People",
            Self::Devices => "Devices",
            Self::Invites => "Invites",
        }
    }

    /// What an empty list says.
    fn empty(self) -> &'static str {
        match self {
            Self::Graphs => "No graphs on this server yet.",
            Self::People => "No people to show.",
            Self::Devices => "No signed-in devices.",
            Self::Invites => "No open invites.",
        }
    }
}

impl Entry {
    /// Whether the entry matches every word of a search.
    fn matches(&self, query: &str) -> bool {
        let haystack = format!("{} {}", self.title, self.detail).to_lowercase();
        query.split_whitespace().all(|word| haystack.contains(&word.to_lowercase()))
    }
}

impl Source for Account {
    fn list(&self, kind: Kind) -> Call<Vec<Entry>> {
        let (url, token) = (self.url.clone(), self.token.clone());
        Box::pin(async move {
            let mut client = crate::connect::accounts(&url, &token)?;
            let now = now();
            match kind {
                Kind::Graphs => {
                    let graphs = client.list_graphs(pb::ListGraphsRequest {}).await.map_err(crate::connect::status)?.into_inner().graphs;
                    Ok(graphs
                        .into_iter()
                        .map(|graph| Entry {
                            detail: format!("Created {}", crate::updates::ago(now, ms(graph.created_at))),
                            id: graph.id,
                            title: graph.name,
                            badge: None,
                            revocable: false,
                        })
                        .collect())
                }
                Kind::Devices => {
                    let devices =
                        client.list_devices(pb::ListDevicesRequest {}).await.map_err(crate::connect::status)?.into_inner().devices;
                    Ok(devices
                        .into_iter()
                        .map(|device| Entry {
                            detail: format!(
                                "Signed in {} · last seen {}",
                                crate::updates::ago(now, ms(device.created_at)),
                                crate::updates::ago(now, ms(device.last_used_at))
                            ),
                            id: device.id,
                            title: device.name,
                            badge: device.current.then_some("This Device"),
                            revocable: !device.current,
                        })
                        .collect())
                }
                Kind::People | Kind::Invites => Err(format!("This server can't list {} yet.", kind.label().to_lowercase())),
            }
        })
    }

    fn revoke(&self, kind: Kind, id: String) -> Call<()> {
        let (url, token) = (self.url.clone(), self.token.clone());
        Box::pin(async move {
            if kind != Kind::Devices {
                return Err(format!("This server can't revoke {} yet.", kind.label().to_lowercase()));
            }
            let mut client = crate::connect::accounts(&url, &token)?;
            client.revoke_device(pb::RevokeDeviceRequest { id }).await.map_err(crate::connect::status)?;
            Ok(())
        })
    }
}

impl ServerSettings {
    pub(crate) fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            search: cx.new(|cx| InputState::new(window, cx).placeholder("Search…")),
            kind: Kind::default(),
            chosen: None,
            listing: Listing::Idle,
            loaded: None,
            arming: None,
            scroll: UniformListScrollHandle::new(),
        }
    }
}

impl Outliner {
    /// The server account the Server page shows, with its url, account id and label.
    fn shown_server(&self) -> Option<&kastalia_registry::Server> {
        let chosen = self.server_settings.chosen.as_ref();
        chosen.and_then(|(url, account)| self.registry.server(url, account)).or_else(|| self.registry.servers.first())
    }

    /// Where the Server page reads from, when a server is signed in here.
    fn server_source(&self) -> Option<Box<dyn Source>> {
        let server = self.shown_server()?;
        let token = self.secrets.get(&server.secret_key())?;
        Some(Box::new(Account { url: server.url.clone(), token }))
    }

    /// Loads the shown list, unless it is already loaded or loading.
    fn load_server_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(url) = self.shown_server().map(|server| server.url.clone()) else { return };
        let kind = self.server_settings.kind;
        let wanted = Some((url, kind));
        if self.server_settings.loaded == wanted {
            return;
        }
        self.server_settings.loaded = wanted.clone();
        let Some(source) = self.server_source() else {
            self.server_settings.listing = Listing::Failed("This device has no sign-in for the server. Connect to it again.".into());
            return cx.notify();
        };
        self.server_settings.listing = Listing::Loading;
        self.server_settings.arming = None;
        let running = match self.peers.runtime() {
            Ok(runtime) => runtime.spawn(source.list(kind)),
            Err(error) => {
                self.server_settings.listing = Listing::Failed(error.to_string());
                return cx.notify();
            }
        };
        cx.spawn_in(window, async move |this, cx| {
            let outcome = running.await.map_err(|error| error.to_string()).and_then(|outcome| outcome);
            this.update(cx, |this, cx| {
                if this.server_settings.loaded == wanted {
                    this.server_settings.listing = match outcome {
                        Ok(entries) => Listing::Ready(Rc::new(entries)),
                        Err(error) => Listing::Failed(error),
                    };
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Forgets the shown list, so the page loads it again.
    fn reload_server_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.server_settings.loaded = None;
        self.load_server_list(window, cx);
    }

    /// Revokes an entry on the second press of its Revoke button.
    fn revoke_server_entry(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.server_settings.arming.as_deref() != Some(id.as_str()) {
            self.server_settings.arming = Some(id);
            return cx.notify();
        }
        self.server_settings.arming = None;
        let Some(source) = self.server_source() else { return };
        let running = match self.peers.runtime() {
            Ok(runtime) => runtime.spawn(source.revoke(self.server_settings.kind, id)),
            Err(error) => return self.inform(error.to_string()),
        };
        cx.spawn_in(window, async move |this, cx| {
            let outcome = running.await.map_err(|error| error.to_string()).and_then(|outcome| outcome);
            this.update_in(cx, |this, window, cx| match outcome {
                Ok(()) => this.reload_server_list(window, cx),
                Err(error) => this.inform(error),
            })
            .ok();
        })
        .detach();
    }
}

/* === Public Functions === */

/// The Server page: the server shown, its access, its directory and its data settings.
pub(crate) fn settings_page(entity: &Entity<Outliner>, cx: &App) -> SettingPage {
    let this = entity.read(cx);
    let page = page("Server");
    let Some(shown) = this.shown_server() else {
        let connect = {
            let outliner = entity.downgrade();
            Row::new("No Server", move |_, _| {
                let outliner = outliner.clone();
                Button::new("server-connect").label("Connect to Server").small().outline().on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    outliner.update(cx, |this, cx| this.open_add_graph(AddMode::Connect, window, cx)).ok();
                })
            })
            .description("Sign in to a server to see its graphs, people and devices here.")
            .keywords(["server", "connect"])
        };
        return page.group(SettingGroup::new().item(connect.item())).groups(shell());
    };
    let server = {
        let outliner = entity.downgrade();
        let current = format!("{} · {}", shown.label(), shown.name);
        Row::new("Server", move |_, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            let servers = entity.read(cx).registry.servers.clone();
            let label = current.clone();
            Button::new("server-choice")
                .label(label.clone())
                .small()
                .outline()
                .dropdown_caret(true)
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                    servers.iter().fold(menu, |menu, server| {
                        let name = format!("{} · {}", server.label(), server.name);
                        let (outliner, choice) = (entity.downgrade(), (server.url.clone(), server.account.clone()));
                        menu.item(PopupMenuItem::new(name.clone()).checked(name == label).on_click(move |_, window, cx| {
                            let choice = choice.clone();
                            outliner
                                .update(cx, |this, cx| {
                                    this.server_settings.chosen = Some(choice);
                                    this.load_server_list(window, cx);
                                })
                                .ok();
                        }))
                    })
                })
                .into_any_element()
        })
        .description(shown.url.clone())
        .keywords(["account", "signed in"])
    };
    page.group(SettingGroup::new().item(server.item()))
        .group(
            SettingGroup::new()
                .title("Directory")
                .description("Graphs, people, devices and invites on this server.")
                .item(directory(entity)),
        )
        .groups(shell())
}

/* === Private Functions === */

/// The groups that arrive with the server built into the app: shown, but not yet editable.
fn shell() -> [SettingGroup; 2] {
    let later = |title: &'static str, value: &'static str, description: &'static str| {
        Row::new(title, move |_, cx| div().text_size(ui(13.)).text_color(Palette::get(cx).muted).child(value))
            .description(description)
            .item()
            .disabled(true)
    };
    [
        SettingGroup::new()
            .title("Access")
            .description("How others reach the server built into this app. Coming with the built-in server.")
            .item(later("Reachable By", "This PC Only", "Only this PC, or other people on your network and beyond."))
            .item(later("Port", "Automatic", "The port the server listens on."))
            .item(later("Tunnel", "Off", "Reach this PC from outside your network without opening a port.")),
        SettingGroup::new()
            .title("Data")
            .description("What the server keeps. Coming with the built-in server.")
            .item(later("History Retention", "30 Days", "Page and block history older than this is compacted; named versions stay."))
            .item(later("Compliance Audit", "Off", "Keep a tamper-evident log of every change and every admin read.")),
    ]
}

/// The searchable, filterable list of the server's graphs, people, devices and invites.
fn directory(entity: &Entity<Outliner>) -> SettingItem {
    let outliner = entity.downgrade();
    SettingItem::render(move |_, window, cx| {
        let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
        let palette = Palette::get(cx);
        let stale = {
            let this = entity.read(cx);
            let shown = this.shown_server().map(|server| (server.url.clone(), this.server_settings.kind));
            shown.is_some() && shown != this.server_settings.loaded
        };
        if stale {
            let outliner = entity.downgrade();
            window.defer(cx, move |window, cx| {
                outliner.update(cx, |this, cx| this.load_server_list(window, cx)).ok();
            });
        }
        let this = entity.read(cx);
        let state = &this.server_settings;
        let kind = state.kind;
        let tabs = {
            let outliner = entity.downgrade();
            TabBar::new("server-kind")
                .segmented()
                .small()
                .selected_index(Kind::ALL.iter().position(|each| *each == kind).unwrap_or(0))
                .on_click(move |index: &usize, window, cx| {
                    outliner
                        .update(cx, |this, cx| {
                            this.server_settings.kind = Kind::ALL[(*index).min(Kind::ALL.len() - 1)];
                            this.load_server_list(window, cx);
                        })
                        .ok();
                })
                .children(Kind::ALL.map(|kind| Tab::new().label(kind.label())))
        };
        let refresh = {
            let outliner = entity.downgrade();
            Button::new("server-refresh").icon(Icon::empty().path("icons/refresh-cw.svg")).ghost().small().tooltip("Refresh").on_click(
                move |_, window, cx| {
                    outliner.update(cx, |this, cx| this.reload_server_list(window, cx)).ok();
                },
            )
        };
        let query = state.search.read(cx).value().to_string();
        let height = ui(ENTRY_HEIGHT * VISIBLE_ENTRIES);
        let message = |text: String| {
            div().h(height).flex().items_center().justify_center().px_4().text_size(ui(13.)).text_color(palette.muted).child(text)
        };
        let body = match &state.listing {
            Listing::Idle | Listing::Loading => message("Loading…".into()).into_any_element(),
            Listing::Failed(error) => message(error.clone()).into_any_element(),
            Listing::Ready(entries) => {
                let shown: Rc<Vec<Entry>> = Rc::new(entries.iter().filter(|entry| entry.matches(&query)).cloned().collect());
                if shown.is_empty() {
                    let text = if entries.is_empty() { kind.empty().to_owned() } else { format!("Nothing matches “{query}”.") };
                    message(text).into_any_element()
                } else {
                    let (outliner, arming) = (entity.downgrade(), state.arming.clone());
                    let count = shown.len();
                    uniform_list("server-entries", count, move |range, _, cx| {
                        let palette = Palette::get(cx);
                        range.map(|ix| entry_row(&shown[ix], ix, arming.as_deref(), &outliner, &palette, cx)).collect()
                    })
                    .track_scroll(&state.scroll)
                    .h(height)
                    .into_any_element()
                }
            }
        };
        let count = match &state.listing {
            Listing::Ready(entries) => format!("{}", entries.iter().filter(|entry| entry.matches(&query)).count()),
            _ => String::new(),
        };
        v_stack()
            .w_full()
            .gap_3()
            .child(
                h_stack()
                    .w_full()
                    .gap_2()
                    .flex_wrap()
                    .child(tabs)
                    .child(div().flex_1().min_w(ui(140.)).child(Input::new(&state.search).small().cleanable(true)))
                    .child(div().text_size(ui(12.)).text_color(palette.faint).child(count))
                    .child(refresh),
            )
            .child(div().w_full().border_1().border_color(cx.theme().border).rounded(cx.theme().radius).overflow_hidden().child(body))
            .into_any_element()
    })
    .keywords(["graphs", "people", "devices", "invites", "accounts", "revoke"])
}

/// One entry of the list: its title, badge and detail, and Revoke when it can be revoked.
fn entry_row(entry: &Entry, ix: usize, arming: Option<&str>, outliner: &WeakEntity<Outliner>, palette: &Palette, cx: &App) -> AnyElement {
    let revoke = entry.revocable.then(|| {
        let (outliner, id) = (outliner.clone(), entry.id.clone());
        let armed = arming == Some(entry.id.as_str());
        Button::new(("server-revoke", ix))
            .label(if armed { "Confirm Revoke" } else { "Revoke" })
            .small()
            .when(armed, |button| button.danger())
            .when(!armed, |button| button.ghost())
            .on_click(move |_, window, cx| {
                let id = id.clone();
                outliner.update(cx, |this, cx| this.revoke_server_entry(id, window, cx)).ok();
            })
    });
    let badge = entry.badge.map(|badge| {
        div().flex_shrink_0().px_1p5().rounded_sm().bg(palette.plate).text_size(ui(11.)).text_color(palette.muted).child(badge)
    });
    h_stack()
        .id(("server-entry", ix))
        .h(ui(ENTRY_HEIGHT))
        .w_full()
        .px_3()
        .gap_3()
        .when(ix > 0, |this| this.border_t_1().border_color(cx.theme().border))
        .child(
            v_stack()
                .flex_1()
                .min_w_0()
                .child(
                    h_stack()
                        .gap_2()
                        .min_w_0()
                        .child(div().min_w_0().truncate().text_size(ui(14.)).text_color(palette.ink).child(entry.title.clone()))
                        .children(badge),
                )
                .child(div().min_w_0().truncate().text_size(ui(12.)).text_color(palette.muted).child(entry.detail.clone())),
        )
        .children(revoke)
        .into_any_element()
}

/// Now, in seconds since the Unix epoch.
fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Unix milliseconds as seconds.
fn ms(milliseconds: i64) -> u64 {
    u64::try_from(milliseconds / 1000).unwrap_or_default()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(title: &str, detail: &str) -> Entry {
        Entry {
            id: title.into(),
            title: title.into(),
            detail: detail.into(),
            badge: None,
            revocable: false,
        }
    }

    #[::core::prelude::v1::test]
    fn search_matches_every_word_in_title_or_detail() {
        let laptop = entry("Dana's Laptop", "Signed in 3 days ago");
        assert!(laptop.matches(""));
        assert!(laptop.matches("laptop"));
        assert!(laptop.matches("DANA days"));
        assert!(!laptop.matches("dana phone"));
    }
}
