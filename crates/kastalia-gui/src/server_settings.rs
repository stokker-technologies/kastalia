/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Server page of Settings: which server it shows, how the server is reached, who and what is
// on it, and how long it keeps history. The page reads through a [`Source`]: the server built into
// this app, read in process as the person who owns this PC, or a server this device signed in to,
// read over its API. Lists can run to hundreds of entries, so they are searched, filtered by kind
// and drawn as a virtual list: only the rows in view are built.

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
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use kastalia_engine::sync::Role;
use kastalia_protocol::server::v1 as pb;

// Local Imports

use crate::app::Outliner;
use crate::components::{LIST_ROW, ListRow, LongList, h_stack, v_stack};
use crate::settings_dialog::{Row, page};
use crate::theme::{Palette, ui};

/* === Constants === */

/// How many entries the list shows before it scrolls.
const VISIBLE_ENTRIES: usize = 6;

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
    /// Whether a person is an admin, when the one looking may change that.
    pub(crate) admin: Option<Admin>,
}

/// A server account this device signed in to, read with the account's device token.
pub(crate) struct Account {
    url: String,
    token: String,
    /// This device's encryption keys for the account, to move graphs to new keys after a removal.
    identity: Option<std::sync::Arc<kastalia_engine::sync::Identity>>,
}

/// The server built into this app, read in process as the account of the person who owns this PC.
pub(crate) struct ThisPc {
    server: kastalia_server::Server,
    owner: String,
}

/// The Server page's own state, kept by the outliner between frames.
pub(crate) struct ServerSettings {
    pub(crate) search: Entity<InputState>,
    pub(crate) kind: Kind,

    /// The server shown; none is this PC's when it runs, else the first account signed in.
    pub(crate) chosen: Option<Shown>,

    /// The list shown, and the server and kind it was loaded for.
    listing: Listing,
    loaded: Option<(Shown, Kind)>,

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
    ThisPc,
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

/* === Traits === */

/// Where the Server page reads from: a server this device signed in to, or the built-in one.
pub(crate) trait Source {
    /// Every entry of one kind, newest first.
    fn list(&self, kind: Kind) -> Call<Vec<Entry>>;

    /// Signs a device out, stops sharing with someone, or withdraws an invite.
    fn revoke(&self, kind: Kind, id: String) -> Call<()>;

    /// Makes someone an admin of the server, or a member again.
    fn set_admin(&self, id: String, admin: bool) -> Call<()>;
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

    /// What an entry's revoke button says.
    fn revoke_label(self) -> &'static str {
        match self {
            Self::People => "Remove",
            Self::Invites => "Withdraw",
            Self::Graphs | Self::Devices => "Revoke",
        }
    }

    /// What an empty list says.
    fn empty(self) -> &'static str {
        match self {
            Self::Graphs => "No graphs on this server yet.",
            Self::People => "No graph is shared with anyone yet.",
            Self::Devices => "No signed-in devices.",
            Self::Invites => "No open invites.",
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

impl Source for Account {
    fn list(&self, kind: Kind) -> Call<Vec<Entry>> {
        let (url, token) = (self.url.clone(), self.token.clone());
        Box::pin(async move {
            let mut client = crate::connect::accounts(&url, &token)?;
            let now = now();
            match kind {
                Kind::Graphs => {
                    let graphs = crate::connect::all_graphs(&mut client).await?;
                    Ok(graphs
                        .into_iter()
                        .map(|graph| Entry {
                            detail: format!("Created {}", crate::updates::ago(now, ms(graph.created_at))),
                            id: graph.id,
                            title: graph.name,
                            badge: None,
                            revocable: false,
                            admin: None,
                        })
                        .collect())
                }
                Kind::Devices => {
                    let devices = crate::connect::all_devices(&mut client).await?;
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
                            admin: None,
                        })
                        .collect())
                }
                Kind::People => {
                    let me = client.who_am_i(pb::WhoAmIRequest {}).await.map_err(crate::connect::status)?.into_inner();
                    let owner = me.account.is_some_and(|account| account.owner);
                    let people = crate::connect::all_people(&mut client).await?;
                    Ok(people
                        .into_iter()
                        .map(|person| {
                            let role = Role::parse(&person.role).unwrap_or(Role::Viewer);
                            let admin = owner.then(|| Admin::of(person.operator, person.operator_locked));
                            Entry {
                                admin,
                                ..person_entry(now, person.account, person.name, role, person.graphs, person.since)
                            }
                        })
                        .collect())
                }
                Kind::Invites => {
                    let codes = crate::connect::all_share_codes(&mut client).await?;
                    Ok(codes
                        .into_iter()
                        .map(|code| {
                            let role = Role::parse(&code.role).unwrap_or(Role::Viewer);
                            invite_entry(now, code.id, code.graph_name, role, code.uses_left.map(u64::from), code.expires_at)
                        })
                        .collect())
                }
            }
        })
    }

    fn revoke(&self, kind: Kind, id: String) -> Call<()> {
        let (url, token, identity) = (self.url.clone(), self.token.clone(), self.identity.clone());
        Box::pin(async move {
            let mut client = crate::connect::accounts(&url, &token)?;
            if let (Kind::People, Some(identity)) = (kind, identity) {
                // Their graphs move to new keys once they are gone, so later writes stay closed to them.
                let graphs = crate::connect::graphs_with(&mut client, &id).await?;
                client.remove_person(pb::RemovePersonRequest { account: id }).await.map_err(crate::connect::status)?;
                return crate::connect::rotate_keys(&url, &token, &identity, &graphs).await;
            }
            match kind {
                Kind::Devices => client.revoke_device(pb::RevokeDeviceRequest { id }).await.map(drop),
                Kind::People => client.remove_person(pb::RemovePersonRequest { account: id }).await.map(drop),
                Kind::Invites => client.revoke_share_code(pb::RevokeShareCodeRequest { id }).await.map(drop),
                Kind::Graphs => return Err("Graphs are removed from the graph list.".into()),
            }
            .map_err(crate::connect::status)
        })
    }

    fn set_admin(&self, id: String, admin: bool) -> Call<()> {
        let (url, token) = (self.url.clone(), self.token.clone());
        Box::pin(async move {
            let mut client = crate::connect::accounts(&url, &token)?;
            let request = pb::SetOperatorRequest { account: id, operator: admin };
            client.set_operator(request).await.map(drop).map_err(crate::connect::status)
        })
    }
}

impl Source for ThisPc {
    fn list(&self, kind: Kind) -> Call<Vec<Entry>> {
        let (server, owner) = (self.server.clone(), self.owner.clone());
        Box::pin(async move {
            let listing = tokio::task::spawn_blocking(move || this_pc_entries(&server, &owner, kind));
            listing.await.map_err(|error| error.to_string())?.map_err(|error| error.to_string())
        })
    }

    fn revoke(&self, kind: Kind, id: String) -> Call<()> {
        let (server, owner) = (self.server.clone(), self.owner.clone());
        Box::pin(async move {
            let revoking = tokio::task::spawn_blocking(move || match kind {
                Kind::People => server.remove_person(&owner, &id),
                Kind::Invites => server.revoke_share(&owner, &id),
                Kind::Devices => server.revoke_device(&owner, &id),
                Kind::Graphs => Err(kastalia_server::Error::NotFound),
            });
            revoking.await.map_err(|error| error.to_string())?.map_err(|error| error.to_string())
        })
    }

    fn set_admin(&self, id: String, admin: bool) -> Call<()> {
        let (server, owner) = (self.server.clone(), self.owner.clone());
        Box::pin(async move {
            let changing = tokio::task::spawn_blocking(move || server.set_operator(&owner, &id, admin));
            changing.await.map_err(|error| error.to_string())?.map_err(|error| error.to_string())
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
    /// This PC's server, when the app runs one.
    fn this_pc(&self) -> Option<&'static crate::service::Embedded> {
        crate::service::embedded_shown(&self.data_dir, &self.library())
    }

    /// The server the Server page shows: the one chosen while it is still there, else this PC's,
    /// else the first account signed in.
    fn shown(&self) -> Option<Shown> {
        let account = |(url, account): (&str, &str)| self.registry.server(url, account).map(|_| Shown::Account(url.into(), account.into()));
        let chosen = match &self.server_settings.chosen {
            Some(Shown::ThisPc) => self.this_pc().map(|_| Shown::ThisPc),
            Some(Shown::Account(url, id)) => account((url, id)),
            None => None,
        };
        chosen
            .or_else(|| self.this_pc().map(|_| Shown::ThisPc))
            .or_else(|| self.registry.servers.first().map(|server| Shown::Account(server.url.clone(), server.account.clone())))
    }

    /// Where the Server page reads from, when it shows a server.
    fn server_source(&self) -> Option<Box<dyn Source>> {
        match self.shown()? {
            Shown::ThisPc => {
                let server = self.this_pc()?.server.clone();
                let owner = server.local_owner(&self.display_name()).ok()?.id;
                Some(Box::new(ThisPc { server, owner }))
            }
            Shown::Account(url, account) => {
                let server = self.registry.server(&url, &account)?;
                let token = self.secrets.get(&server.secret_key())?;
                let identity = self.stored_identity(&url, &account);
                Some(Box::new(Account { url, token, identity }))
            }
        }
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
            self.server_settings.listing = Listing::Failed("This device has no sign-in for the server. Connect to it again.".into());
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
    let page = page("Server");
    let Some(shown) = this.shown() else {
        let connect = {
            let outliner = entity.downgrade();
            Row::new("No Server", move |_, _| add_server_button(outliner.clone()))
                .description("Sign in to a server to publish graphs to it and to see its graphs, people and devices here.")
                .keywords(["server", "connect", "add server", "sign in"])
        };
        return page.group(SettingGroup::new().item(connect.item())).group(data());
    };
    let label = |shown: &Shown, this: &Outliner| match shown {
        Shown::ThisPc => "This PC".to_owned(),
        Shown::Account(url, account) => {
            this.registry.server(url, account).map(|server| format!("{} · {}", server.label(), server.name)).unwrap_or_default()
        }
    };
    let description = match &shown {
        Shown::ThisPc => "The server built into this app. It serves the graphs you share from this PC.".to_owned(),
        Shown::Account(url, _) => url.clone(),
    };
    let server = {
        let outliner = entity.downgrade();
        let current = label(&shown, this);
        Row::new("Server", move |_, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            let this = entity.read(cx);
            let choices: Vec<(String, Shown)> = this
                .this_pc()
                .map(|_| Shown::ThisPc)
                .into_iter()
                .chain(this.registry.servers.iter().map(|server| Shown::Account(server.url.clone(), server.account.clone())))
                .map(|shown| (label(&shown, this), shown))
                .collect();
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
        .keywords(["account", "signed in", "this pc", "add server", "sign in"])
    };
    let page = page.group(SettingGroup::new().item(server.item()));
    let page = match shown {
        Shown::ThisPc => page.group(access(this)),
        Shown::Account(url, account) => {
            let code = this.server.shown.clone().map(|(text, code)| format!("{text} {code}"));
            page.group(account_group(entity, &url, &account, code, this.server.error.clone()))
        }
    };
    page.group(
        SettingGroup::new().title("Directory").description("Graphs, people, devices and invites on this server.").item(directory(entity)),
    )
    .group(data())
}

/* === Private Functions === */

/// How others reach this PC's server: the local address the app and its agents use, and the
/// tunnel that carries share codes to it from anywhere while a graph is shared.
fn access(this: &Outliner) -> SettingGroup {
    let local = this.this_pc().map(|embedded| embedded.url.clone()).unwrap_or_default();
    let tunnel = this.peers.tunnel_url().map(str::to_owned);
    let (reach, reach_description) = match &tunnel {
        Some(_) => ("Anyone With a Share Code", "People who redeem a share code reach this PC from anywhere, through the tunnel."),
        None => ("This PC Only", "Only apps and agents on this PC. Sharing a graph opens the tunnel for others."),
    };
    let value =
        |text: &'static str| move |_: &mut Window, cx: &mut App| div().text_size(ui(13.)).text_color(Palette::get(cx).muted).child(text);
    let reachable = Row::new("Reachable By", value(reach)).description(reach_description).keywords(["access", "network"]);
    let local = Row::new("Local Address", copy_button("copy-local-address", local.clone()))
        .description(local)
        .keywords(["port", "loopback", "sdk", "agents"]);
    let (state, description) = match (&tunnel, this.peers.tunnel_opening()) {
        (Some(url), _) => ("On", url.clone()),
        (None, true) => ("Opening…", "Finding a relay so others can reach this PC.".to_owned()),
        (None, false) => ("Off", "Opens while you share a graph from this PC, with no port to open on your router.".to_owned()),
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
        .description("How people and apps reach this PC's server.")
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

/// The signed-in account shown: its id, whether all its graphs come here, signing in other
/// devices, and signing out.
fn account_group(entity: &Entity<Outliner>, url: &str, account: &str, code: Option<String>, error: Option<String>) -> SettingGroup {
    let this_account = || (url.to_owned(), account.to_owned());
    let id = Row::new("Your Account", copy_button("copy-account-id", account.to_owned()))
        .description(format!("Account ID {account}"))
        .keywords(["user id", "admin", "kastalia_admins"]);
    let sync_all = {
        let (outliner, (url, account)) = (entity.downgrade(), this_account());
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
    let approve = {
        let (outliner, (url, account)) = (entity.downgrade(), this_account());
        Row::new("Approve a Device", move |_, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            let input = entity.read(cx).server.approve.clone();
            let (outliner, url, account) = (outliner.clone(), url.clone(), account.clone());
            h_stack()
                .gap_2()
                .child(div().w(ui(160.)).child(Input::new(&input).small()))
                .child(Button::new("server-approve").label("Approve").small().outline().on_click(move |_, window, cx| {
                    outliner.update(cx, |this, cx| this.server_approve_device(&url, &account, window, cx)).ok();
                }))
                .into_any_element()
        })
        .description(error.unwrap_or_else(|| "Type the code another device shows while it signs in to this account.".into()))
        .keywords(["sign in", "device", "code"])
    };
    let pairing = {
        let (outliner, (url, account)) = (entity.downgrade(), this_account());
        Row::new("Pairing Code", move |_, _| {
            let (outliner, url, account) = (outliner.clone(), url.clone(), account.clone());
            Button::new("server-pair").label("New Code").small().outline().on_click(move |_, window, cx| {
                outliner.update(cx, |this, cx| this.server_pairing_code(&url, &account, window, cx)).ok();
            })
        })
        .description(code.unwrap_or_else(|| "A code another of your devices types in Add Server to sign in to this account.".into()))
        .keywords(["sign in", "device", "code", "pair"])
    };
    let sign_out = {
        let (outliner, (url, account)) = (entity.downgrade(), this_account());
        Row::new("Sign Out", move |_, _| {
            let (outliner, url, account) = (outliner.clone(), url.clone(), account.clone());
            Button::new("server-sign-out").label("Sign Out").small().outline().on_click(move |_, _, cx| {
                outliner.update(cx, |this, cx| this.server_forget(&url, &account, cx)).ok();
            })
        })
        .description("No more of this account's graphs come here. Graphs already on this device keep syncing.")
        .keywords(["sign out", "log out", "remove server"])
    };
    SettingGroup::new().item(id.item()).item(sync_all.item()).item(approve.item()).item(pairing.item()).item(sign_out.item())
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

/// The searchable, filterable list of the server's graphs, people, devices and invites.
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
    .keywords(["graphs", "people", "devices", "invites", "accounts", "revoke"])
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

/// Every entry of one kind on this PC's server, as `owner` sees it.
fn this_pc_entries(server: &kastalia_server::Server, owner: &str, kind: Kind) -> kastalia_server::Result<Vec<Entry>> {
    let now = now();
    let this_pc_owned = server.is_owner(owner)?;
    Ok(match kind {
        Kind::Graphs => server
            .graphs(owner)?
            .into_iter()
            .map(|(graph, role)| Entry {
                detail: format!("{} · created {}", role_name(role), crate::updates::ago(now, ms(graph.created_at))),
                id: graph.id,
                title: graph.name,
                badge: None,
                revocable: false,
                admin: None,
            })
            .collect(),
        Kind::People => server
            .people(owner)?
            .into_iter()
            .map(|person| {
                let admin = this_pc_owned.then(|| Admin::of(person.operator, server.operator_locked(&person.account)));
                Entry {
                    admin,
                    ..person_entry(now, person.account, person.name, person.role, person.graphs, person.since)
                }
            })
            .collect(),
        Kind::Devices => server
            .devices(owner)?
            .into_iter()
            .map(|device| Entry {
                detail: format!(
                    "Signed in {} · last seen {}",
                    crate::updates::ago(now, ms(device.created_at)),
                    crate::updates::ago(now, ms(device.last_used_at))
                ),
                id: device.id,
                title: device.name,
                badge: None,
                revocable: true,
                admin: None,
            })
            .collect(),
        Kind::Invites => server
            .shares(owner)?
            .into_iter()
            .map(|share| {
                let uses = share.uses_left.map(|left| left.unsigned_abs());
                invite_entry(now, share.hash, share.graph_name, share.role, uses, share.expires_at)
            })
            .collect(),
    })
}

/// Someone the owner shares graphs with: their role, on how many graphs, and since when.
fn person_entry(now: u64, account: String, name: String, role: Role, graphs: u32, since: i64) -> Entry {
    Entry {
        detail: format!(
            "{} on {} · since {} · {account}",
            role_name(role),
            plural(graphs.into(), "graph"),
            crate::updates::ago(now, ms(since))
        ),
        id: account,
        title: name,
        badge: None,
        revocable: true,
        admin: None,
    }
}

/// A share code that still works, named by the graph it shares; `uses` is none for any number.
fn invite_entry(now: u64, id: String, graph_name: String, role: Role, uses: Option<u64>, expires_at: i64) -> Entry {
    let uses = uses.map_or_else(|| "any number of uses".to_owned(), |left| format!("{} left", plural(left, "use")));
    Entry {
        detail: format!("{} · {uses} · expires {}", role_name(role), until(now, ms(expires_at))),
        id,
        title: graph_name,
        badge: None,
        revocable: true,
        admin: None,
    }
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

/// How long after `now` the moment `then` comes, both in seconds since the Unix epoch.
fn until(now: u64, then: u64) -> String {
    match then.saturating_sub(now) {
        0 => "now".to_owned(),
        seconds if seconds < 60 * 60 => format!("in {}", plural(seconds.div_ceil(60), "minute")),
        seconds if seconds < 24 * 60 * 60 => format!("in {}", plural(seconds / (60 * 60), "hour")),
        seconds => format!("in {}", plural(seconds / (24 * 60 * 60), "day")),
    }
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
            admin: None,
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

    #[::core::prelude::v1::test]
    fn expiry_reads_as_time_ahead() {
        assert_eq!(until(100, 90), "now");
        assert_eq!(until(0, 30), "in 1 minute");
        assert_eq!(until(0, 3 * 3_600), "in 3 hours");
        assert_eq!(until(0, 7 * 86_400), "in 7 days");
    }
}
