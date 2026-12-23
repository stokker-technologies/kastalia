/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Servers and their graphs, kept apart. Add Server signs this device in to a kastalia-server with a
// one-time code, a share link, or another signed-in device's approval; Settings > Server lists the
// servers and signs out of them. Add Graph > From Server then copies one of a server's graphs here,
// and Publish to Server moves a local graph onto one. Each synced graph is a replica in the library
// that follows its server; its device token goes to the system keychain under the graph's remote.

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::Future;
use std::time::Duration;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kastalia_engine::sync::sealed::{self, open_sign_in, seal_for_sign_in, sign_in_request};
use kastalia_engine::sync::{Identity, ServerAddress, follow_state, join_server_with_keys};
use kastalia_protocol::server::v1::{self as pb, account_service_client::AccountServiceClient};
use kastalia_registry::{Auth, Remote, Saved, Secrets, Server, identity_key};
use kastalia_server::LibraryGraph;
use kastalia_transport::web::{TUNNEL, Transport, server_transport};
use std::sync::Arc;

// Local Imports
use crate::app::Outliner;
use crate::components::{LIST_ROW, ListRow, LongList, h_stack, label, matches_words, v_stack};
use crate::theme::{mono_family, ui};

/* === Constants === */

/// How a share link starts.
const SHARE_LINK: &str = "kastalia://connect/";

/// How many server graphs are copied here at once.
const JOINS: usize = 4;

/// What the app's own server is called wherever servers are listed.
pub(crate) const THIS_DEVICE: &str = "This Device";

/* === Structs === */

/// The Add Server form, and the server account Add Graph lists.
pub(crate) struct ServerForm {
    pub(crate) url: Entity<InputState>,
    pub(crate) code: Entity<InputState>,
    pub(crate) approve: Entity<InputState>,
    /// Filters the account's graphs, which can number in the hundreds.
    pub(crate) filter: Entity<InputState>,
    pub(crate) session: Option<ServerSession>,
    pub(crate) graphs: Vec<pb::Graph>,
    pub(crate) busy: bool,

    /// A code this device shows while it waits for approval, or one it minted for another device.
    pub(crate) shown: Option<(String, String)>,
    pub(crate) error: Option<String>,

    /// The server account Publish to Server uploads to, by url and account id.
    pub(crate) publish_to: Option<(String, String)>,

    /// Bumped by each sign-in attempt and sign-out, so the answer to an abandoned sign-in is dropped.
    waiting: u64,

    /// The ids of the server graphs being copied here, so a graph is joined once at a time.
    joining: BTreeSet<String>,

    /// Server graphs waiting to be copied here, at most `JOINS` at a time: an account can hold
    /// hundreds.
    queued: VecDeque<(ServerSession, pb::Graph)>,

    /// Graph keys share links carried, by graph id, until the graph is copied here.
    link_keys: BTreeMap<String, Vec<kastalia_crypto::GraphKey>>,
}

/// A signed-in device on a server.
#[derive(Clone, Debug)]
pub(crate) struct ServerSession {
    pub(crate) url: String,
    pub(crate) token: String,
    pub(crate) account: String,
    pub(crate) name: String,
    pub(crate) server: String,
}

/* === Implementations === */

impl ServerForm {
    pub(crate) fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            url: cx.new(|cx| InputState::new(window, cx).placeholder("sync.example.com")),
            code: cx.new(|cx| InputState::new(window, cx).placeholder("Code or share link")),
            approve: cx.new(|cx| InputState::new(window, cx).placeholder("Device code")),
            filter: cx.new(|cx| InputState::new(window, cx).placeholder("Filter graphs by name")),
            session: None,
            graphs: Vec::new(),
            busy: false,
            shown: None,
            error: None,
            publish_to: None,
            waiting: 0,
            joining: BTreeSet::new(),
            queued: VecDeque::new(),
            link_keys: BTreeMap::new(),
        }
    }
}

impl Outliner {
    /// The Add Server form: the server's address and a code, or approval from another device.
    pub(crate) fn render_sign_in(&self, outliner: WeakEntity<Self>, cx: &App) -> Div {
        let palette = self.palette;
        let form = &self.server;
        let field = |text: &'static str| div().pt_1().child(label(text, &palette));
        let note = |text: String| div().text_size(ui(12.)).text_color(palette.faint).child(text);
        let shown = form.shown.clone().map(|(text, code)| {
            v_stack()
                .gap_1()
                .child(div().text_size(ui(13.)).child(text))
                .child(div().font_family(mono_family()).text_size(ui(20.)).child(code))
        });
        let typed = normalize_url(&form.url.read(cx).value());
        let pack = crate::pack::Pack::get(cx);
        let (presets, radius) = (pack.servers().to_vec(), px(pack.radii().lg));
        let suggested = (!presets.is_empty()).then(|| {
            v_stack().gap_1().child(field("Suggested Servers")).children(presets.into_iter().enumerate().map(|(row, preset)| {
                let chosen = !typed.is_empty() && normalize_url(&preset.url) == typed;
                let outliner = outliner.clone();
                let url = preset.url.clone();
                v_stack()
                    .id(("server-preset", row))
                    .px_2()
                    .py_1()
                    .rounded(radius)
                    .border_1()
                    .border_color(if chosen { palette.accent } else { palette.rule })
                    .cursor_pointer()
                    .hover(|row| row.bg(palette.plate.opacity(0.6)))
                    .child(
                        h_stack()
                            .gap_2()
                            .child(div().child(preset.name.clone()))
                            .child(div().font_family(mono_family()).text_size(ui(12.)).text_color(palette.faint).child(preset.url.clone())),
                    )
                    .when_some(preset.description.clone(), |row, description| {
                        row.child(div().text_size(ui(12.)).text_color(palette.muted).child(description))
                    })
                    .on_click(move |_, window, cx| {
                        outliner.update(cx, |this, cx| this.use_server_preset(&url, window, cx)).ok();
                    })
            }))
        });
        v_stack()
            .gap_1()
            .text_size(ui(14.))
            .children(suggested)
            .child(field("Server Address"))
            .child(Input::new(&form.url).small())
            .child(note(address_hint(&form.url.read(cx).value())))
            .child(field("Code"))
            .child(Input::new(&form.code).small())
            .child(note(
                "A share link someone sent you, a setup code from the server's logs, an invite from its operator, or a pairing code from another of your devices."
                    .into(),
            ))
            .child({
                // Sign In Itself Is the Dialog's Confirm Button; This Is the Way Without a Code.
                let outliner = outliner.clone();
                div()
                    .id("server-approve-elsewhere")
                    .pt_1()
                    .text_size(ui(13.))
                    .text_color(palette.link)
                    .cursor_pointer()
                    .child("No code? Approve this device from one that is signed in.")
                    .on_click(move |_, window, cx| {
                        outliner.update(cx, |this, cx| this.server_sign_in_elsewhere(window, cx)).ok();
                    })
            })
            .when_some(shown, |form, shown| form.child(div().pt_2().child(shown)))
            .when_some(form.error.clone(), |form, error| form.child(div().pt_1().text_size(ui(13.)).text_color(palette.danger).child(error)))
    }

    /// Opens Add Server, which signs this device in to a server. Signing in adds no graph: graphs
    /// come here from Add Graph, or by Publish to Server.
    pub(crate) fn open_add_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.server.waiting += 1;
        self.server.busy = false;
        self.server.error = None;
        self.server.shown = None;
        self.server.code.update(cx, |input, cx| input.set_value("", window, cx));
        // The Organization Pack Can Name the Server Its People Use, So They Only Need a Code.
        if self.server.url.read(cx).value().trim().is_empty()
            && let Some(preset) = crate::pack::Pack::get(cx).default_server()
        {
            let url = preset.url.clone();
            self.server.url.update(cx, |input, cx| input.set_value(url, window, cx));
        }
        let outliner = cx.entity().downgrade();
        let (body, confirm) = (outliner.clone(), outliner.clone());
        crate::dialog::Form::new("Add Server", move |window, cx| {
            outliner.update(cx, |this, cx| this.server_sign_in(window, cx)).ok();
        })
        .body(move |_, cx| {
            body.upgrade()
                .map_or_else(|| div().into_any_element(), |this| this.read(cx).render_sign_in(this.downgrade(), cx).into_any_element())
        })
        .confirm(move |cx| {
            let this = confirm.upgrade()?;
            Some(crate::dialog::Confirm::primary("Sign In").enabled(!this.read(cx).server.busy))
        })
        .keep_open()
        .open(window, cx);
        self.server.url.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Fills Add Server's address with a server the organization pack suggests.
    pub(crate) fn use_server_preset(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.server.error = None;
        let url = url.to_owned();
        self.server.url.update(cx, |input, cx| input.set_value(url, window, cx));
        self.server.code.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// The app's own server as a session, so it is called like any other: signed in as the person
    /// whose device this is. `None` when the app runs without a server.
    pub(crate) fn this_device(&self) -> Option<ServerSession> {
        let embedded = crate::service::embedded_shown(&self.data_dir, &self.library())?;
        let owner = match embedded.server.local_owner(&self.display_name()) {
            Ok(owner) => owner,
            Err(error) => {
                tracing::warn!(%error, "cannot sign in to this device's server");
                return None;
            }
        };
        // The List as It Is Now, for the Calls This Session Is For.
        let graphs = self.registry.graphs.iter();
        embedded.server.set_library(
            graphs
                .map(|graph| LibraryGraph {
                    name: graph.name.clone(),
                    database: graph.path.clone(),
                })
                .collect(),
        );
        Some(ServerSession {
            url: embedded.url.clone(),
            token: embedded.token.clone(),
            account: owner.id,
            name: owner.name,
            server: THIS_DEVICE.to_owned(),
        })
    }

    /// The server account signed in on this device as a session, with its token from the keychain.
    pub(crate) fn account_session(&self, url: &str, account: &str) -> Option<ServerSession> {
        let server = self.registry.server(url, account)?;
        Some(ServerSession {
            url: server.url.clone(),
            token: self.secrets.get(&server.secret_key())?,
            account: server.account.clone(),
            name: server.name.clone(),
            server: server.label().to_owned(),
        })
    }

    /// This device's keys for `account` on `url`, as the server confirms them. The account's first
    /// device makes them here and keeps them in the keychain; any later one gets them by being
    /// approved or unlocked.
    pub(crate) fn account_identity(
        &self, url: &str, account: &str, token: &str,
    ) -> impl Future<Output = kastalia_engine::Result<Arc<Identity>>> + Send + use<> {
        let server = ServerAddress {
            url: url.to_owned(),
            token: token.to_owned(),
        };
        let held = self.stored_identity(url, account);
        let (secrets, key) = (Arc::clone(&self.secrets), identity_key(url, account));
        async move {
            let keep = |identity: &Identity| keep_identity(secrets.as_ref(), &key, identity).map_err(kastalia_engine::Error::Sync);
            sealed::account_identity(&server, held, keep).await
        }
    }

    /// The keys this device holds for `account` on `url`.
    pub(crate) fn stored_identity(&self, url: &str, account: &str) -> Option<Arc<Identity>> {
        let stored = self.secrets.get(&identity_key(url, account))?;
        Identity::from_text(&stored).ok().map(Arc::new)
    }

    /// Keeps `identity` as this device's keys for `account` on `url`.
    pub(crate) fn store_identity(&self, url: &str, account: &str, identity: &Identity) -> Result<(), String> {
        keep_identity(self.secrets.as_ref(), &identity_key(url, account), identity)
    }

    /// Why the last server call failed, with the way to Settings > Security when it is that this
    /// device is still locked.
    pub(crate) fn render_server_error(&self, outliner: WeakEntity<Self>) -> Option<Div> {
        let error = self.server.error.clone()?;
        let unlock = (error == sealed::LOCKED).then(|| {
            Button::new("server-unlock").label("Unlock This Device…").small().outline().on_click(move |_, window, cx| {
                window.close_dialog(cx);
                crate::settings_dialog::open_security(window, cx, outliner.clone());
            })
        });
        Some(
            v_stack()
                .gap_2()
                .child(div().text_size(ui(13.)).text_color(self.palette.danger).child(error))
                .children(unlock.map(|unlock| h_stack().child(unlock))),
        )
    }

    /// Makes `url` and `account` the server Add Graph lists, and lists its graphs.
    pub(crate) fn choose_account(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.server.error = None;
        self.server.shown = None;
        self.server.graphs.clear();
        self.server.session = self.account_session(url, account);
        if self.server.session.is_none() && self.registry.server(url, account).is_some() {
            self.server.error = Some("This device lost its sign-in to this server; add the server again.".into());
        }
        if let Some(session) = self.server.session.clone() {
            self.list_account(session, window, cx);
        }
        cx.notify();
    }

    /// Lists a server account's graphs for Add Graph, without copying any here.
    fn list_account(&mut self, session: ServerSession, window: &mut Window, cx: &mut Context<Self>) {
        let listed = session.clone();
        let listing = async move {
            let mut client = accounts(&listed.url, &listed.token)?;
            all_graphs(&mut client).await
        };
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
        let button = |id: &'static str, text: &'static str, primary: bool, run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let outliner = outliner.clone();
            let button = Button::new(id).label(text).small().disabled(form.busy);
            let button = if primary { button.primary() } else { button.outline() };
            button.on_click(move |_, window, cx| {
                outliner.update(cx, |this, cx| run(this, window, cx)).ok();
            })
        };
        let add_server = {
            let outliner = outliner.clone();
            Button::new("server-add").label("Add Server…").small().outline().on_click(move |_, window, cx| {
                window.close_dialog(cx);
                outliner.update(cx, |this, cx| this.open_add_server(window, cx)).ok();
            })
        };
        if self.registry.servers.is_empty() {
            return v_stack()
                .gap_2()
                .text_size(ui(14.))
                .child(div().child("Sign in to a server first. Servers you add are listed in Settings > Server."))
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
                    .child(note(format!("Signed in to {} as {}. Sync Here copies a graph to this device.", session.server, session.name)))
                    .child(field("Graphs on the Server"))
                    .when(form.graphs.len() > crate::graphs::FILTER_FROM, |list| list.child(Input::new(&form.filter).small()))
                    .child(rows)
                    .child(field("New Graph"))
                    .child(h_stack().gap_2().child(div().flex_1().child(Input::new(&self.add_name).small())).child(button(
                        "server-create",
                        "Create on Server",
                        true,
                        Self::server_create_graph,
                    )))
            }
        };
        v_stack()
            .gap_2()
            .text_size(ui(14.))
            .child(h_stack().gap_2().child(div().flex_1().child(label("Server", &palette))).child(picker).child(add_server))
            .child(body)
            .children(self.render_server_error(outliner))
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
            .map_or_else(|| "Choose a Server".to_owned(), &name);
        let choices: Vec<(String, bool, String, String)> = self
            .registry
            .servers
            .iter()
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
    fn shown_server_graphs(&self, cx: &App) -> Vec<pb::Graph> {
        let filter = self.server.filter.read(cx).value();
        self.server.graphs.iter().filter(|graph| matches_words(&filter, &[&graph.name])).cloned().collect()
    }

    /// A row of the account's graph list: its name, whether it is here, and Open or Sync Here.
    fn render_server_graph(&self, row: usize, graph: &pb::Graph, outliner: WeakEntity<Self>) -> AnyElement {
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

    /// Signs in with the typed code, or with a share link pasted in either field. A device signed
    /// in to that server already redeems a share code into its own account.
    pub(crate) fn server_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (typed_url, typed_code) = (self.server.url.read(cx).value().to_string(), self.server.code.read(cx).value().to_string());
        let (url, code, secret) = match parse_share_link(&typed_url).or_else(|| parse_share_link(&typed_code)) {
            Some(link) => (link.url, link.code, link.secret),
            None => (normalize_url(&typed_url), typed_code.trim().to_owned(), None),
        };
        if url.is_empty() || code.is_empty() {
            return self.server_fail("Enter the server's address and a code.".into(), cx);
        }
        if let Err(error) = crate::policy::get().server(&url) {
            return self.server_fail(error, cx);
        }
        let shared_link = parse_share_link(&typed_url).is_some() || parse_share_link(&typed_code).is_some();
        let known = self.registry.servers.iter().find(|server| server.url == url).cloned();
        let token = known.as_ref().and_then(|server| self.secrets.get(&server.secret_key())).unwrap_or_default();
        let (device_name, name) = (self.device_name(), self.display_name());
        let signing_in = async move {
            let mut client = accounts(&url, &token)?;
            let info = client.get_server_info(pb::GetServerInfoRequest {}).await.map_err(status)?.into_inner();
            // A Share Link Brings Its Graph: the One the Account Did Not Have Before.
            let before: BTreeSet<String> = match (shared_link, token.is_empty()) {
                (true, false) => all_graphs(&mut client).await?.into_iter().map(|graph| graph.id).collect(),
                _ => BTreeSet::new(),
            };
            let request = pb::RedeemCodeRequest { code, device_name, name };
            let redeemed = client.redeem_code(request).await.map_err(status)?.into_inner();
            // The Keys the Link Carries Open Under the Secret After `#`, Which the Server Never Saw.
            let link_keys = match (&secret, kastalia_domain::NodeId::parse(&redeemed.graph)) {
                (Some(secret), Some(graph)) if !redeemed.sealed_keys.is_empty() => {
                    let keys = kastalia_engine::sync::sealed::open_link_keys(secret, graph, &redeemed.sealed_keys)
                        .map_err(|_| "The link's encryption key does not match; ask for a new link.".to_owned())?;
                    Some((redeemed.graph.clone(), keys))
                }
                _ => None,
            };
            let session = match redeemed.signed_in {
                Some(signed_in) => session(url, info.name, signed_in)?,
                // Signed In Already: the Code Joined This Account.
                None => {
                    let known = known.ok_or("The server signed nobody in.")?;
                    ServerSession {
                        url,
                        token,
                        account: known.account,
                        name: known.name,
                        server: info.name,
                    }
                }
            };
            let shared = match shared_link {
                true => {
                    let mut client = accounts(&session.url, &session.token)?;
                    all_graphs(&mut client).await?.into_iter().filter(|graph| !before.contains(&graph.id)).collect()
                }
                false => Vec::new(),
            };
            Ok((session, shared, link_keys))
        };
        let waiting = self.server.waiting;
        self.server_call(false, signing_in, window, cx, move |this, (session, shared, link_keys), window, cx| {
            // Signed Out or Started Another Sign-In Meanwhile.
            if this.server.waiting != waiting {
                return;
            }
            this.server.link_keys.extend(link_keys);
            this.server.code.update(cx, |input, cx| input.set_value("", window, cx));
            this.server_signed_in(session.clone(), window, cx);
            let mut shared = shared.into_iter();
            if let Some(first) = shared.next() {
                this.server_open_graph(first.id, first.name, window, cx);
            }
            this.server.queued.extend(shared.map(|graph| (session.clone(), graph)));
            this.join_queued(window, cx);
        });
    }

    /// Asks the server for a code to show, which a signed-in device approves, and waits for it.
    fn server_sign_in_elsewhere(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.server.busy {
            return;
        }
        let url = normalize_url(&self.server.url.read(cx).value());
        if url.is_empty() {
            return self.server_fail("Enter the server's address.".into(), cx);
        }
        if let Err(error) = crate::policy::get().server(&url) {
            return self.server_fail(error, cx);
        }
        self.server.waiting += 1;
        let waiting = self.server.waiting;
        let device_name = self.device_name();
        let (request_secret, request_key) = match sign_in_request() {
            Ok(pair) => pair,
            Err(error) => return self.server_fail(format!("Cannot make a sign-in key: {error}"), cx),
        };
        let request_secret = *request_secret;
        let begin = {
            let url = url.clone();
            async move {
                let mut client = accounts(&url, "")?;
                let info = client.get_server_info(pb::GetServerInfoRequest {}).await.map_err(status)?.into_inner();
                let request = pb::BeginSignInRequest {
                    device_name,
                    request_key: request_key.to_vec(),
                };
                let begun = client.begin_sign_in(request).await.map_err(status)?.into_inner();
                Ok((info.name, begun))
            }
        };
        self.server_call(false, begin, window, cx, move |this, (server, begun), window, cx| {
            if this.server.waiting != waiting {
                return;
            }
            this.server.shown = Some((
                format!("On a device already signed in to {server}, open Settings > Server and approve this code under Approve a Device:"),
                begun.user_code.clone(),
            ));
            this.server_poll(url, server, begun, request_secret, waiting, window, cx);
        });
    }

    /// Waits for another device to approve this one. The approval carries the account key, sealed
    /// to `request_secret`'s public half, which this device keeps with a device key of its own.
    #[allow(clippy::too_many_arguments)]
    fn server_poll(
        &mut self, url: String, server: String, begun: pb::BeginSignInResponse, request_secret: [u8; 32], waiting: u64,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        let Ok(runtime) = crate::service::runtime() else { return };
        let interval = Duration::from_secs(u64::from(begun.interval.max(1)));
        let polling = runtime.spawn(async move {
            let mut client = accounts(&url, "")?;
            loop {
                tokio::time::sleep(interval).await;
                let answer = client
                    .complete_sign_in(pb::CompleteSignInRequest { request: begun.request.clone() })
                    .await
                    .map_err(status)?
                    .into_inner();
                match pb::SignInState::try_from(answer.state).unwrap_or_default() {
                    pb::SignInState::Pending => {}
                    pb::SignInState::Approved => {
                        let identity = match answer.sealed_account_key.is_empty() {
                            true => None,
                            false => Some(open_sign_in(&request_secret, &answer.sealed_account_key).map_err(|error| error.to_string())?),
                        };
                        return Ok((session(url, server, answer.signed_in.ok_or("The server signed nobody in.")?)?, identity));
                    }
                    pb::SignInState::Denied => return Err("The other device declined.".to_owned()),
                    _ => return Err("The code expired; try again.".to_owned()),
                }
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = polling.await.map_err(|error| error.to_string()).and_then(|outcome| outcome);
            this.update_in(cx, |this, window, cx| {
                if this.server.waiting != waiting {
                    return;
                }
                this.server.shown = None;
                match outcome {
                    Ok((session, identity)) => {
                        if let Some(identity) = identity
                            && let Err(error) = this.store_identity(&session.url, &session.account, &identity)
                        {
                            return this.server_fail(error, cx);
                        }
                        this.server_signed_in(session, window, cx);
                    }
                    Err(error) => this.server_fail(error, cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn server_signed_in(&mut self, session: ServerSession, window: &mut Window, cx: &mut Context<Self>) {
        // Graphs opened before remotes kept the account's name learn it now.
        let mut named = false;
        for remote in self.registry.graphs.iter_mut().flat_map(|graph| graph.remotes.iter_mut()) {
            if remote.auth == Auth::Token && remote.url == session.url && remote.account == session.account && remote.name != session.name {
                remote.name.clone_from(&session.name);
                named = true;
            }
        }
        if named {
            self.save_registry();
        }
        // The Account Is Remembered, So Its Graphs Keep Arriving on Later Starts Without Signing In Again.
        let server = Server {
            url: session.url.clone(),
            account: session.account.clone(),
            name: session.name.clone(),
            title: session.server.clone(),
            sync_all: false,
            stopped: Vec::new(),
        };
        if let Err(error) = self.secrets.set(&server.secret_key(), &session.token) {
            tracing::warn!(%error, "cannot keep a server account's token");
        }
        self.registry.sign_in(server);
        for graph in &self.registry.graphs {
            for remote in &graph.remotes {
                if remote.url == session.url && remote.account == session.account && remote.is_server() {
                    let _ = self.secrets.set(&remote.secret_key(&graph.name), &session.token);
                }
            }
        }
        if has_server_remote(self) {
            self.connect_peers(window, cx);
        }
        self.save_registry();
        self.server.session = Some(session.clone());
        self.server.shown = None;
        self.server.error = None;
        self.server_settings.chosen = Some(crate::server_settings::Shown::Account(session.url.clone(), session.account.clone()));
        window.close_dialog(cx);
        self.inform(format!("Signed in to {} as {}. Add its graphs from Add Graph > From Server.", session.server, session.name));
        self.sync_account(session, window, cx);
    }

    /// Signs in again, from the keychain, to every server account this device remembers, and syncs
    /// their graphs here. Runs on start.
    pub(crate) fn sync_servers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let servers = self.registry.servers.clone();
        for server in servers {
            if crate::policy::get().server(&server.url).is_err() {
                continue;
            }
            let Some(token) = self.secrets.get(&server.secret_key()) else { continue };
            let session = ServerSession {
                url: server.url.clone(),
                token,
                account: server.account.clone(),
                name: server.name.clone(),
                server: server.label().to_owned(),
            };
            self.sync_account(session, window, cx);
        }
    }

    /// Lists the account's graphs and, when the account syncs all its graphs here, copies each one
    /// this device lacks into the library, except the graphs stopped here.
    pub(crate) fn sync_account(&mut self, session: ServerSession, window: &mut Window, cx: &mut Context<Self>) {
        let listed = session.clone();
        let listing = async move {
            let mut client = accounts(&listed.url, &listed.token)?;
            all_graphs(&mut client).await
        };
        self.server_call(true, listing, window, cx, move |this, graphs, window, cx| {
            // Signed Out Meanwhile: the Account's Graphs No Longer Come Here.
            if this.registry.server(&session.url, &session.account).is_none() {
                return;
            }
            if this.server.session.as_ref().is_some_and(|shown| shown.url == session.url && shown.account == session.account) {
                this.server.graphs.clone_from(&graphs);
            }
            let Some(server) = this.registry.server(&session.url, &session.account) else { return };
            if !server.sync_all {
                return cx.notify();
            }
            let stopped = server.stopped.clone();
            let missing: Vec<pb::Graph> = graphs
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

    fn server_create_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.server.session.clone() else { return };
        let name = self.add_name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return self.server_fail("Name the new graph.".into(), cx);
        }
        let identity = self.account_identity(&session.url, &session.account, &session.token);
        let creating = async move {
            // Checked First, So a Device That Is Still Locked Leaves No Empty Graph Behind.
            identity.await.map_err(refusal)?;
            let mut client = accounts(&session.url, &session.token)?;
            let request = pb::CreateGraphRequest { name, id: String::new() };
            client.create_graph(request).await.map_err(status)?.into_inner().graph.ok_or_else(|| "The server made no graph.".to_owned())
        };
        self.server_call(false, creating, window, cx, |this, graph, window, cx| {
            this.add_name.update(cx, |input, cx| input.set_value("", window, cx));
            this.server.graphs.push(graph.clone());
            this.server_open_graph(graph.id, graph.name, window, cx);
        });
    }

    /// Opens a server graph: its copy on this device, or a new copy, which also resumes syncing it
    /// here if it had been stopped.
    fn server_open_graph(&mut self, id: String, name: String, window: &mut Window, cx: &mut Context<Self>) {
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
        let server = ServerAddress {
            url: session.url.clone(),
            token: session.token.clone(),
        };
        let held = self.stored_identity(&session.url, &session.account);
        let first = self.account_identity(&session.url, &session.account, &session.token);
        let keys = self.server.link_keys.get(&id).cloned().unwrap_or_default();
        // The Join's Own Failure Comes Back as a Value, So the Graph Leaves `joining` Either Way.
        let joining = async move {
            let joined = async {
                let identity = match held {
                    Some(identity) => Some(identity),
                    // Someone's Own Device Shares Its Graphs Without an Account Key.
                    None if follow_state(&server, graph).await?.sealed => Some(first.await?),
                    None => None,
                };
                join_server_with_keys(&server, graph, &folder, identity, keys).await
            };
            Ok(joined.await.map_err(refusal))
        };
        let finish =
            move |this: &mut Self, joined: Result<kastalia_engine::sync::Joined, String>, window: &mut Window, cx: &mut Context<Self>| {
                this.server.joining.remove(&id);
                this.join_queued(window, cx);
                let joined = match joined {
                    Ok(joined) => joined,
                    Err(error) => return this.join_failed(open, &name, error, cx),
                };
                // Only Now, Since a Link's Keys Come Just Once and a Failed Copy Can Be Tried Again.
                this.server.link_keys.remove(&id);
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
                    Ok(_) => this.registry.set_remote(&local, Some(remote.clone())),
                    Err(error) => Err(error),
                };
                if let Err(error) = registered {
                    return this.join_failed(open, &name, error.to_string(), cx);
                }
                let saved = this.secrets.set(&remote.secret_key(&local), &session.token);
                this.save_registry();
                let verb = if open { "Opened" } else { "Synced" };
                if open {
                    window.close_dialog(cx);
                    this.switch_graph(&local, window, cx);
                }
                match saved {
                    Ok(Saved::Keychain) => this.inform(format!("{verb} {} from {}.", joined.graph_name, session.server)),
                    Ok(Saved::Session) => this.inform(format!(
                        "{verb} {}. No keychain is available, so you sign in again after {} quits.",
                        joined.graph_name,
                        crate::pack::label()
                    )),
                    Err(error) => {
                        tracing::warn!(%error, "a synced graph's sign-in was not saved");
                        this.status = Some(format!("{verb} {}, but its sign-in was not saved: {error}", joined.graph_name).into());
                    }
                }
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
        let Some(token) = self.secrets.get(&remote.secret_key(&graph.name)) else {
            self.status = Some(format!("Not signed in to {}; use File > Add Server… first.", remote.host()).into());
            return cx.notify();
        };
        if remote.graph.is_empty() {
            self.status = Some(format!("{name} was joined before graph ids were kept; open it once from Add Graph > From Server.").into());
            return cx.notify();
        }
        let id = remote.graph.clone();
        let deleting = async move {
            let mut client = accounts(&remote.url, &token)?;
            client.delete_graph(pb::DeleteGraphRequest { id }).await.map_err(status)?;
            Ok(())
        };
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

    /// Approves the sign-in of another device that shows the typed code, for the account `url` and
    /// `account`.
    pub(crate) fn server_approve_device(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.account_session(url, account) else { return };
        let user_code = self.server.approve.read(cx).value().trim().to_owned();
        if user_code.is_empty() {
            return self.server_fail("Enter the code the other device shows.".into(), cx);
        }
        let identity = self.account_identity(url, account, &session.token);
        let approving = async move {
            let identity = identity.await.map_err(refusal)?;
            let mut client = accounts(&session.url, &session.token)?;
            // The Approval Hands the New Device This Account's Key, Sealed So Only It Opens It.
            let waiting = client.get_sign_in(pb::GetSignInRequest { user_code: user_code.clone() }).await.map_err(status)?.into_inner();
            let sealed_account_key = match waiting.request_key.is_empty() {
                true => Vec::new(),
                false => seal_for_sign_in(&identity, &waiting.request_key).map_err(|error| error.to_string())?,
            };
            let request = pb::ApproveSignInRequest {
                user_code,
                approve: true,
                sealed_account_key,
            };
            Ok(client.approve_sign_in(request).await.map_err(status)?.into_inner().device_name)
        };
        self.server_call(false, approving, window, cx, |this, device, window, cx| {
            this.server.approve.update(cx, |input, cx| input.set_value("", window, cx));
            this.inform(format!("Signed in {device}."));
            cx.notify();
        });
    }

    /// Asks the account `url` and `account` for a code another device signs in with.
    pub(crate) fn server_pairing_code(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.account_session(url, account) else { return };
        let minting = async move {
            let mut client = accounts(&session.url, &session.token)?;
            client
                .create_pairing_code(pb::CreatePairingCodeRequest {})
                .await
                .map_err(status)?
                .into_inner()
                .code
                .ok_or_else(|| "No code.".to_owned())
        };
        self.server_call(false, minting, window, cx, |this, code, _, cx| {
            this.server.shown = Some(("Type this code on the other device within 10 minutes:".into(), code.code));
            cx.notify();
        });
    }

    /// Signs this device out of the account: no more of its graphs arrive here. Graphs already
    /// here stay and keep their own sign-ins until removed.
    pub(crate) fn server_forget(&mut self, url: &str, account: &str, cx: &mut Context<Self>) {
        if self.server.session.as_ref().is_some_and(|session| session.url == url && session.account == account) {
            self.server.session = None;
        }
        if let Some(server) = self.registry.sign_out(url, account) {
            // Graphs Not Yet Copied Here No Longer Come.
            self.server.queued.retain(|(queued, _)| queued.url != url || queued.account != account);
            if let Err(error) = self.secrets.delete(&server.secret_key()) {
                tracing::warn!(%error, "cannot delete a server account's token");
            }
            self.save_registry();
        }
        self.server.graphs.clear();
        self.server.shown = None;
        self.server.error = None;
        self.server.waiting += 1;
        self.server_settings.chosen = None;
        self.inform("Signed out. Graphs already on this device stay.");
        cx.notify();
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

    fn server_fail(&mut self, error: String, cx: &mut Context<Self>) {
        self.server.error = Some(error);
        cx.notify();
    }

    /// The name the server lists this device under.
    fn device_name(&self) -> String {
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

/// The device token for the open graph's server, from the keychain.
pub(crate) fn server_token(this: &Outliner, remote: &Remote) -> Option<(String, String)> {
    crate::policy::get().server(&remote.url).ok()?;
    let graph = this.registry.get(&this.graph_name)?;
    if !remote.is_server() {
        return None;
    }
    if let Some(session) = this.account_session(&remote.url, &remote.account) {
        return Some((session.url, session.token));
    }
    Some((remote.url.clone(), this.secrets.get(&remote.secret_key(&graph.name))?))
}

/// A typed address as a URL: `https://` unless it names this machine, which gets `http://`. An
/// iroh tunnel address stays as it is.
pub(crate) fn normalize_url(typed: &str) -> String {
    let typed = typed.trim().trim_end_matches('/');
    if typed.is_empty() || typed.contains("://") || typed.starts_with(TUNNEL) {
        return typed.to_owned();
    }
    let local = ["localhost", "127.0.0.1", "[::1]", "host.docker.internal"]
        .iter()
        .any(|host| typed == *host || typed.starts_with(&format!("{host}:")));
    format!("{}://{typed}", if local { "http" } else { "https" })
}

/// What a share link carries.
#[derive(Debug)]
pub(crate) struct ShareLink {
    pub(crate) url: String,
    pub(crate) code: String,

    /// The secret the graph's keys are sealed under, after `#`; never sent to the server.
    pub(crate) secret: Option<kastalia_crypto::Key>,
}

/// A link that shares a graph: its code and the server that has it, as
/// `kastalia://connect/<code>/<server address>`, then `#<secret>` when it carries the graph's
/// encryption keys.
pub(crate) fn share_link(url: &str, code: &str, secret: Option<&kastalia_crypto::Key>) -> String {
    match secret {
        Some(secret) => format!("{SHARE_LINK}{code}/{url}#{}", hex(secret.as_bytes())),
        None => format!("{SHARE_LINK}{code}/{url}"),
    }
}

/// What a share link carries, when `text` is one.
pub(crate) fn parse_share_link(text: &str) -> Option<ShareLink> {
    let (code, rest) = text.trim().strip_prefix(SHARE_LINK)?.split_once('/')?;
    let (url, secret) = match rest.rsplit_once('#') {
        Some((url, secret)) => (url, Some(unhex(secret).and_then(|bytes| kastalia_crypto::Key::from_slice(&bytes).ok())?)),
        None => (rest, None),
    };
    let url = normalize_url(url);
    (!code.trim().is_empty() && !url.is_empty()).then(|| ShareLink {
        url,
        code: code.trim().to_owned(),
        secret,
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    text.len().is_multiple_of(2).then_some(())?;
    (0..text.len()).step_by(2).map(|at| text.get(at..at + 2).and_then(|pair| u8::from_str_radix(pair, 16).ok())).collect()
}

/* === Private Functions === */

/// Says what a typed server address connects to, so nobody has to guess whether to type the
/// protocol: it is optional, and HTTPS is the default.
fn address_hint(typed: &str) -> String {
    let url = normalize_url(typed);
    if url.is_empty() {
        "A host name, with a port if it needs one. HTTPS unless you type http://; this machine uses HTTP.".to_owned()
    } else {
        format!("Connects to {url}")
    }
}

/// A client for the account service at `url`. The organization's policy decides which servers may
/// be used; this device's own is always one of them.
pub(crate) fn accounts(url: &str, token: &str) -> Result<AccountServiceClient<Transport>, String> {
    if !crate::service::is_this_device(url) {
        crate::policy::get().server(url)?;
    }
    let (transport, origin) = server_transport(&ServerAddress {
        url: url.to_owned(),
        token: token.to_owned(),
    })
    .map_err(|error| error.to_string())?;
    Ok(AccountServiceClient::with_origin(transport, origin))
}

fn keep_identity(secrets: &dyn Secrets, key: &str, identity: &Identity) -> Result<(), String> {
    secrets.set(key, &identity.to_text()).map(drop).map_err(|error| format!("Cannot keep the encryption key: {error}"))
}

fn session(url: String, server: String, signed_in: pb::SignedIn) -> Result<ServerSession, String> {
    let account = signed_in.account.ok_or("The server named no account.")?;
    Ok(ServerSession {
        url,
        token: signed_in.token,
        account: account.id,
        name: account.name,
        server,
    })
}

/// Every graph of the signed-in account.
pub(crate) async fn all_graphs(client: &mut AccountServiceClient<Transport>) -> Result<Vec<pb::Graph>, String> {
    kastalia_engine::sync::all_graphs(client).await.map_err(status)
}

/// The graphs on the server, among those this account is on, that `account` holds keys for.
pub(crate) async fn graphs_with(client: &mut AccountServiceClient<Transport>, account: &str) -> Result<Vec<String>, String> {
    let mut with = Vec::new();
    for graph in all_graphs(client).await? {
        let members = client.get_member_keys(pb::GetMemberKeysRequest { graph: graph.id.clone() }).await;
        // A graph whose members this account may not list is one it cannot move to a new key either.
        let Ok(members) = members else { continue };
        if members.into_inner().members.iter().any(|member| member.account == account) {
            with.push(graph.id);
        }
    }
    Ok(with)
}

/// Moves each of `graphs` to a new key after someone left them, so what is written next stays
/// closed to them. Graphs this device holds no key for are skipped: it never shared them.
pub(crate) async fn rotate_keys(url: &str, token: &str, identity: &Identity, graphs: &[String]) -> Result<(), String> {
    crate::policy::get().server(url)?;
    let server = ServerAddress {
        url: url.to_owned(),
        token: token.to_owned(),
    };
    let mut failed = Vec::new();
    for graph in graphs {
        let Some(id) = kastalia_domain::NodeId::parse(graph) else { continue };
        match kastalia_engine::sync::sealed::rotate(&server, identity, id).await {
            Ok(_) | Err(kastalia_engine::Error::Denied(_)) => {}
            Err(error) => failed.push(error.to_string()),
        }
    }
    match failed.first() {
        None => Ok(()),
        Some(error) => Err(format!("Removed, but {} graph(s) could not move to a new key: {error}", failed.len())),
    }
}

/// Every signed-in device of the account, following the server's pages.
pub(crate) async fn all_devices(client: &mut AccountServiceClient<Transport>) -> Result<Vec<pb::Device>, String> {
    let (mut devices, mut page_token) = (Vec::new(), String::new());
    loop {
        let page = client.list_devices(pb::ListDevicesRequest { page_size: 0, page_token }).await.map_err(status)?.into_inner();
        devices.extend(page.devices);
        if page.next_page_token.is_empty() {
            return Ok(devices);
        }
        page_token = page.next_page_token;
    }
}

/// Everyone the account shares its graphs with, following the server's pages.
pub(crate) async fn all_people(client: &mut AccountServiceClient<Transport>) -> Result<Vec<pb::Person>, String> {
    let (mut people, mut page_token) = (Vec::new(), String::new());
    loop {
        let request = pb::ListPeopleRequest {
            page_size: 0,
            page_token,
            query: String::new(),
        };
        let page = client.list_people(request).await.map_err(status)?.into_inner();
        people.extend(page.people);
        if page.next_page_token.is_empty() {
            return Ok(people);
        }
        page_token = page.next_page_token;
    }
}

/// The account's share codes that still work, following the server's pages.
pub(crate) async fn all_share_codes(client: &mut AccountServiceClient<Transport>) -> Result<Vec<pb::ShareCode>, String> {
    let (mut codes, mut page_token) = (Vec::new(), String::new());
    loop {
        let request = pb::ListShareCodesRequest {
            page_size: 0,
            page_token,
            query: String::new(),
        };
        let page = client.list_share_codes(request).await.map_err(status)?.into_inner();
        codes.extend(page.share_codes);
        if page.next_page_token.is_empty() {
            return Ok(codes);
        }
        page_token = page.next_page_token;
    }
}

/// Why a sync call failed: a refusal's own words, which already say what to do.
pub(crate) fn refusal(error: kastalia_engine::Error) -> String {
    match error {
        kastalia_engine::Error::Denied(reason) => reason,
        error => error.to_string(),
    }
}

pub(crate) fn status(status: tonic::Status) -> String {
    match status.code() {
        tonic::Code::Unavailable | tonic::Code::Unknown | tonic::Code::Internal if status.message().is_empty() => {
            "Cannot reach the server.".to_owned()
        }
        _ => status.message().to_owned(),
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn share_links_carry_a_code_and_any_kind_of_address() {
        let secret = kastalia_crypto::Key::random().unwrap();
        for url in ["https://notes.example.com", "iroh:abc?relay=https://relay.example&addr=10.0.0.2:5000"] {
            let link = parse_share_link(&share_link(url, "ABCDE-FGHJK-LMNPQ", None)).unwrap();
            assert_eq!((link.url.as_str(), link.code.as_str(), link.secret.is_none()), (url, "ABCDE-FGHJK-LMNPQ", true));
            let link = parse_share_link(&share_link(url, "ABCDE-FGHJK-LMNPQ", Some(&secret))).unwrap();
            assert_eq!(link.url, url, "the secret is not part of the address");
            assert_eq!(link.secret.unwrap().as_bytes(), secret.as_bytes());
        }
        assert!(parse_share_link("https://notes.example.com").is_none());
        assert!(parse_share_link("kastalia://connect/ABCDE/https://notes.example.com#zz").is_none(), "a damaged secret");
        assert_eq!(normalize_url("iroh:abc"), "iroh:abc");
    }

    #[::core::prelude::v1::test]
    fn typed_addresses_become_urls() {
        assert_eq!(normalize_url("localhost:8080/"), "http://localhost:8080");
        assert_eq!(normalize_url("sync.example.com"), "https://sync.example.com");
        assert_eq!(normalize_url("http://10.0.0.5:8080"), "http://10.0.0.5:8080");
        assert_eq!(normalize_url("  "), "");
    }

    #[::core::prelude::v1::test]
    fn the_hint_names_the_resolved_address() {
        assert_eq!(address_hint("sync.example.com"), "Connects to https://sync.example.com");
        assert!(address_hint("").contains("HTTPS"));
    }
}
