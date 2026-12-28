/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Server page of Settings: which server it shows, how the server is reached, the account there, who
// and what is on it, what takes up space there, and how long it keeps history. This Device, the server
// built into the app, comes first in the list and is read over the same API as a server this device
// signed in to. Lists can run to hundreds of entries, so they are searched, filtered by kind and drawn as
// a virtual list: only the rows in view are built.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;

// Third Party Imports

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use kastalia_engine::sync::sharing::{self, Change, OpenLink, Person, Pins, Shared};
use kastalia_engine::sync::{Role, account, graphs_on, login};
use kastalia_protocol::server::v2::GetStorageResponse;
use kastalia_server::plans;

// Local Imports

use crate::app::Outliner;
use crate::components::{LIST_ROW, ListRow, LongList, h_stack, v_stack};
use crate::connect::{ServerSession, refusal};
use crate::settings_dialog::{Page, Row, page};
use crate::theme::{Palette, mono_family, ui};

/* === Constants === */

/// How many entries the list shows before it scrolls.
const VISIBLE_ENTRIES: usize = 6;

/// How many graphs are read at once to list the people on them.
const READS: usize = 8;

/* === Macros === */

/* === Type Aliases === */

/// A call to a server, run on the sync runtime.
pub(crate) type Call<T> = Pin<Box<dyn Future<Output = Result<T, String>> + Send>>;

/* === Structs === */

/// One entry of a list: a graph, a person or a share link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) detail: String,
    /// A short mark beside the title, such as "This Device".
    pub(crate) badge: Option<&'static str>,
    pub(crate) revocable: bool,
    /// Whether a person is an admin, when the one looking may change that.
    pub(crate) admin: Option<Admin>,
}

/// The server the page shows, called with this device's token and keys there.
struct Source {
    session: ServerSession,

    /// Reads what this device remembers about the graphs it has, off the main thread.
    pins: Box<dyn FnOnce() -> Pins + Send>,
}

/// The Server page's own state, kept by the outliner between frames.
pub(crate) struct ServerSettings {
    pub(crate) search: Entity<InputState>,
    pub(crate) kind: Kind,

    /// The server shown; none is This Device when its server runs, else the first account signed in.
    pub(crate) chosen: Option<Shown>,

    /// The list shown, and the server and kind it was loaded for.
    listing: Listing,
    loaded: Option<(Shown, Kind)>,

    /// What takes up space on a server, and the server it was read from.
    storage: Option<(Shown, Storage)>,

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
    Links,
}

/// Whether someone is an admin of the server, as its owner sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Admin {
    Off,
    On,
    /// The server's own settings make them one.
    Locked,
}

/// Which server the page shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Shown {
    ThisDevice,
    /// A signed-in account, by server url and account id.
    Account(String, String),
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

/// What is known about the space a server takes up.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Storage {
    Loading,
    Ready(GetStorageResponse),

    /// The server is from before it could say.
    Unknown,
    Failed(String),
}

/* === Implementations === */

impl Kind {
    const ALL: [Self; 3] = [Self::Graphs, Self::People, Self::Links];

    fn label(self) -> &'static str {
        match self {
            Self::Graphs => "Graphs",
            Self::People => "People",
            Self::Links => "Share Links",
        }
    }

    /// What an entry's revoke button says.
    fn revoke_label(self) -> &'static str {
        match self {
            Self::People => "Remove",
            Self::Links => "End Link",
            Self::Graphs => "Delete",
        }
    }

    /// What an empty list says.
    fn empty(self) -> &'static str {
        match self {
            Self::Graphs => "No graphs on this server yet.",
            Self::People => "No graph is shared with anyone yet.",
            Self::Links => "No open share links.",
        }
    }
}

impl Admin {
    fn of(operator: bool, locked: bool) -> Self {
        match (operator, locked) {
            (_, true) => Self::Locked,
            (true, false) => Self::On,
            (false, false) => Self::Off,
        }
    }
}

impl Entry {
    /// Whether the entry matches every word of a search.
    fn matches(&self, query: &str) -> bool {
        crate::components::matches_words(query, &[&self.title, &self.detail])
    }
}

impl Source {
    /// Every entry of one kind.
    fn list(self, kind: Kind) -> Call<Vec<Entry>> {
        Box::pin(async move {
            let now = now();
            match kind {
                Kind::Graphs => {
                    let here = crate::service::is_this_device(&self.session.url);
                    let graphs = graphs_on(&self.session.address(), &self.session.identity).await.map_err(refusal)?;
                    let entry = |graph: kastalia_engine::sync::ServerGraph| Entry {
                        detail: {
                            let about = match here {
                                true => "On this device".to_owned(),
                                false => format!("{} · created {}", role_name(graph.role), crate::updates::ago(now, ms(graph.created_at))),
                            };
                            // This Device's Server Counts Only the Graph That Is Open.
                            if graph.size == 0 { about } else { format!("{about} · {}", plans::show_size(graph.size)) }
                        },
                        id: graph.id,
                        title: graph.name,
                        badge: None,
                        revocable: false,
                        admin: None,
                    };
                    Ok(graphs.into_iter().map(entry).collect())
                }
                Kind::People => {
                    let me = account::refresh(&self.session.address(), &self.session.identity).await.map_err(refusal)?.0;
                    Ok(people(&self.owned().await?, me.owner))
                }
                Kind::Links => {
                    let graphs = self.owned().await?;
                    Ok(graphs.iter().flat_map(|graph| graph.links.iter().map(|link| link_entry(now, graph, link))).collect())
                }
            }
        })
    }

    /// Every graph the account owns, each checked, a few at a time.
    async fn owned(self) -> Result<Vec<Shared>, String> {
        let Self { session, pins } = self;
        let pins = Arc::new(tokio::task::spawn_blocking(pins).await.map_err(|error| error.to_string())?);
        let mut waiting = graphs_on(&session.address(), &session.identity).await.map_err(refusal)?;
        waiting.retain(|graph| graph.role == Role::Owner);
        let mut reading = tokio::task::JoinSet::new();
        let mut graphs = Vec::new();
        loop {
            while reading.len() < READS
                && let Some(graph) = waiting.pop()
            {
                let (session, pins) = (session.clone(), Arc::clone(&pins));
                reading.spawn(async move {
                    let read = sharing::read(&session.address(), &session.identity, &graph.id, pins.get(&graph.id), &[]).await;
                    read.map_err(|error| format!("{}: {}", graph.name, refusal(error)))
                });
            }
            match reading.join_next().await {
                Some(read) => graphs.push(read.map_err(|error| error.to_string())??),
                None => break,
            }
        }
        graphs.sort_by_key(|graph| graph.name.to_lowercase());
        Ok(graphs)
    }

    /// Stops sharing with someone, or ends a share link.
    fn revoke(self, kind: Kind, id: String) -> Call<()> {
        Box::pin(async move {
            let Self { session, pins } = self;
            let (address, identity) = (session.address(), &session.identity);
            let pins = tokio::task::spawn_blocking(pins).await.map_err(|error| error.to_string())?;
            match (kind, id.split_once('|')) {
                (Kind::People, _) => sharing::remove_person(&address, identity, &pins, &id).await.map(drop).map_err(refusal),
                (Kind::Links, Some((graph, link))) => {
                    let change = Change {
                        end_links: vec![link.to_owned()],
                        ..Change::default()
                    };
                    sharing::change(&address, identity, graph, &pins, &change).await.map(drop).map_err(refusal)
                }
                (Kind::Graphs | Kind::Links, _) => Err("Graphs are removed from the graph list.".into()),
            }
        })
    }

    /// Makes someone an admin of the server, or a member again.
    fn set_admin(self, id: String, admin: bool) -> Call<()> {
        Box::pin(async move { account::set_operator(&self.session.address(), &id, admin).await.map_err(refusal) })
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
            storage: None,
            arming: None,
            scroll: UniformListScrollHandle::new(),
        }
    }
}

impl Outliner {
    /// The app's own server, when the app runs one.
    fn embedded(&self) -> Option<&'static crate::service::Embedded> {
        crate::service::embedded_shown(&self.data_dir)
    }

    /// Every server the page can show: This Device first, then the accounts signed in.
    fn servers(&self) -> Vec<Shown> {
        let accounts = self.registry.servers.iter().map(|server| Shown::Account(server.url.clone(), server.account.clone()));
        self.embedded().map(|_| Shown::ThisDevice).into_iter().chain(accounts).collect()
    }

    /// The server the page shows: the one chosen while it is still there, else the first.
    fn shown(&self) -> Option<Shown> {
        let servers = self.servers();
        let chosen = self.server_settings.chosen.as_ref().filter(|chosen| servers.contains(chosen)).cloned();
        chosen.or_else(|| servers.into_iter().next())
    }

    /// Where the Server page reads from, when it shows a server.
    fn server_source(&self) -> Option<Source> {
        let session = match self.shown()? {
            Shown::ThisDevice => self.this_device()?,
            Shown::Account(url, account) => self.account_session(&url, &account)?,
        };
        let pins = Box::new(self.account_pins(&session.url, &session.account));
        Some(Source { session, pins })
    }

    /// Loads the shown list, unless it is already loaded or loading.
    fn load_server_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.shown() else { return };
        let kind = self.server_settings.kind;
        let wanted = Some((shown, kind));
        if self.server_settings.loaded == wanted {
            return;
        }
        self.server_settings.loaded = wanted.clone();
        let Some(source) = self.server_source() else {
            self.server_settings.listing = Listing::Failed("Reconnect to see what is on this server.".into());
            return cx.notify();
        };
        self.server_settings.listing = Listing::Loading;
        self.server_settings.arming = None;
        let running = match crate::service::runtime() {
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

    /// Forgets the loaded list, so the page loads it when it is next shown, such as after a share link
    /// was made.
    pub(crate) fn forget_server_list(&mut self) {
        self.server_settings.loaded = None;
        self.server_settings.storage = None;
    }

    /// Loads the shown list again.
    fn reload_server_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.server_settings.loaded = None;
        self.load_server_list(window, cx);
    }

    /// What is known about the space the shown server takes up; `None` before it was asked.
    fn storage(&self, shown: &Shown) -> Option<&Storage> {
        self.server_settings.storage.as_ref().filter(|(of, _)| of == shown).map(|(_, storage)| storage)
    }

    /// Asks the shown server what takes up space there, unless it was asked already.
    fn load_storage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.shown().filter(|shown| self.storage(shown).is_none()) else { return };
        let Some(source) = self.server_source() else { return };
        self.server_settings.storage = Some((shown.clone(), Storage::Loading));
        let asking = async move { Ok(account::storage(&source.session.address()).await.map_err(refusal)) };
        self.server_call(true, asking, window, cx, move |this, answer: Result<_, String>, _, _| {
            if this.storage(&shown).is_some() {
                let storage = match answer {
                    Ok(Some(storage)) => Storage::Ready(storage),
                    Ok(None) => Storage::Unknown,
                    Err(error) => Storage::Failed(error),
                };
                this.server_settings.storage = Some((shown, storage));
            }
        });
        cx.notify();
    }

    /// Revokes an entry on the second press of its Revoke button.
    fn revoke_server_entry(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.server_settings.arming.as_deref() != Some(id.as_str()) {
            self.server_settings.arming = Some(id);
            return cx.notify();
        }
        self.server_settings.arming = None;
        let Some(source) = self.server_source() else { return };
        self.change_server(source.revoke(self.server_settings.kind, id), window, cx);
    }

    /// Makes someone an admin of the shown server, or a member again.
    fn set_server_admin(&mut self, id: String, admin: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self.server_source() else { return };
        self.change_server(source.set_admin(id, admin), window, cx);
    }

    /// Runs a change to the shown server, then loads its list again.
    fn change_server(&mut self, change: Call<()>, window: &mut Window, cx: &mut Context<Self>) {
        let running = match crate::service::runtime() {
            Ok(runtime) => runtime.spawn(change),
            Err(error) => return self.inform(error.to_string()),
        };
        // Stopping Sharing Changes Who the Open Graph's Share Dialog Lists, Too.
        cx.notify();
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
    let page = page(Page::Server.title());
    let Some(shown) = this.shown() else {
        let connect = {
            let outliner = entity.downgrade();
            Row::new("No Server", move |_, _| add_server_button(outliner.clone()))
                .description("Connect to a server to publish graphs to it and to see its graphs and people here.")
                .keywords(["server", "connect", "add server", "sign in", "log in"])
        };
        return page.group(SettingGroup::new().item(connect.item())).group(data());
    };
    let label = |shown: &Shown, this: &Outliner| match shown {
        Shown::ThisDevice => crate::connect::THIS_DEVICE.to_owned(),
        Shown::Account(url, account) => {
            this.registry.server(url, account).map(|server| format!("{} · {}", server.label(), server.name)).unwrap_or_default()
        }
    };
    let description = match &shown {
        Shown::ThisDevice => {
            "The server built into this app. Your graphs live here, and scripts, agents and people you share with reach them through it."
                .to_owned()
        }
        Shown::Account(url, _) => url.clone(),
    };
    let server = {
        let outliner = entity.downgrade();
        let current = label(&shown, this);
        Row::new("Server", move |_, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            let this = entity.read(cx);
            let choices: Vec<(String, Shown)> = this.servers().into_iter().map(|shown| (label(&shown, this), shown)).collect();
            let current = current.clone();
            let add = add_server_button(outliner.clone());
            let choice =
                Button::new("server-choice").label(current.clone()).small().outline().dropdown_caret(true).dropdown_menu_with_anchor(
                    Anchor::TopRight,
                    move |menu, _, _| {
                        choices.iter().fold(menu, |menu, (name, choice)| {
                            let (outliner, choice) = (entity.downgrade(), choice.clone());
                            menu.item(PopupMenuItem::new(name.clone()).checked(*name == current).on_click(move |_, window, cx| {
                                let choice = choice.clone();
                                outliner
                                    .update(cx, |this, cx| {
                                        this.server_settings.chosen = Some(choice);
                                        this.load_server_list(window, cx);
                                    })
                                    .ok();
                            }))
                        })
                    },
                );
            h_stack().gap_2().child(choice).child(add).into_any_element()
        })
        .description(description)
        .keywords(["account", "signed in", "this device", "this pc", "local host", "add server", "sign in"])
    };
    let page = page.group(SettingGroup::new().item(server.item()));
    let page = match &shown {
        Shown::ThisDevice => page.group(access(this)),
        Shown::Account(url, account) => page.group(account_group(entity, this, url, account)),
    };
    let page = page.group(
        SettingGroup::new()
            .title("Directory")
            .description("Your graphs on this server, the people you share them with and open share links.")
            .item(directory(entity)),
    );
    // Only Whoever Runs a Server May See What It Keeps.
    let runs_it = match &shown {
        Shown::ThisDevice => true,
        Shown::Account(url, account) => {
            let facts = this.server.facts.get(&(url.clone(), account.clone()));
            facts.is_some_and(|facts| facts.operator) && this.account_session(url, account).is_some()
        }
    };
    let page = if runs_it { page.group(storage(entity, this, &shown)) } else { page };
    page.group(data())
}

/* === Private Functions === */

/// How others reach this device's server: the local address the app and its agents use, and the
/// tunnel that carries share links to it from anywhere while a graph is shared.
fn access(this: &Outliner) -> SettingGroup {
    let local = this.embedded().map(|embedded| embedded.url.clone()).unwrap_or_default();
    let tunnel = this.peers.tunnel_url().map(str::to_owned);
    let (reach, reach_description) = match &tunnel {
        Some(_) => ("Anyone With a Share Link", "People who open a share link reach this device from anywhere, through the tunnel."),
        None => ("This Device Only", "Only apps and agents on this device. Sharing a graph opens the tunnel for others."),
    };
    let value =
        |text: &'static str| move |_: &mut Window, cx: &mut App| div().text_size(ui(13.)).text_color(Palette::get(cx).muted).child(text);
    let reachable = Row::new("Reachable By", value(reach)).description(reach_description).keywords(["access", "network"]);
    let local = Row::new("Local Address", copy_button("copy-local-address", local.clone()))
        .description(local)
        .keywords(["port", "loopback", "sdk", "agents"]);
    let (state, description) = match (&tunnel, this.peers.tunnel_opening()) {
        (Some(url), _) => ("On", url.clone()),
        (None, true) => ("Opening…", "Finding a relay so others can reach this device.".to_owned()),
        (None, false) => ("Off", "Opens while you share a graph from this device, with no port to open on your router.".to_owned()),
    };
    let address = tunnel.clone();
    let tunnel_row = Row::new("Tunnel", move |window, cx| {
        let status = div().text_size(ui(13.)).text_color(Palette::get(cx).muted).child(state);
        let copy = address.clone().map(|address| copy_button("copy-tunnel-address", address)(window, cx));
        h_stack().gap_2().child(status).children(copy)
    })
    .description(description)
    .keywords(["iroh", "relay", "remote"]);
    SettingGroup::new()
        .title("Access")
        .description("How people and apps reach this device's server.")
        .item(reachable.item())
        .item(local.item())
        .item(tunnel_row.item())
}

/// A button that opens Add Server over the closed Settings dialog.
fn add_server_button(outliner: WeakEntity<Outliner>) -> Button {
    Button::new("server-add").label("Add Server…").small().outline().on_click(move |_, window, cx| {
        window.close_dialog(cx);
        outliner.update(cx, |this, cx| this.open_add_server(window, cx)).ok();
    })
}

/// A button of the page that opens a dialog in place of Settings.
fn dialog_button(
    id: &'static str, text: &'static str, entity: &Entity<Outliner>, (url, account): (String, String),
    open: fn(&mut Outliner, &str, &str, &mut Window, &mut Context<Outliner>),
) -> Button {
    let outliner = entity.downgrade();
    Button::new(id).label(text).small().outline().on_click(move |_, window, cx| {
        window.close_dialog(cx);
        outliner.update(cx, |this, cx| open(this, &url, &account, window, cx)).ok();
    })
}

/// The account shown: its devices, its Recovery Phrase, whether all its graphs come here, and ways to
/// leave it. A logged-out one offers to come back.
fn account_group(entity: &Entity<Outliner>, this: &Outliner, url: &str, account: &str) -> SettingGroup {
    let key = (url.to_owned(), account.to_owned());
    let row = |title: &'static str, id: &'static str, text: &'static str, open| {
        let (entity, key) = (entity.clone(), key.clone());
        Row::new(title, move |_, _| dialog_button(id, text, &entity, key.clone(), open))
    };
    if this.account_session(url, account).is_none() {
        let back = row("Reconnect", "server-log-in", "Reconnect", |this, url, account, window, cx| {
            if !this.log_in_again(url, account, window, cx) {
                this.open_add_server(window, cx);
                this.use_server_preset(url, window, cx);
            }
        })
        .description("This device is not connected, so this account's graphs do not sync here.")
        .keywords(["sign in", "log in"]);
        let forget = row("Remove Server", "server-forget", "Remove…", Outliner::open_forget_account)
            .description("Graphs on this device stay, and can be published again.")
            .keywords(["remove server", "sign out"]);
        return SettingGroup::new().item(back.item()).item(forget.item());
    }
    let facts = this.server.facts.get(&key).cloned().unwrap_or_default();
    // Someone's Own Device Runs This Server: It Has No Recovery Phrase and Nobody to Invite.
    let on_a_device = url.starts_with("iroh:");
    let id = Row::new("Your Account", copy_button("copy-account-id", account.to_owned()))
        .description(format!("Account ID {account}"))
        .keywords(["user id", "admin", "kastalia_admins"]);
    let number = this.stored_identity(url, account).map(|identity| identity.keys.account.to_string()).unwrap_or_default();
    let number = Row::new("Your Number", move |_, cx| {
        div().font_family(mono_family()).text_size(ui(12.)).text_color(Palette::get(cx).muted).child(number.clone())
    })
    .description("People you share with compare it with you if your keys change without your Recovery Phrase.")
    .keywords(["fingerprint", "safety number", "verify", "encryption"]);
    let sync_all = {
        let (outliner, (url, account)) = (entity.downgrade(), key.clone());
        Row::new("Sync All Graphs", move |_, cx| {
            let checked = outliner
                .upgrade()
                .and_then(|entity| entity.read(cx).registry.server(&url, &account).map(|server| server.sync_all))
                .unwrap_or_default();
            let (outliner, url, account) = (outliner.clone(), url.clone(), account.clone());
            Switch::new("server-sync-all").checked(checked).on_click(move |on: &bool, window, cx| {
                let on = *on;
                outliner.update(cx, |this, cx| this.set_sync_all(&url, &account, on, window, cx)).ok();
            })
        })
        .description("Copy every graph of this account to this device as it appears. Off: add them one at a time from Add Graph.")
        .keywords(["download", "auto", "graphs"])
    };
    let devices = {
        let (entity, key) = (entity.clone(), key.clone());
        Row::new("Devices", move |_, _| {
            h_stack()
                .gap_2()
                .child(dialog_button("server-devices", "Manage…", &entity, key.clone(), Outliner::open_devices))
                .child(dialog_button("server-add-device", "Add a Device…", &entity, key.clone(), Outliner::open_add_device))
        })
        .description("Let another device in, log one out or report it as lost.")
        .keywords(["approve", "code", "lost", "stolen", "sign out"])
    };
    let phrase = row("Recovery Phrase", "server-phrase", "Make New…", Outliner::open_new_phrase)
        .description("The 12 words that open your graphs if you lose every device.")
        .keywords(["recovery", "words", "password", "backup"]);
    let invite = row("Invite People", "server-invite", "Invite…", Outliner::open_invite)
        .description("You run this server, so you decide who gets an account on it.")
        .keywords(["admin", "invite", "account"]);
    let log_out = row("This Account", "server-log-out", "Log Out…", Outliner::open_log_out)
        .description("Stop syncing on this device, and keep or remove its graphs.")
        .keywords(["sign out", "log out", "remove server"]);
    let delete = match facts.deleted_at {
        0 => row("Delete Account", "server-delete", "Delete…", Outliner::open_delete_account)
            .description("Deletes your account and your graphs on this server."),
        at => {
            let (outliner, (url, account)) = (entity.downgrade(), key.clone());
            Row::new("Delete Account", move |_, _| {
                let (outliner, url, account) = (outliner.clone(), url.clone(), account.clone());
                Button::new("server-keep").label("Keep It").small().outline().on_click(move |_, window, cx| {
                    outliner.update(cx, |this, cx| this.keep_account(&url, &account, window, cx)).ok();
                })
            })
            .description(format!("Your account and your graphs on this server are deleted {}.", until(now(), ms(at))))
        }
    }
    .keywords(["delete", "close account"]);
    let plan = {
        let (outliner, plan, provider) = (entity.downgrade(), facts.plan.clone(), facts.provider.clone());
        let shown = plans::describe(&plan);
        let description = match (plan.login_again, plan.deleted_at) {
            (true, _) => format!("Your login with {provider} ran out, so your plan does not count until you log in again."),
            (false, 0) => shown,
            (false, at) => format!("{shown}. The newest graphs, beyond the ones it keeps, are deleted {}.", until(now(), ms(at))),
        };
        Row::new("Plan", move |_, _| {
            let button =
                |id: &'static str, text: &'static str, act: fn(&mut Outliner, &(String, String), &mut Window, &mut Context<Outliner>)| {
                    let (outliner, key) = (outliner.clone(), key.clone());
                    Button::new(id).label(text).small().outline().on_click(move |_, window, cx| {
                        outliner.update(cx, |this, cx| act(this, &key, window, cx)).ok();
                    })
                };
            let again = || button("plan-login", "Log In Again", |this, key, window, cx| this.renew_login(&key.0, &key.1, window, cx));
            let choose = || button("plan-choose", "Choose a Plan", |this, key, _, cx| this.choose_plan(key, cx));
            let check = || button("plan-check", "Check Again", |this, key, window, cx| this.check_plan(&key.0, &key.1, window, cx));
            h_stack()
                .gap_2()
                .children(plan.login_again.then(again))
                .children(login::is_web(&plan.url).then(choose))
                .children((!plan.login_again).then(check))
        })
        .description(description)
        .keywords(["plan", "space", "storage", "limit", "upgrade", "subscription"])
    };
    SettingGroup::new()
        .items((!facts.provider.is_empty()).then(|| plan.item()))
        .item(devices.item())
        .items((!on_a_device).then(|| phrase.item()))
        .item(sync_all.item())
        .items(facts.operator.then(|| invite.item()))
        .item(id.item())
        .item(number.item())
        .item(log_out.item())
        .items((!on_a_device).then(|| delete.item()))
}

/// What takes up space on the server shown, and when it goes by itself.
fn storage(entity: &Entity<Outliner>, this: &Outliner, shown: &Shown) -> SettingGroup {
    let group = SettingGroup::new().title("Storage").description("What takes up space in the server's data folder.");
    let says = |text: String| {
        let outliner = entity.downgrade();
        Row::new("Space Used", move |window, cx| {
            // Asked Once the Row Is Drawn, So a Server Nobody Looks at Is Not Asked.
            let asked = outliner.upgrade().is_none_or(|entity| {
                let this = entity.read(cx);
                this.shown().is_none_or(|shown| this.storage(&shown).is_some())
            });
            if !asked {
                let outliner = outliner.clone();
                window.defer(cx, move |window, cx| {
                    outliner.update(cx, |this, cx| this.load_storage(window, cx)).ok();
                });
            }
            div()
        })
        .description(text)
        .keywords(["storage", "space", "size", "disk"])
        .item()
    };
    let used = match this.storage(shown) {
        None | Some(Storage::Loading) => return group.item(says("Loading…".to_owned())),
        Some(Storage::Unknown) => {
            return group.item(says("This server is too old to say. Update it to see what takes up space.".to_owned()));
        }
        Some(Storage::Failed(error)) => return group.item(says(error.clone())),
        Some(Storage::Ready(used)) => *used,
    };
    storage_rows(&used, *shown == Shown::ThisDevice).into_iter().fold(group, |group, (title, bytes, description)| {
        let size = plans::show_size(bytes);
        let row = Row::new(title, move |_, cx| div().text_size(ui(13.)).text_color(Palette::get(cx).muted).child(size.clone()));
        group.item(row.description(description).keywords(["storage", "space", "size", "disk", "clean up"]).item())
    })
}

/// The rows of the Storage group: a title, the bytes and what they are. Removed graphs are listed even
/// when there are none, so people know what happens to them.
fn storage_rows(used: &GetStorageResponse, this_device: bool) -> Vec<(&'static str, u64, &'static str)> {
    let graphs = match this_device {
        true => "The sealed copies of the graphs you share from this device.",
        false => "Everyone's graphs on this server, with their files.",
    };
    let rows = [
        ("Graphs", used.graphs, graphs),
        ("Removed Graphs", used.removed, "Deleted for good 30 days after they were removed from the server."),
        ("Data From Older Versions", used.old, "Set aside by an upgrade that could not carry it over, and deleted for good 30 days later."),
        ("Backups", used.backups, "The server's own backups, kept as its settings say."),
        ("Everything Else", used.other, "Such as the account database."),
    ];
    let always = |title: &str| matches!(title, "Graphs" | "Removed Graphs");
    rows.into_iter().filter(|(title, bytes, _)| *bytes > 0 || always(title)).collect()
}

/// What the server keeps: arrives with history settings, so it is shown but not yet editable.
fn data() -> SettingGroup {
    let later = |title: &'static str, value: &'static str, description: &'static str| {
        Row::new(title, move |_, cx| div().text_size(ui(13.)).text_color(Palette::get(cx).muted).child(value))
            .description(description)
            .item()
            .disabled(true)
    };
    SettingGroup::new()
        .title("Data")
        .description("What the server keeps. Coming with page history.")
        .item(later("History Retention", "30 Days", "Page and block history older than this is compacted; named versions stay."))
        .item(later("Compliance Audit", "Off", "Keep a tamper-evident log of every change and every admin read."))
}

/// A button that copies `text`.
fn copy_button(id: &'static str, text: String) -> impl Fn(&mut Window, &mut App) -> Button + 'static {
    move |_, _| {
        let text = text.clone();
        Button::new(id)
            .label("Copy")
            .small()
            .outline()
            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
    }
}

/// The searchable, filterable list of the server's graphs, people and share links.
fn directory(entity: &Entity<Outliner>) -> SettingItem {
    let outliner = entity.downgrade();
    SettingItem::render(move |_, window, cx| {
        let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
        let palette = Palette::get(cx);
        let stale = {
            let this = entity.read(cx);
            let shown = this.shown().map(|shown| (shown, this.server_settings.kind));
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
                            this.reload_server_list(window, cx);
                        })
                        .ok();
                })
                .children(Kind::ALL.map(|kind| Tab::new().label(kind.label())))
        };
        let refresh = {
            let outliner = entity.downgrade();
            Button::new("server-refresh").icon(Icon::empty().path("icons/refresh-cw.svg")).ghost().small().tooltip("Refresh").on_click(
                move |_, window, cx| {
                    outliner
                        .update(cx, |this, cx| {
                            this.forget_server_list();
                            this.load_server_list(window, cx);
                        })
                        .ok();
                },
            )
        };
        let query = state.search.read(cx).value().to_string();
        let height = ui(LIST_ROW * VISIBLE_ENTRIES as f32);
        let message = |text: String| {
            div().h(height).flex().items_center().justify_center().px_4().text_size(ui(13.)).text_color(palette.muted).child(text)
        };
        let body = match &state.listing {
            Listing::Idle | Listing::Loading => message("Loading…".into()).into_any_element(),
            Listing::Failed(error) => message(error.clone()).into_any_element(),
            Listing::Ready(entries) => {
                let shown: Rc<Vec<Entry>> = Rc::new(entries.iter().filter(|entry| entry.matches(&query)).cloned().collect());
                let empty = if entries.is_empty() { kind.empty().to_owned() } else { format!("Nothing matches “{query}”.") };
                let (outliner, arming) = (entity.downgrade(), state.arming.clone());
                let rows = shown.clone();
                LongList::new("server-entries", shown.len(), LIST_ROW, move |range, _, _| {
                    range.map(|ix| entry_row(&rows[ix], ix, kind, arming.as_deref(), &outliner)).collect()
                })
                .visible(VISIBLE_ENTRIES)
                .empty(empty)
                .unframed()
                .track_scroll(&state.scroll)
                .into_any_element()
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
    .keywords(["graphs", "people", "share links", "accounts", "revoke"])
}

/// One entry of the list: its title, badge and detail, and Revoke when it can be revoked.
fn entry_row(entry: &Entry, ix: usize, kind: Kind, arming: Option<&str>, outliner: &WeakEntity<Outliner>) -> AnyElement {
    let revoke = entry.revocable.then(|| {
        let (outliner, id) = (outliner.clone(), entry.id.clone());
        let armed = arming == Some(entry.id.as_str());
        Button::new(("server-revoke", ix))
            .label(if armed { format!("Confirm {}", kind.revoke_label()) } else { kind.revoke_label().to_owned() })
            .small()
            .when(armed, |button| button.danger())
            .when(!armed, |button| button.ghost())
            .on_click(move |_, window, cx| {
                let id = id.clone();
                outliner.update(cx, |this, cx| this.revoke_server_entry(id, window, cx)).ok();
            })
    });
    let admin = entry.admin.map(|admin| {
        let button = Button::new(("server-admin", ix)).small().ghost();
        let (outliner, id) = (outliner.clone(), entry.id.clone());
        let change = move |operator: bool| {
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                let id = id.clone();
                outliner.update(cx, |this, cx| this.set_server_admin(id, operator, window, cx)).ok();
            }
        };
        match admin {
            Admin::Off => button.label("Make Admin").tooltip("Lets them invite people to the server").on_click(change(true)),
            Admin::On => button.label("Remove Admin").on_click(change(false)),
            Admin::Locked => button
                .label("Admin")
                .icon(Icon::empty().path("icons/lock.svg"))
                .tooltip("Set by KASTALIA_ADMINS on the server")
                .disabled(true),
        }
    });
    // An Account's Id Is What a Server's `KASTALIA_ADMINS` Takes.
    let copy = (kind == Kind::People).then(|| {
        let id = entry.id.clone();
        Button::new(("server-copy-id", ix))
            .label("Copy ID")
            .tooltip(format!("Account ID {id}"))
            .small()
            .ghost()
            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(id.clone())))
    });
    let row = ListRow::new(ix, entry.title.clone()).detail(entry.detail.clone());
    let row = match entry.badge {
        Some(badge) => row.badge(badge),
        None => row,
    };
    let row = copy.into_iter().chain(admin).chain(revoke).fold(row, ListRow::trailing);
    row.into_any_element()
}

/// Everyone the graphs are shared with, once each: their best role, and on how many graphs. `owner` says
/// whether the one looking decides who the server's admins are.
fn people(graphs: &[Shared], owner: bool) -> Vec<Entry> {
    let mut found: Vec<(&Person, Role, u64)> = Vec::new();
    for person in graphs.iter().flat_map(|graph| &graph.people).filter(|person| !person.you) {
        match found.iter_mut().find(|(known, ..)| known.account == person.account) {
            Some((_, role, count)) => (*role, *count) = ((*role).max(person.role), *count + 1),
            None => found.push((person, person.role, 1)),
        }
    }
    let entry = |(person, role, count): (&Person, Role, u64)| Entry {
        id: person.account.clone(),
        title: person.name.clone(),
        detail: format!("{} on {} · {}", role_name(role), plural(count, "graph"), person.account),
        badge: None,
        revocable: true,
        admin: (owner && !person.machine).then(|| Admin::of(person.operator, person.operator_locked)),
    };
    found.into_iter().map(entry).collect()
}

/// A share link that still works, named by the graph it opens.
fn link_entry(now: u64, graph: &Shared, link: &OpenLink) -> Entry {
    Entry {
        id: format!("{}|{}", graph.graph, link.id),
        title: graph.name.clone(),
        detail: link_detail(now, link),
        badge: None,
        revocable: true,
        admin: None,
    }
}

/// What a share link still does: its role, how many people can use it, and until when.
pub(crate) fn link_detail(now: u64, link: &OpenLink) -> String {
    let uses = link.uses_left.map_or_else(|| "any number of uses".to_owned(), |left| format!("{} left", plural(left.into(), "use")));
    format!("{} · {uses} · expires {}", role_name(link.role), until(now, ms(link.expires_at)))
}

/// A role as people read it.
pub(crate) fn role_name(role: Role) -> &'static str {
    match role {
        Role::Owner => "Owner",
        Role::Editor => "Editor",
        Role::Viewer => "Viewer",
    }
}

/// `count` of `unit`, with an s when there is more than one.
fn plural(count: u64, unit: &str) -> String {
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

/// How long after `now` the moment `then` comes, to the nearest unit, both in seconds since the Unix epoch.
pub(crate) fn until(now: u64, then: u64) -> String {
    match then.saturating_sub(now) {
        0 => "now".to_owned(),
        seconds if seconds < 60 * 60 => format!("in {}", plural(seconds.div_ceil(60), "minute")),
        seconds if seconds < 24 * 60 * 60 => format!("in {}", plural((seconds + 30 * 60) / (60 * 60), "hour")),
        seconds => format!("in {}", plural((seconds + 12 * 60 * 60) / (24 * 60 * 60), "day")),
    }
}

/// Now, in seconds since the Unix epoch.
pub(crate) fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Unix milliseconds as seconds.
pub(crate) fn ms(milliseconds: i64) -> u64 {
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
            admin: None,
        }
    }

    #[::core::prelude::v1::test]
    fn search_matches_every_word_in_title_or_detail() {
        let laptop = entry("Dana's Laptop", "Added 3 days ago");
        assert!(laptop.matches(""));
        assert!(laptop.matches("laptop"));
        assert!(laptop.matches("DANA days"));
        assert!(!laptop.matches("dana phone"));
    }

    #[::core::prelude::v1::test]
    fn storage_lists_what_takes_up_space_and_always_says_what_happens_to_removed_graphs() {
        let titles = |used: GetStorageResponse| storage_rows(&used, false).into_iter().map(|(title, ..)| title).collect::<Vec<_>>();
        assert_eq!(titles(GetStorageResponse::default()), ["Graphs", "Removed Graphs"]);
        let used = GetStorageResponse {
            graphs: 1,
            removed: 1,
            old: 1,
            backups: 1,
            other: 1,
        };
        assert_eq!(titles(used), ["Graphs", "Removed Graphs", "Data From Older Versions", "Backups", "Everything Else"]);
    }

    #[::core::prelude::v1::test]
    fn expiry_reads_as_time_ahead() {
        assert_eq!(until(100, 90), "now");
        assert_eq!(until(0, 30), "in 1 minute");
        assert_eq!(until(0, 3 * 3_600), "in 3 hours");
        assert_eq!(until(0, 7 * 86_400), "in 7 days");
        assert_eq!(until(60, 7 * 86_400), "in 7 days", "a link made a minute ago still has a week");
    }
}
