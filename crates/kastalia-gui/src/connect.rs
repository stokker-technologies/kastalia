/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Servers and their graphs, kept apart. A device signs in to a server in `crate::sign_in`; here are
// the accounts it holds: which graphs they have, which of them come here and what changed on them
// meanwhile. Add Graph > From Server copies one of a server's graphs here, and Publish to Server moves
// a local graph onto one. Each synced graph is a replica in the library that follows its server. The
// account's token and keys are in the system keychain.

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

// Third Party Imports
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kastalia_engine::sync::account::{self, SignedIn};
use kastalia_engine::sync::login;
use kastalia_engine::sync::sharing::{self, Invitation};
use kastalia_engine::sync::{Identity, ServerAddress, ServerGraph, ShareLink, graphs_on, join_server};
use kastalia_protocol::server::v2::GetPlanResponse;
use kastalia_registry::{Auth, Remote, Saved, Server, identity_key};

// Local Imports
use crate::app::Outliner;
use crate::components::{LIST_ROW, ListRow, LongList, h_stack, label, matches_words, v_stack};
use crate::theme::ui;

/* === Constants === */

/// How many server graphs are copied here at once.
const JOINS: usize = 4;

/// How long to wait before asking a server again that did not answer.
const AWAIT_AGAIN: Duration = Duration::from_secs(60);

/// How often the app asks its servers what changed on its accounts, such as a device that was added.
const CHECK_EVERY: Duration = Duration::from_secs(5 * 60);

/// What the app says when a server it was signed in to has no working sign-in for it.
pub(crate) const SIGNED_OUT: &str = "This device is not connected to this server. Press Reconnect on the Graphs page.";

/// What the app's own server is called wherever servers are listed.
pub(crate) const THIS_DEVICE: &str = "This Device";

/* === Structs === */

/// The server accounts this device holds, and the one Add Graph lists.
pub(crate) struct ServerForm {
    /// Filters the account's graphs, which can number in the hundreds.
    pub(crate) filter: Entity<InputState>,
    pub(crate) session: Option<ServerSession>,
    pub(crate) graphs: Vec<ServerGraph>,
    pub(crate) busy: bool,
    pub(crate) error: Option<String>,

    /// How many graphs here stopped syncing when the last login took the place of an account from an
    /// older version.
    pub(crate) unpublished: usize,

    /// The server account Publish to Server uploads to, by url and account id.
    pub(crate) publish_to: Option<(String, String)>,

    /// What the servers last said about the accounts, by url and account id.
    pub(crate) facts: BTreeMap<(String, String), Facts>,

    /// The accounts whose other devices may ask to be let in by a login, which this device waits for.
    awaiting: BTreeSet<(String, String)>,

    /// The bytes each graph takes up on this device, by its database.
    pub(crate) sizes: BTreeMap<PathBuf, u64>,

    /// The names of devices this one just let in, so their arrival is no news.
    pub(crate) added: Vec<String>,

    /// Asks the servers again now and then.
    checking: Option<Task<()>>,

    /// The ids of the server graphs being copied here, so a graph is joined once at a time.
    joining: BTreeSet<String>,

    /// Server graphs waiting to be copied here, at most `JOINS` at a time: an account can hold
    /// hundreds.
    queued: VecDeque<(ServerSession, ServerGraph)>,
}

/// What a server says about an account.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Facts {
    /// Whether it runs the server, and whether it decides who else does.
    pub(crate) operator: bool,
    pub(crate) owner: bool,

    /// When it will be deleted, in Unix milliseconds; 0 when it stays.
    pub(crate) deleted_at: i64,

    /// What the server is for and its operator's own words about it.
    pub(crate) description: String,
    pub(crate) tags: Vec<String>,

    /// The server's login service, by name; empty without one.
    pub(crate) provider: String,

    /// What the account may keep there, and how much it does.
    pub(crate) plan: GetPlanResponse,

    /// Every graph the account can open.
    pub(crate) graphs: Vec<ServerGraph>,
}

/// What a dialog with several steps waits for. The answer to something it gave up is dropped.
#[derive(Debug, Default)]
pub(crate) struct Attempt {
    pub(crate) busy: bool,
    pub(crate) error: Option<String>,
    count: u64,
}

/// A signed-in device on a server.
#[derive(Clone, Debug)]
pub(crate) struct ServerSession {
    pub(crate) url: String,
    pub(crate) token: String,
    pub(crate) account: String,
    pub(crate) name: String,
    pub(crate) server: String,

    /// The keys that open the account's graphs and sign what this device writes.
    pub(crate) identity: Arc<Identity>,
}

/* === Implementations === */

impl ServerForm {
    pub(crate) fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            filter: cx.new(|cx| InputState::new(window, cx).placeholder("Filter graphs by name")),
            session: None,
            graphs: Vec::new(),
            busy: false,
            error: None,
            unpublished: 0,
            publish_to: None,
            facts: BTreeMap::new(),
            awaiting: BTreeSet::new(),
            sizes: BTreeMap::new(),
            added: Vec::new(),
            checking: None,
            joining: BTreeSet::new(),
            queued: VecDeque::new(),
        }
    }
}

impl Attempt {
    /// Stops waiting, and forgets what went wrong.
    pub(crate) fn give_up(&mut self) {
        self.count += 1;
        self.busy = false;
        self.error = None;
    }
}

impl ServerSession {
    /// Where its calls go, and the token they carry.
    pub(crate) fn address(&self) -> ServerAddress {
        ServerAddress {
            url: self.url.clone(),
            token: self.token.clone(),
        }
    }

    pub(crate) fn key(&self) -> (String, String) {
        (self.url.clone(), self.account.clone())
    }

    /// What a graph's link to this account is stored under: the server's address and the account.
    pub(crate) fn link(&self) -> (String, String) {
        let here = crate::service::is_this_device(&self.url);
        let server = if here { kastalia_engine::sync::THIS_DEVICE.to_owned() } else { self.url.clone() };
        (server, self.account.clone())
    }
}

impl Outliner {
    /// The app's own server as a session, so it is called like any other: signed in as the person
    /// whose device this is. `None` when the app runs without a server.
    pub(crate) fn this_device(&self) -> Option<ServerSession> {
        let embedded = crate::service::embedded_shown(&self.data_dir)?;
        let name = self.display_name();
        if let Err(error) = embedded.sign_in_owner(&name) {
            tracing::warn!(%error, "cannot sign in to this device's server");
            return None;
        }
        Some(ServerSession {
            url: embedded.url.clone(),
            token: embedded.token.clone(),
            account: embedded.owner.id.clone(),
            name,
            server: THIS_DEVICE.to_owned(),
            identity: Arc::clone(&embedded.owner),
        })
    }

    /// The server account this device is signed in to as a session, with its token and keys from the
    /// keychain. `None` when it logged out, or when either is gone.
    pub(crate) fn account_session(&self, url: &str, account: &str) -> Option<ServerSession> {
        let server = self.registry.server(url, account).filter(|server| !server.logged_out)?;
        Some(ServerSession {
            url: server.url.clone(),
            token: self.secrets.get(&server.secret_key())?,
            account: server.account.clone(),
            name: server.name.clone(),
            server: server.label().to_owned(),
            identity: self.stored_identity(url, account)?,
        })
    }

    /// The keys this device holds for `account` on `url`.
    pub(crate) fn stored_identity(&self, url: &str, account: &str) -> Option<Arc<Identity>> {
        let stored = self.secrets.get(&identity_key(url, account))?;
        Identity::from_text(&stored).ok().map(Arc::new)
    }

    /// Keeps `identity` as this device's keys for its account on `url`.
    pub(crate) fn store_identity(&self, url: &str, identity: &Identity) -> Result<Saved, String> {
        let saved = self.secrets.set(&identity_key(url, &identity.id), &identity.to_text());
        saved.map_err(|error| format!("Cannot keep the account's keys: {error}"))
    }

    /// Why the last server call failed.
    pub(crate) fn render_server_error(&self) -> Option<Div> {
        let error = self.server.error.clone()?;
        Some(div().text_size(ui(13.)).text_color(self.palette.danger).child(error))
    }

    /// Makes `url` and `account` the server Add Graph lists, and lists its graphs.
    pub(crate) fn choose_account(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.server.error = None;
        self.server.graphs.clear();
        self.server.session = self.account_session(url, account);
        if self.server.session.is_none() && self.registry.server(url, account).is_some() {
            self.server.error = Some(SIGNED_OUT.into());
        }
        if let Some(session) = self.server.session.clone() {
            self.list_account(session, window, cx);
        }
        cx.notify();
    }

    /// Lists a server account's graphs for Add Graph, without copying any here.
    fn list_account(&mut self, session: ServerSession, window: &mut Window, cx: &mut Context<Self>) {
        let listed = session.clone();
        let listing = async move { graphs_on(&listed.address(), &listed.identity).await.map_err(refusal) };
        self.server_call(true, listing, window, cx, move |this, graphs, _, cx| {
            if this.server.session.as_ref().is_some_and(|shown| shown.url == session.url && shown.account == session.account) {
                this.server.graphs = graphs;
            }
            cx.notify();
        });
    }

    /// Add Graph's From Server tab: a signed-in server's graphs, to copy here or create anew.
    pub(crate) fn render_connect(&self, outliner: WeakEntity<Self>, cx: &App) -> Div {
        let palette = self.palette;
        let form = &self.server;
        let field = |text: &'static str| div().pt_1().child(label(text, &palette));
        let note = |text: String| div().text_size(ui(12.)).text_color(palette.faint).child(text);
        let add_server = {
            let outliner = outliner.clone();
            Button::new("server-add").label("Add Server…").small().outline().on_click(move |_, window, cx| {
                window.close_dialog(cx);
                outliner.update(cx, |this, cx| this.open_add_server(window, cx)).ok();
            })
        };
        if self.registry.signed_in().next().is_none() {
            return v_stack()
                .gap_2()
                .text_size(ui(14.))
                .child(div().child("Add a server first. Servers you add are listed in Settings > Server."))
                .child(h_stack().justify_end().child(add_server));
        }
        let picker = self.server_picker(
            "server-pick",
            outliner.clone(),
            form.session.as_ref().map(|session| (session.url.clone(), session.account.clone())),
            |this, url, account, window, cx| {
                this.choose_account(&url, &account, window, cx);
            },
        );
        let body = match &form.session {
            None => v_stack().gap_2().child(note("Choose a server to list its graphs.".into())),
            Some(session) => {
                let shown = self.shown_server_graphs(cx).len();
                // Only the Rows on Screen Are Built: an Account Can Hold Hundreds of Graphs.
                let rows = {
                    let outliner = outliner.clone();
                    let empty = if form.graphs.is_empty() { "No graphs yet." } else { "No graph matches the filter." };
                    LongList::new("server-graphs", shown, LIST_ROW, move |range, _, cx| {
                        let Some(this) = outliner.upgrade() else { return Vec::new() };
                        let this = this.read(cx);
                        let graphs = this.shown_server_graphs(cx);
                        range.map(|row| this.render_server_graph(row, &graphs[row], outliner.clone())).collect()
                    })
                    .visible(5)
                    .empty(empty)
                };
                v_stack()
                    .gap_1()
                    .child(note(format!("Logged in to {} as {}. Sync Here copies a graph to this device.", session.server, session.name)))
                    .child(field("Graphs on the Server"))
                    .when(form.graphs.len() > crate::graphs::FILTER_FROM, |list| list.child(Input::new(&form.filter).small()))
                    .child(rows)
                    .child(field("New Graph"))
                    .child(Input::new(&self.graph_form.name).small())
            }
        };
        v_stack()
            .gap_2()
            .text_size(ui(14.))
            .child(h_stack().gap_2().child(div().flex_1().child(label("Server", &palette))).child(picker).child(add_server))
            .child(body)
            .children(self.render_server_error())
    }

    /// A button naming the chosen server account that opens a menu of every signed-in one.
    pub(crate) fn server_picker(
        &self, id: &'static str, outliner: WeakEntity<Self>, chosen: Option<(String, String)>,
        pick: fn(&mut Self, String, String, &mut Window, &mut Context<Self>),
    ) -> impl IntoElement + use<> {
        let name =
            |server: &Server| format!("{} · {}", server.label(), if server.name.is_empty() { &server.account } else { &server.name });
        let current = chosen
            .as_ref()
            .and_then(|(url, account)| self.registry.server(url, account))
            .map_or_else(|| "Choose a Server".to_owned(), name);
        let choices: Vec<(String, bool, String, String)> = self
            .registry
            .signed_in()
            .map(|server| {
                let checked = chosen.as_ref().is_some_and(|(url, account)| *url == server.url && *account == server.account);
                (name(server), checked, server.url.clone(), server.account.clone())
            })
            .collect();
        Button::new(id).label(current).small().outline().dropdown_caret(true).dropdown_menu_with_anchor(
            Anchor::TopRight,
            move |menu, _, _| {
                choices.iter().fold(menu, |menu, (title, checked, url, account)| {
                    let (outliner, url, account) = (outliner.clone(), url.clone(), account.clone());
                    menu.item(PopupMenuItem::new(title.clone()).checked(*checked).on_click(move |_, window, cx| {
                        let (url, account) = (url.clone(), account.clone());
                        outliner.update(cx, |this, cx| pick(this, url, account, window, cx)).ok();
                    }))
                })
            },
        )
    }

    /// The account's graphs whose names hold the filter's text.
    fn shown_server_graphs(&self, cx: &App) -> Vec<ServerGraph> {
        let filter = self.server.filter.read(cx).value();
        self.server.graphs.iter().filter(|graph| matches_words(&filter, &[&graph.name])).cloned().collect()
    }

    /// A row of the account's graph list: its name, whether it is here, and Open or Sync Here.
    fn render_server_graph(&self, row: usize, graph: &ServerGraph, outliner: WeakEntity<Self>) -> AnyElement {
        let Some(session) = &self.server.session else { return div().into_any_element() };
        let (id, name) = (graph.id.clone(), graph.name.clone());
        let here = self.registry.synced(&session.url, &session.account, &id, &name).is_some();
        ListRow::new(row, graph.name.clone())
            .detail(if here { "On This Device" } else { "Not Synced Here" })
            .trailing(
                Button::new(SharedString::from(format!("server-open-{id}")))
                    .label(if here { "Open" } else { "Sync Here" })
                    .small()
                    .outline()
                    .disabled(self.server.busy)
                    .on_click(move |_, window, cx| {
                        let (id, name) = (id.clone(), name.clone());
                        outliner.update(cx, |this, cx| this.server_open_graph(id, name, window, cx)).ok();
                    }),
            )
            .into_any_element()
    }

    /// Keeps what a sign-in gave this device and starts using it. The account is remembered, so its
    /// graphs keep arriving on later starts without signing in again.
    pub(crate) fn server_signed_in(
        &mut self, url: String, label: String, signed_in: &SignedIn, window: &mut Window, cx: &mut Context<Self>,
    ) -> Result<ServerSession, String> {
        let identity = &signed_in.identity;
        let server = Server {
            url: url.clone(),
            account: identity.id.clone(),
            name: identity.profile(&signed_in.account).name,
            title: label,
            named: self.settings.name.clone(),
            ..Server::default()
        };
        let earlier = self.secrets.get(&server.secret_key()).filter(|earlier| *earlier != signed_in.token);
        let kept = self.store_identity(&url, identity)?;
        self.secrets.set(&server.secret_key(), &signed_in.token).map_err(|error| format!("Cannot keep the sign-in: {error}"))?;
        self.registry.sign_in(server.clone());
        self.registry.name_account(&url, &server.account, &server.name);
        self.save_registry();
        if kept == Saved::Session {
            self.status = Some(
                format!(
                    "No keychain is available, so this device signs in to {} again after {} quits.",
                    server.label(),
                    crate::pack::label()
                )
                .into(),
            );
        }
        let session = self.account_session(&url, &server.account).ok_or("The keychain did not keep the sign-in.")?;
        // The Sign-In This One Replaces Would Stay on the Server's List of Devices.
        if let Some(token) = earlier {
            self.end_sign_in(ServerAddress { url, token }, None);
        }
        self.server.unpublished = self.forget_unreadable(&session.url, &session.account, window, cx);
        self.server.session = Some(session.clone());
        self.server.error = None;
        self.server_settings.chosen = Some(crate::server_settings::Shown::Account(session.url.clone(), session.account.clone()));
        if has_server_remote(self) {
            self.connect_peers(window, cx);
        }
        self.sync_account(session.clone(), window, cx);
        self.check_account(session.clone(), window, cx);
        Ok(session)
    }

    /// Forgets the accounts on `url`, other than `account`, whose keys an older version kept in a form
    /// that opens nothing any more. Their graphs stay here, ready to be published again. How many
    /// graphs that is.
    pub(crate) fn forget_unreadable(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) -> usize {
        let others = self.registry.servers.iter().filter(|server| server.url == url && server.account != account);
        let unreadable: Vec<String> = others.map(|server| server.account.clone()).filter(|other| self.is_unreadable(url, other)).collect();
        let mut graphs = 0;
        for other in unreadable {
            graphs += self.account_graphs(url, &other).len();
            self.forget_account(url, &other, window, cx);
        }
        graphs
    }

    /// The servers with an account here whose keys an older version kept; see [`Self::is_unreadable`].
    pub(crate) fn upgraded_servers(&self) -> Vec<String> {
        let servers = self.registry.servers.iter().filter(|server| self.is_unreadable(&server.url, &server.account));
        servers.map(|server| server.url.clone()).collect()
    }

    /// Whether an older version kept the keys of `account` in a form that opens nothing any more, so
    /// the person needs a new account there.
    pub(crate) fn is_unreadable(&self, url: &str, account: &str) -> bool {
        self.secrets.get(&identity_key(url, account)).is_some() && self.stored_identity(url, account).is_none()
    }

    /// Ends the sign-in `address` holds, of `device` when it is known, without waiting for the
    /// server.
    pub(crate) fn end_sign_in(&self, address: ServerAddress, device: Option<String>) {
        let Ok(runtime) = crate::service::runtime() else { return };
        runtime.spawn(async move {
            let ended = match device {
                Some(device) => account::sign_out(&address, &device).await,
                None => account::sign_out_here(&address).await,
            };
            if let Err(error) = ended {
                tracing::warn!(%error, "a server still lists a sign-in this device gave up");
            }
        });
    }

    /// Joins the graph a share link opens with an account this device has on that server, and copies
    /// it here.
    pub(crate) fn accept_link(&mut self, session: ServerSession, link: ShareLink, window: &mut Window, cx: &mut Context<Self>) {
        let (joined, name) = (session.clone(), session.name.clone());
        let joining = async move {
            let address = joined.address();
            let invitation = Invitation::read(&address, link.secret).await.map_err(refusal)?;
            invitation.accept(&address, &joined.identity, &name).await.map_err(refusal)?;
            Ok((invitation.graph, invitation.name))
        };
        self.server_call(false, joining, window, cx, move |this, (id, name), window, cx| {
            this.server.session = Some(session);
            this.server_open_graph(id, name, window, cx);
        });
    }

    /// Signs in again, from the keychain, to every server account this device remembers, and syncs
    /// their graphs here. Runs on start.
    pub(crate) fn sync_servers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.note_logged_out(cx);
        for session in self.sessions() {
            self.sync_account(session.clone(), window, cx);
            self.check_account(session, window, cx);
        }
        self.server.checking = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(CHECK_EVERY).await;
                let checked = this.update_in(cx, |this, window, cx| {
                    for session in this.sessions() {
                        this.check_account(session, window, cx);
                    }
                });
                if checked.is_err() {
                    break;
                }
            }
        }));
    }

    /// Marks the accounts whose sign-in or keys are gone from the keychain as logged out, so each
    /// place offers Reconnect.
    fn note_logged_out(&mut self, cx: &mut Context<Self>) {
        let lost: Vec<(String, String)> = self
            .registry
            .signed_in()
            .filter(|server| self.account_session(&server.url, &server.account).is_none())
            .map(|server| (server.url.clone(), server.account.clone()))
            .collect();
        let (mut names, mut upgraded) = (Vec::new(), true);
        for (url, account) in &lost {
            upgraded &= self.is_unreadable(url, account);
            let Some(server) = self.registry.server_mut(url, account) else { continue };
            server.logged_out = true;
            names.push(server.label().to_owned());
        }
        if names.is_empty() {
            return;
        }
        self.save_registry();
        let names = names.join(", ");
        self.status = Some(
            match upgraded {
                true => format!("Your server {names} has to be connected again after the upgrade. Your graphs are still here. Press Reconnect on the Graphs page."),
                false => format!("No longer connected to your server {names}. To sync again, press Reconnect on the Graphs page."),
            }
            .into(),
        );
        cx.notify();
    }

    /// Takes in that the server signed this device out. The account's keys stay, so what is here is
    /// not lost, and the Graphs page offers Reconnect.
    fn logged_out_by_server(&mut self, session: &ServerSession, window: &mut Window, cx: &mut Context<Self>) {
        let Some(server) = self.registry.server_mut(&session.url, &session.account) else { return };
        server.logged_out = true;
        let secret = server.secret_key();
        if let Err(error) = self.secrets.delete(&secret) {
            tracing::warn!(%error, "cannot delete a sign-in that ended");
        }
        self.save_registry();
        self.drop_account(&session.url, &session.account);
        self.forget_server_list();
        self.connect_peers(window, cx);
        self.status = Some(
            format!("Your server {} disconnected this device. To sync again, press Reconnect on the Graphs page.", session.server).into(),
        );
        cx.notify();
    }

    /// Every server account this device is signed in to that the organization allows.
    pub(crate) fn sessions(&self) -> Vec<ServerSession> {
        let allowed = self.registry.signed_in().filter(|server| crate::policy::get().server(&server.url).is_ok());
        allowed.filter_map(|server| self.account_session(&server.url, &server.account)).collect()
    }

    /// Asks a server what changed on an account since this device last looked: follows its keys, and
    /// says when a device was added. A name set here that the account does not have yet goes there first.
    pub(crate) fn check_account(&mut self, session: ServerSession, window: &mut Window, cx: &mut Context<Self>) {
        let asked = session.clone();
        let naming = self.unsent_name(&session);
        let called = naming.as_ref().map(|(_, name)| name.clone());
        let checking = async move {
            let address = asked.address();
            let checked = async {
                let (account, newer) = account::refresh(&address, &asked.identity).await?;
                let identity = newer.as_ref().unwrap_or(&asked.identity);
                if let Some(name) = &called {
                    account::rename(&address, identity, name).await?;
                }
                let devices = account::devices(&address, identity).await?;
                let info = account::server_info(&address).await?;
                let facts = Facts {
                    operator: account.operator,
                    owner: account.owner,
                    deleted_at: account.deleted_at,
                    description: info.description,
                    tags: info.tags,
                    provider: info.provider,
                    plan: account::plan(&address, false).await?,
                    graphs: graphs_on(&address, identity).await?,
                };
                Ok::<_, kastalia_engine::Error>((account, newer, devices, facts))
            };
            Ok(checked.await)
        };
        self.server_call(true, checking, window, cx, move |this, checked: kastalia_engine::Result<_>, window, cx| {
            // Logged Out or Signed In Anew Meanwhile.
            if this.account_session(&session.url, &session.account).is_none_or(|now| now.token != session.token) {
                return;
            }
            let (account, newer, devices, facts) = match checked {
                Ok(checked) => checked,
                Err(kastalia_engine::Error::SignIn) => return this.logged_out_by_server(&session, window, cx),
                // The Account Has Other Keys Now, So Nothing Syncs Until the Person Signs In Again.
                Err(kastalia_engine::Error::Denied(reason)) => {
                    this.status = Some(format!("{}: {reason}", session.server).into());
                    return;
                }
                Err(error) => return tracing::debug!(%error, "cannot check a server account"),
            };
            if !facts.provider.is_empty() {
                this.await_devices(session.clone(), window, cx);
            }
            let deleted_at = facts.deleted_at;
            let before = this.server.facts.insert(session.key(), facts);
            if deleted_at != 0 && before.is_none_or(|before| before.deleted_at == 0) {
                this.inform(format!(
                    "Your account on {} is deleted {}. Settings > Server can keep it.",
                    session.server,
                    crate::server_settings::until(crate::server_settings::now(), crate::server_settings::ms(deleted_at))
                ));
            }
            let (named, name) = match naming {
                Some((setting, name)) => (Some(setting), name),
                None => (None, newer.as_ref().unwrap_or(&session.identity).profile(&account).name),
            };
            if let Some(identity) = &newer {
                if let Err(error) = this.store_identity(&session.url, identity) {
                    this.status = Some(error.into());
                }
                this.connect_peers(window, cx);
            }
            let renamed = this.registry.name_account(&session.url, &session.account, &name);
            let Some(server) = this.registry.server_mut(&session.url, &session.account) else { return };
            let known = std::mem::replace(&mut server.devices, devices.iter().map(|device| device.id.clone()).collect());
            let changed = renamed || named.is_some() || known != server.devices;
            if let Some(setting) = &named {
                server.named.clone_from(setting);
            }
            if changed {
                this.save_registry();
            }
            // The Graphs of the Account Carry Its Name in Their Member Lists.
            if named.is_some() {
                this.settle_graphs(&session.url, &session.account);
            }
            // The First Look Knows No Device Yet, So None of Them Is News.
            let mut added: Vec<String> = devices
                .into_iter()
                .filter(|device| !known.is_empty() && !device.current && !known.contains(&device.id))
                .map(|device| device.name)
                .collect();
            added.retain(|name| match this.server.added.iter().position(|expected| expected == name) {
                Some(expected) => {
                    this.server.added.swap_remove(expected);
                    false
                }
                None => true,
            });
            if !added.is_empty() {
                this.inform(format!(
                    "{} was added to your account on {}. If that was not you, report it as lost in Settings > Server.",
                    added.join(", "),
                    session.server
                ));
            }
        });
    }

    /// Waits for a device that logged in to the account of `session`, and asks for the code it shows.
    /// Ends once this device is signed out.
    fn await_devices(&mut self, session: ServerSession, window: &mut Window, cx: &mut Context<Self>) {
        if !self.server.awaiting.insert(session.key()) {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let mut waiting = false;
            loop {
                let address = session.address();
                let Ok(runtime) = crate::service::runtime() else { break };
                let answer = runtime.spawn(async move { account::await_device(&address, waiting).await }).await;
                let answer = answer.ok().and_then(Result::ok);
                let live = this.update_in(cx, |this, window, cx| {
                    let live = this.account_session(&session.url, &session.account).is_some_and(|now| now.token == session.token);
                    match answer {
                        Some(true) if live && !waiting => this.device_waits(&session, window, cx),
                        Some(false) if live && waiting => this.device_left(window, cx),
                        _ => {}
                    }
                    live
                });
                if !live.unwrap_or(false) {
                    break;
                }
                waiting = answer.unwrap_or(waiting);
                cx.background_executor().timer(if answer.is_some() { Duration::from_secs(1) } else { AWAIT_AGAIN }).await;
            }
            this.update(cx, |this, _| this.server.awaiting.remove(&session.key())).ok();
        })
        .detach();
    }

    /// Someone logged in to the account on another device, which shows a code now.
    fn device_waits(&mut self, session: &ServerSession, window: &mut Window, cx: &mut Context<Self>) {
        // Never Over Something the Person Is in the Middle Of, Whose Keys Would Go to the Dialog.
        let elsewhere = window.focused(cx).is_some_and(|focused| focused != self.focus);
        if window.has_active_dialog(cx) || self.editing.is_some() || elsewhere {
            self.inform(format!(
                "Another device logged in to your account on {}. To let it in, open Settings > Server > Add a Device.",
                session.server
            ));
            return cx.notify();
        }
        // Where the Keys Go Back to Once the Dialog Closes.
        window.focus(&self.focus, cx);
        self.open_add_device(&session.url, &session.account, window, cx);
        self.account.asked_for = true;
        cx.notify();
    }

    /// Logs in to the account again in the browser, once its login ran out and its plan with it.
    pub(crate) fn renew_login(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.account_session(url, account) else { return };
        let address = session.address();
        let beginning = async move { login::begin(&address).await.map_err(refusal) };
        self.server_call(true, beginning, window, cx, move |this, begun, window, cx| {
            cx.open_url(begun.url());
            let finishing = async move { begun.wait().await.map_err(refusal) };
            this.server_call(true, finishing, window, cx, move |this, _, window, cx| {
                window.activate_window();
                this.inform(format!("Logged in to {} again.", session.server));
                this.check_account(session, window, cx);
            });
        });
    }

    /// Asks the login service which plan the account has now, such as after choosing one.
    pub(crate) fn check_plan(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.account_session(url, account) else { return };
        self.server.error = None;
        let address = session.address();
        let asking = async move { account::plan(&address, true).await.map_err(refusal) };
        self.server_call(true, asking, window, cx, move |this, plan, _, cx| {
            this.inform(match plan.label.as_str() {
                "" => format!("Your account on {} has no plan.", session.server),
                label => format!("Your account on {} has the {label} plan.", session.server),
            });
            this.server.facts.entry(session.key()).or_default().plan = plan;
            cx.notify();
        });
    }

    /// Brings the Graphs view up to date: what the servers hold, and how big the graphs here are.
    pub(crate) fn look_over_graphs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.server.error = None;
        for session in self.sessions() {
            self.check_account(session, window, cx);
        }
        let databases: Vec<PathBuf> = self.registry.graphs.iter().map(|graph| graph.path.clone()).collect();
        let measuring = cx.background_executor().spawn(async move {
            databases.into_iter().map(|database| (kept_at(&database), database)).map(|(size, database)| (database, size)).collect()
        });
        cx.spawn(async move |this, cx| {
            let sizes: BTreeMap<PathBuf, u64> = measuring.await;
            this.update(cx, |this, cx| {
                this.server.sizes = sizes;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Copies the graph `id` of a server account here, without leaving the open graph.
    pub(crate) fn sync_here(&mut self, key: &(String, String), id: String, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.account_session(&key.0, &key.1) else {
            return self.server_fail(SIGNED_OUT.into(), cx);
        };
        self.server.error = None;
        self.registry.set_stopped(&session.url, &session.account, &id, false);
        self.save_registry();
        self.server_join(session, id, name, false, window, cx);
        cx.notify();
    }

    /// Whether the server graph `id` is being copied here.
    pub(crate) fn is_arriving(&self, id: &str) -> bool {
        self.server.joining.contains(id) || self.server.queued.iter().any(|(_, queued)| queued.id == id)
    }

    /// Lists the account's graphs and, when the account syncs all its graphs here, copies each one
    /// this device lacks into the library, except the graphs stopped here.
    pub(crate) fn sync_account(&mut self, session: ServerSession, window: &mut Window, cx: &mut Context<Self>) {
        let listed = session.clone();
        let listing = async move { graphs_on(&listed.address(), &listed.identity).await.map_err(refusal) };
        self.server_call(true, listing, window, cx, move |this, graphs, window, cx| {
            // Signed Out Meanwhile: the Account's Graphs No Longer Come Here.
            if this.registry.server(&session.url, &session.account).is_none_or(|server| server.logged_out) {
                return;
            }
            if this.server.session.as_ref().is_some_and(|shown| shown.url == session.url && shown.account == session.account) {
                this.server.graphs.clone_from(&graphs);
            }
            this.server.facts.entry(session.key()).or_default().graphs.clone_from(&graphs);
            let Some(server) = this.registry.server(&session.url, &session.account) else { return };
            if !server.sync_all {
                return cx.notify();
            }
            let stopped = server.stopped.clone();
            let missing: Vec<ServerGraph> = graphs
                .into_iter()
                .filter(|graph| !stopped.contains(&graph.id))
                .filter(|graph| this.registry.synced(&session.url, &session.account, &graph.id, &graph.name).is_none())
                .collect();
            for graph in missing {
                if !this.server.joining.contains(&graph.id) && !this.server.queued.iter().any(|(_, queued)| queued.id == graph.id) {
                    this.server.queued.push_back((session.clone(), graph));
                }
            }
            this.join_queued(window, cx);
            cx.notify();
        });
    }

    /// Starts copying queued graphs here while fewer than `JOINS` copies run.
    fn join_queued(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while self.server.joining.len() < JOINS
            && let Some((session, graph)) = self.server.queued.pop_front()
        {
            self.server_join(session, graph.id, graph.name, false, window, cx);
        }
    }

    /// Makes the graph named in Add Graph on the chosen server, and opens it.
    pub(crate) fn server_create_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.server.session.clone() else { return };
        let name = self.graph_form.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return self.server_fail("Name the new graph.".into(), cx);
        }
        let me = session.name.clone();
        let creating = async move {
            let id = kastalia_domain::NodeId::generate().to_string();
            sharing::publish(&session.address(), &session.identity, &id, &name, &me).await.map_err(refusal)?;
            Ok((id, name))
        };
        self.server_call(false, creating, window, cx, |this, (id, name), window, cx| {
            this.graph_form.name.update(cx, |input, cx| input.set_value("", window, cx));
            this.server_open_graph(id, name, window, cx);
        });
    }

    /// Opens a server graph: its copy on this device, or a new copy, which also resumes syncing it
    /// here if it had been stopped.
    pub(crate) fn server_open_graph(&mut self, id: String, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.server.session.clone() else { return };
        self.adopt_graphs();
        if let Some(local) = self.registry.synced(&session.url, &session.account, &id, &name).map(|graph| graph.name.clone()) {
            window.close_dialog(cx);
            return self.switch_graph(&local, window, cx);
        }
        self.registry.set_stopped(&session.url, &session.account, &id, false);
        self.save_registry();
        self.server_join(session, id, name, true, window, cx);
    }

    /// Copies a server graph into a new folder in the library and registers it, opening it when
    /// `open` holds.
    fn server_join(&mut self, session: ServerSession, id: String, name: String, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = crate::policy::get().server(&session.url) {
            return self.server_fail(error, cx);
        }
        let Some(graph) = kastalia_domain::NodeId::parse(&id) else {
            return self.server_fail("The server sent a bad graph id.".into(), cx);
        };
        if !self.server.joining.insert(id.clone()) {
            if open {
                self.server_fail(format!("{name} is still being copied here; open it once it arrives."), cx);
            }
            return;
        }
        let local = match self.registry.free_name_in(&name, &self.library()) {
            Ok(local) => local,
            Err(error) => {
                self.server.joining.remove(&id);
                return self.join_failed(open, &name, error.to_string(), cx);
            }
        };
        let folder = self.library().join(&local);
        let (server, identity) = (session.address(), Arc::clone(&session.identity));
        // The Join's Own Failure Comes Back as a Value, So the Graph Leaves `joining` Either Way.
        let joining = async move { Ok(join_server(&server, graph, &folder, Some(identity)).await.map_err(refusal)) };
        let finish =
            move |this: &mut Self, joined: Result<kastalia_engine::sync::Joined, String>, window: &mut Window, cx: &mut Context<Self>| {
                this.server.joining.remove(&id);
                this.join_queued(window, cx);
                let joined = match joined {
                    Ok(joined) => joined,
                    Err(error) => return this.join_failed(open, &name, error, cx),
                };
                // Another Join May Have Taken the Name Meanwhile, So It Is Chosen Again.
                let local = if this.registry.get(&local).is_some() { this.registry.free_name(&name) } else { local };
                let remote = Remote {
                    url: session.url.clone(),
                    account: session.account.clone(),
                    auth: Auth::Token,
                    name: session.name.clone(),
                    graph: joined.graph.to_string(),
                };
                let registered = match this.registry.add(&local, &joined.database) {
                    Ok(_) => this.registry.set_remote(&local, Some(remote)),
                    Err(error) => Err(error),
                };
                if let Err(error) = registered {
                    return this.join_failed(open, &name, error.to_string(), cx);
                }
                this.save_registry();
                let verb = if open { "Opened" } else { "Synced" };
                let told = format!("{verb} {local} from {}.", session.server);
                if open {
                    window.close_dialog(cx);
                    return this.switch_then(&local, window, cx, move |this, opened, _, cx| {
                        if opened {
                            this.inform(told);
                            cx.notify();
                        }
                    });
                }
                this.inform(told);
                cx.notify();
            };
        self.server_call(!open, joining, window, cx, finish);
    }

    /// Shows why a server graph was not copied here: in the dialog that opens it, or in the status
    /// line for a copy in the background.
    fn join_failed(&mut self, open: bool, name: &str, error: String, cx: &mut Context<Self>) {
        if open {
            return self.server_fail(error, cx);
        }
        tracing::warn!(%error, "cannot copy a server graph here");
        self.status = Some(format!("Cannot sync {name}: {error}").into());
        cx.notify();
    }

    /// Removes a server graph from this device only: stops syncing it here and moves its local
    /// copy to the trash. The server keeps it, and Add Graph > From Server can bring it back.
    pub(crate) fn leave_server_graph(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(graph) = self.registry.get(name).cloned() else { return };
        if name.eq_ignore_ascii_case(&self.graph_name) {
            self.status = Some("Open another graph before removing this one.".into());
            return cx.notify();
        }
        for remote in graph.remotes.iter().filter(|r| r.is_server() && !r.graph.is_empty()) {
            self.registry.set_stopped(&remote.url, &remote.account, &remote.graph, true);
        }
        self.delete_graph(name, format!("Removed {name} from this device. Server copies stay available."), cx);
    }

    /// Deletes a server graph on the server, for every device, and then its copy here.
    pub(crate) fn delete_server_graph(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(graph) = self.registry.get(name).cloned() else { return };
        let Some(remote) = graph.remote().cloned().filter(|remote| remote.is_server()) else { return };
        if name.eq_ignore_ascii_case(&self.graph_name) {
            self.status = Some("Open another graph before deleting this one.".into());
            return cx.notify();
        }
        let Some(session) = self.account_session(&remote.url, &remote.account) else {
            self.status = Some(format!("This device is not connected to {}.", remote.host()).into());
            return cx.notify();
        };
        if remote.graph.is_empty() {
            self.status = Some(format!("{name} was joined before graph ids were kept; open it once from Add Graph > From Server.").into());
            return cx.notify();
        }
        let id = remote.graph.clone();
        let deleting = async move { sharing::delete_graph(&session.address(), &id).await.map_err(refusal) };
        let name = name.to_owned();
        self.server_call(true, deleting, window, cx, move |this, (), _, cx| {
            this.delete_graph(&name, format!("Deleted {name} everywhere."), cx);
        });
    }

    /// Turns copying every graph of a server account here on or off; on copies them now.
    pub(crate) fn set_sync_all(&mut self, url: &str, account: &str, sync_all: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.registry.set_sync_all(url, account, sync_all);
        self.save_registry();
        if !sync_all {
            self.server.queued.retain(|(queued, _)| queued.url != url || queued.account != account);
        } else if let Some(session) = self.account_session(url, account) {
            self.sync_account(session, window, cx);
        }
        cx.notify();
    }

    /// Forgets the graphs of an account that are not here yet, once it is logged out or gone.
    pub(crate) fn drop_account(&mut self, url: &str, account: &str) {
        self.server.queued.retain(|(queued, _)| queued.url != url || queued.account != account);
        if self.server.session.as_ref().is_some_and(|session| session.url == url && session.account == account) {
            self.server.session = None;
            self.server.graphs.clear();
        }
        self.server.error = None;
    }

    /// Runs a server call on the sync runtime and hands its result to `done` on this window. A
    /// dialog call shows its failure in the form; a `quiet` one, which no dialog waits for, logs its failure and shows it in the status line.
    pub(crate) fn server_call<T: Send + 'static>(
        &mut self, quiet: bool, call: impl Future<Output = Result<T, String>> + Send + 'static, window: &mut Window,
        cx: &mut Context<Self>, done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let running = match crate::service::runtime() {
            Ok(runtime) => runtime.spawn(call),
            Err(error) if quiet => return tracing::warn!(%error, "no sync runtime for a server call"),
            Err(error) => return self.server_fail(error.to_string(), cx),
        };
        if !quiet {
            self.server.busy = true;
            self.server.error = None;
            cx.notify();
        }
        cx.spawn_in(window, async move |this, cx| {
            let outcome = running.await.map_err(|error| error.to_string()).and_then(|outcome| outcome);
            this.update_in(cx, |this, window, cx| {
                if !quiet {
                    this.server.busy = false;
                }
                match outcome {
                    Ok(value) => done(this, value, window, cx),
                    Err(error) if quiet => {
                        tracing::warn!(%error, "a server sync failed");
                        this.status = Some(format!("Server sync: {error}").into());
                    }
                    Err(error) => this.server_fail(error, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Runs one step of a dialog on the sync runtime and hands its result to `done`, unless the dialog
    /// gave the step up meanwhile. A failure shows in the dialog, whose `Attempt` is `of`.
    pub(crate) fn attempt<T: Send + 'static>(
        &mut self, of: fn(&mut Self) -> &mut Attempt, call: impl Future<Output = kastalia_engine::Result<T>> + Send + 'static,
        window: &mut Window, cx: &mut Context<Self>, done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        cx.notify();
        let running = match crate::service::runtime() {
            Ok(runtime) => runtime.spawn(call),
            Err(error) => return of(self).error = Some(error.to_string()),
        };
        let attempt = of(self);
        attempt.give_up();
        attempt.busy = true;
        let count = attempt.count;
        cx.spawn_in(window, async move |this, cx| {
            let outcome = running.await.map_err(|error| error.to_string()).and_then(|outcome| outcome.map_err(refusal));
            this.update_in(cx, |this, window, cx| {
                let attempt = of(this);
                if attempt.count != count {
                    return;
                }
                attempt.busy = false;
                match outcome {
                    Ok(value) => done(this, value, window, cx),
                    Err(error) => attempt.error = Some(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn server_fail(&mut self, error: String, cx: &mut Context<Self>) {
        self.server.error = Some(error);
        cx.notify();
    }

    /// The name the server lists this device under.
    pub(crate) fn device_name(&self) -> String {
        std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .ok()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| format!("{}'s {}", self.display_name(), std::env::consts::OS))
    }
}

/* === Public Functions === */

/// Whether the open graph still has a server remote, which Disconnect in the Graphs view removes.
pub(crate) fn has_server_remote(this: &Outliner) -> bool {
    this.registry.get(&this.graph_name).is_some_and(|graph| graph.remotes.iter().any(Remote::is_server))
}

/// The bytes the graph whose database is `database` takes up here, attached files included.
fn kept_at(database: &Path) -> u64 {
    fn files(folder: &Path) -> u64 {
        let Ok(entries) = std::fs::read_dir(folder) else { return 0 };
        // Links Are Not Followed: What They Point To Is Not the Graph's.
        let size = |entry: std::fs::DirEntry| match entry.metadata() {
            Ok(meta) if meta.is_dir() => files(&entry.path()),
            Ok(meta) => meta.len(),
            Err(_) => 0,
        };
        entries.flatten().map(size).sum()
    }
    std::fs::metadata(database).map_or(0, |meta| meta.len()) + files(&kastalia_runtime::files_folder(database))
}

/// Why a server call failed, in the words that say what to do.
pub(crate) fn refusal(error: kastalia_engine::Error) -> String {
    match error {
        kastalia_engine::Error::SignIn => SIGNED_OUT.to_owned(),
        error => kastalia_engine::sync::reason(error),
    }
}
