/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Connect to Server, in the Add Graph dialog: sign in to a kastalia-server with a one-time code
// or by having a signed-in device approve this one, then open or create the account's graphs.
// Each opened graph is a replica in the library that follows the server; its device token goes to
// the system keychain under the graph's remote.

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeSet, VecDeque};
use std::future::Future;
use std::time::Duration;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kastalia_engine::sync::{ServerAddress, join_server};
use kastalia_protocol::server::v1::{self as pb, account_service_client::AccountServiceClient};
use kastalia_registry::{Auth, Remote, Saved, Server};
use kastalia_transport::web::{TUNNEL, Transport, server_transport};

// Local Imports
use crate::app::Outliner;
use crate::components::{LIST_ROW, ListRow, LongList, h_stack, label, matches_words, v_stack};
use crate::theme::{MONO, ui};

/* === Constants === */

/// How a share link starts.
const SHARE_LINK: &str = "kastalia://connect/";

/// How many server graphs are copied here at once.
const JOINS: usize = 4;

/* === Structs === */

/// The Connect to Server form and the session it signed in.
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

    /// Bumped by each sign-in attempt and sign-out, so the answer to an abandoned sign-in is dropped.
    waiting: u64,

    /// The ids of the server graphs being copied here, so a graph is joined once at a time.
    joining: BTreeSet<String>,

    /// Server graphs waiting to be copied here, at most `JOINS` at a time: an account can hold
    /// hundreds.
    queued: VecDeque<(ServerSession, pb::Graph)>,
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
            approve: cx.new(|cx| InputState::new(window, cx).placeholder("Code shown on the other device")),
            filter: cx.new(|cx| InputState::new(window, cx).placeholder("Filter graphs by name")),
            session: None,
            graphs: Vec::new(),
            busy: false,
            shown: None,
            error: None,
            waiting: 0,
            joining: BTreeSet::new(),
            queued: VecDeque::new(),
        }
    }
}

impl Outliner {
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
        let shown = form.shown.clone().map(|(text, code)| {
            v_stack().gap_1().child(div().text_size(ui(13.)).child(text)).child(div().font_family(MONO).text_size(ui(20.)).child(code))
        });
        let body = match &form.session {
            None => v_stack()
                .gap_1()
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
                }),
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
                    .child(note(format!(
                        "Signed in to {} as {}. Every graph of this account syncs to this device unless you remove it here.",
                        session.server, session.name
                    )))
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
                    .child(field("Another Device"))
                    .child(
                        h_stack()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&form.approve).small()))
                            .child(button("server-approve", "Approve", false, Self::server_approve_device))
                            .child(button("server-pair", "Pairing Code", false, Self::server_pairing_code)),
                    )
                    .child(h_stack().pt_2().justify_end().child(button("server-sign-out", "Sign Out", false, Self::server_forget)))
            }
        };
        v_stack()
            .gap_2()
            .child(body)
            .when_some(shown, |form, shown| form.child(shown))
            .when_some(form.error.clone(), |form, error| form.child(div().text_size(ui(13.)).text_color(palette.danger).child(error)))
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
        let (url, code) = match parse_share_link(&typed_url).or_else(|| parse_share_link(&typed_code)) {
            Some((url, code)) => (url, code),
            None => (normalize_url(&typed_url), typed_code.trim().to_owned()),
        };
        if url.is_empty() || code.is_empty() {
            return self.server_fail("Enter the server's address and a code.".into(), cx);
        }
        let known = self.registry.servers.iter().find(|server| server.url == url).cloned();
        let token = known.as_ref().and_then(|server| self.secrets.get(&server.secret_key())).unwrap_or_default();
        let (device_name, name) = (self.device_name(), self.display_name());
        let signing_in = async move {
            let mut client = accounts(&url, &token)?;
            let info = client.get_server_info(pb::GetServerInfoRequest {}).await.map_err(status)?.into_inner();
            let request = pb::RedeemCodeRequest { code, device_name, name };
            match client.redeem_code(request).await.map_err(status)?.into_inner().signed_in {
                Some(signed_in) => session(url, info.name, signed_in),
                // Signed In Already: the Code Joined This Account.
                None => {
                    let known = known.ok_or("The server signed nobody in.")?;
                    Ok(ServerSession {
                        url,
                        token,
                        account: known.account,
                        name: known.name,
                        server: info.name,
                    })
                }
            }
        };
        let waiting = self.server.waiting;
        self.server_call(false, signing_in, window, cx, move |this, session, window, cx| {
            // Signed Out or Started Another Sign-In Meanwhile.
            if this.server.waiting != waiting {
                return;
            }
            this.server.code.update(cx, |input, cx| input.set_value("", window, cx));
            this.server_signed_in(session, window, cx);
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
        self.server.waiting += 1;
        let waiting = self.server.waiting;
        let device_name = self.device_name();
        let begin = {
            let url = url.clone();
            async move {
                let mut client = accounts(&url, "")?;
                let info = client.get_server_info(pb::GetServerInfoRequest {}).await.map_err(status)?.into_inner();
                let begun = client.begin_sign_in(pb::BeginSignInRequest { device_name }).await.map_err(status)?.into_inner();
                Ok((info.name, begun))
            }
        };
        self.server_call(false, begin, window, cx, move |this, (server, begun), window, cx| {
            if this.server.waiting != waiting {
                return;
            }
            this.server.shown = Some((
                format!("On a device already signed in to {server}, open Connect to Server and approve this code:"),
                begun.user_code.clone(),
            ));
            this.server_poll(url, server, begun, waiting, window, cx);
        });
    }

    fn server_poll(
        &mut self, url: String, server: String, begun: pb::BeginSignInResponse, waiting: u64, window: &mut Window, cx: &mut Context<Self>,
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
                    pb::SignInState::Approved => return session(url, server, answer.signed_in.ok_or("The server signed nobody in.")?),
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
                    Ok(session) => this.server_signed_in(session, window, cx),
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
        for remote in self.registry.graphs.iter_mut().filter_map(|graph| graph.remote.as_mut()) {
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
            stopped: Vec::new(),
        };
        if let Err(error) = self.secrets.set(&server.secret_key(), &session.token) {
            tracing::warn!(%error, "cannot keep a server account's token");
        }
        self.registry.sign_in(server);
        self.save_registry();
        self.server.session = Some(session.clone());
        self.server.shown = None;
        self.sync_account(session, window, cx);
    }

    /// Signs in again, from the keychain, to every server account this device remembers, and syncs
    /// their graphs here. Runs on start.
    pub(crate) fn sync_servers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let servers = self.registry.servers.clone();
        for server in servers {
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

    /// Lists the account's graphs and copies each one this device lacks into the library, except
    /// the graphs stopped here: like spaces in Anytype, every graph of the account shows up.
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
            let stopped = this.registry.server(&session.url, &session.account).map(|server| server.stopped.clone()).unwrap_or_default();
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
        let creating = async move {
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
        let Some(graph) = kastalia_domain::NodeId::parse(&id) else {
            return self.server_fail("The server sent a bad graph id.".into(), cx);
        };
        if !self.server.joining.insert(id.clone()) {
            if open {
                self.server_fail(format!("{name} is still being copied here; open it once it arrives."), cx);
            }
            return;
        }
        let local = self.registry.free_name(&name);
        let folder = self.library().join(&local);
        let server = ServerAddress {
            url: session.url.clone(),
            token: session.token.clone(),
        };
        // The Join's Own Failure Comes Back as a Value, So the Graph Leaves `joining` Either Way.
        let joining = async move { Ok(join_server(&server, graph, &folder).await.map_err(|error| error.to_string())) };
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
                        crate::product!()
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
    /// copy to the trash. The server keeps it, and Connect to Server can bring it back.
    pub(crate) fn leave_server_graph(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(remote) = self.registry.get(name).and_then(|graph| graph.remote.clone()) else { return };
        if name.eq_ignore_ascii_case(&self.graph_name) {
            self.status = Some("Open another graph before removing this one.".into());
            return cx.notify();
        }
        if !remote.graph.is_empty() {
            self.registry.set_stopped(&remote.url, &remote.account, &remote.graph, true);
        }
        self.delete_graph(name, cx);
        if self.registry.get(name).is_none() {
            self.inform(format!("Removed {name} from this device; it stays on {}.", remote.host()));
        }
    }

    /// Deletes a server graph on the server, for every device, and then its copy here.
    pub(crate) fn delete_server_graph(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(graph) = self.registry.get(name).cloned() else { return };
        let Some(remote) = graph.remote.clone().filter(|remote| remote.is_server()) else { return };
        if name.eq_ignore_ascii_case(&self.graph_name) {
            self.status = Some("Open another graph before deleting this one.".into());
            return cx.notify();
        }
        let Some(token) = self.secrets.get(&remote.secret_key(&graph.name)) else {
            self.status = Some(format!("Not signed in to {}; use File > Connect to Server first.", remote.host()).into());
            return cx.notify();
        };
        if remote.graph.is_empty() {
            self.status = Some(format!("{name} was joined before graph ids were kept; open it once from Connect to Server.").into());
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
            this.delete_graph(&name, cx);
            if this.registry.get(&name).is_none() {
                this.inform(format!("Deleted {name} everywhere."));
            }
        });
    }

    fn server_approve_device(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.server.session.clone() else { return };
        let user_code = self.server.approve.read(cx).value().trim().to_owned();
        if user_code.is_empty() {
            return self.server_fail("Enter the code the other device shows.".into(), cx);
        }
        let approving = async move {
            let mut client = accounts(&session.url, &session.token)?;
            let request = pb::ApproveSignInRequest { user_code, approve: true };
            Ok(client.approve_sign_in(request).await.map_err(status)?.into_inner().device_name)
        };
        self.server_call(false, approving, window, cx, |this, device, window, cx| {
            this.server.approve.update(cx, |input, cx| input.set_value("", window, cx));
            this.inform(format!("Signed in {device}."));
            cx.notify();
        });
    }

    fn server_pairing_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.server.session.clone() else { return };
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
    fn server_forget(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.server.session.take()
            && let Some(server) = self.registry.sign_out(&session.url, &session.account)
        {
            // Graphs Not Yet Copied Here No Longer Come.
            self.server.queued.retain(|(queued, _)| queued.url != session.url || queued.account != session.account);
            if let Err(error) = self.secrets.delete(&server.secret_key()) {
                tracing::warn!(%error, "cannot delete a server account's token");
            }
            self.save_registry();
        }
        self.server.graphs.clear();
        self.server.shown = None;
        self.server.error = None;
        self.server.waiting += 1;
        cx.notify();
    }

    /// Runs a server call on the sync runtime and hands its result to `done` on this window. A
    /// dialog call shows its failure in the form; a `quiet` one, which no dialog waits for, logs its failure and shows it in the status line.
    fn server_call<T: Send + 'static>(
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
    this.registry.get(&this.graph_name).and_then(|graph| graph.remote.as_ref()).is_some_and(|remote| remote.auth == Auth::Token)
}

/// The device token for the open graph's server, from the keychain.
pub(crate) fn server_token(this: &Outliner) -> Option<(String, String)> {
    let graph = this.registry.get(&this.graph_name)?;
    let remote = graph.remote.as_ref().filter(|remote| remote.auth == Auth::Token)?;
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

/// A link that shares a graph: its code and the server that has it, as
/// `kastalia://connect/<code>/<server address>`.
pub(crate) fn share_link(url: &str, code: &str) -> String {
    format!("{SHARE_LINK}{code}/{url}")
}

/// The server address and code a share link carries.
pub(crate) fn parse_share_link(text: &str) -> Option<(String, String)> {
    let (code, url) = text.trim().strip_prefix(SHARE_LINK)?.split_once('/')?;
    let url = normalize_url(url);
    (!code.trim().is_empty() && !url.is_empty()).then(|| (url, code.trim().to_owned()))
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

pub(crate) fn accounts(url: &str, token: &str) -> Result<AccountServiceClient<Transport>, String> {
    let (transport, origin) = server_transport(&ServerAddress {
        url: url.to_owned(),
        token: token.to_owned(),
    })
    .map_err(|error| error.to_string())?;
    Ok(AccountServiceClient::with_origin(transport, origin))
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

/// Every graph of the signed-in account, following the server's pages.
pub(crate) async fn all_graphs(client: &mut AccountServiceClient<Transport>) -> Result<Vec<pb::Graph>, String> {
    let (mut graphs, mut page_token) = (Vec::new(), String::new());
    loop {
        let page = client.list_graphs(pb::ListGraphsRequest { page_size: 0, page_token }).await.map_err(status)?.into_inner();
        graphs.extend(page.graphs);
        if page.next_page_token.is_empty() {
            return Ok(graphs);
        }
        page_token = page.next_page_token;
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
        for url in ["https://notes.example.com", "iroh:abc?relay=https://relay.example&addr=10.0.0.2:5000"] {
            assert_eq!(parse_share_link(&share_link(url, "ABCDE-FGHJK-LMNPQ")), Some((url.to_owned(), "ABCDE-FGHJK-LMNPQ".to_owned())));
        }
        assert_eq!(parse_share_link("https://notes.example.com"), None);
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
