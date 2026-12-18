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
use kastalia_registry::{Auth, Remote, Saved};
use kastalia_transport::web::{Transport, server_transport};

// Local Imports
use crate::app::Outliner;
use crate::components::{h_stack, label, v_stack};
use crate::theme::{MONO, ui};

/* === Structs === */

/// The Connect to Server form and the session it signed in.
pub(crate) struct ServerForm {
    pub(crate) url: Entity<InputState>,
    pub(crate) code: Entity<InputState>,
    pub(crate) approve: Entity<InputState>,
    pub(crate) session: Option<ServerSession>,
    pub(crate) graphs: Vec<pb::Graph>,
    pub(crate) busy: bool,

    /// A code this device shows while it waits for approval, or one it minted for another device.
    pub(crate) shown: Option<(String, String)>,
    pub(crate) error: Option<String>,

    /// Bumped by each sign-in attempt, so an abandoned wait for approval stops polling.
    waiting: u64,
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
            code: cx.new(|cx| InputState::new(window, cx).placeholder("Setup, invite or pairing code")),
            approve: cx.new(|cx| InputState::new(window, cx).placeholder("Code shown on the other device")),
            session: None,
            graphs: Vec::new(),
            busy: false,
            shown: None,
            error: None,
            waiting: 0,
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
                    "A setup code from the server's logs, an invite from its operator, or a pairing code from another of your devices."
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
                let graphs = form.graphs.iter().map(|graph| {
                    let (id, name) = (graph.id.clone(), graph.name.clone());
                    let outliner = outliner.clone();
                    h_stack().gap_2().child(div().flex_1().min_w_0().truncate().child(graph.name.clone())).child(
                        Button::new(SharedString::from(format!("server-open-{id}")))
                            .label("Open")
                            .small()
                            .outline()
                            .disabled(form.busy)
                            .on_click(move |_, window, cx| {
                                let (id, name) = (id.clone(), name.clone());
                                outliner.update(cx, |this, cx| this.server_open_graph(id, name, window, cx)).ok();
                            }),
                    )
                });
                v_stack()
                    .gap_1()
                    .child(note(format!("Signed in to {} as {}.", session.server, session.name)))
                    .child(field("Graphs on the Server"))
                    .when(form.graphs.is_empty(), |list| list.child(note("No graphs yet.".into())))
                    .children(graphs)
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
                    .child(h_stack().pt_2().justify_end().child(button(
                        "server-sign-out",
                        "Use Another Server",
                        false,
                        Self::server_forget,
                    )))
            }
        };
        v_stack()
            .gap_2()
            .child(body)
            .when_some(shown, |form, shown| form.child(shown))
            .when_some(form.error.clone(), |form, error| form.child(div().text_size(ui(13.)).text_color(palette.danger).child(error)))
    }

    /// Signs in with the typed code.
    pub(crate) fn server_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = normalize_url(&self.server.url.read(cx).value());
        let code = self.server.code.read(cx).value().trim().to_owned();
        if url.is_empty() || code.is_empty() {
            return self.server_fail("Enter the server's address and a code.".into(), cx);
        }
        let device_name = self.device_name();
        let signing_in = async move {
            let mut client = accounts(&url, "")?;
            let info = client.get_server_info(pb::GetServerInfoRequest {}).await.map_err(status)?.into_inner();
            let request = pb::RedeemCodeRequest { code, device_name };
            let signed_in =
                client.redeem_code(request).await.map_err(status)?.into_inner().signed_in.ok_or("The server signed nobody in.")?;
            session(url, info.name, signed_in)
        };
        self.server_run(signing_in, window, cx, |this, session, window, cx| {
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
        self.server_run(begin, window, cx, move |this, (server, begun), window, cx| {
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
        let Ok(runtime) = self.peers.runtime() else { return };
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
        self.server.session = Some(session);
        self.server.shown = None;
        self.server_refresh(window, cx);
    }

    /// Lists the account's graphs on the server.
    fn server_refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.server.session.clone() else { return };
        let listing = async move {
            let mut client = accounts(&session.url, &session.token)?;
            Ok(client.list_graphs(pb::ListGraphsRequest {}).await.map_err(status)?.into_inner().graphs)
        };
        self.server_run(listing, window, cx, |this, graphs, _, cx| {
            this.server.graphs = graphs;
            cx.notify();
        });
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
        self.server_run(creating, window, cx, |this, graph, window, cx| {
            this.add_name.update(cx, |input, cx| input.set_value("", window, cx));
            this.server_open_graph(graph.id, graph.name, window, cx);
        });
    }

    /// Copies a server graph into a new folder in the library, registers it and opens it.
    fn server_open_graph(&mut self, id: String, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.server.session.clone() else { return };
        let Some(graph) = kastalia_domain::NodeId::parse(&id) else {
            return self.server_fail("The server sent a bad graph id.".into(), cx);
        };
        let local = self.registry.free_name(&name);
        let folder = self.library().join(&local);
        let server = ServerAddress {
            url: session.url.clone(),
            token: session.token.clone(),
        };
        let joining = async move { join_server(&server, graph, &folder).await.map_err(|error| error.to_string()) };
        self.server_run(joining, window, cx, move |this, joined, window, cx| {
            if let Err(error) = this.registry.add(&local, &joined.database) {
                return this.server_fail(error.to_string(), cx);
            }
            let remote = Remote {
                url: session.url.clone(),
                account: session.account.clone(),
                auth: Auth::Token,
                name: session.name.clone(),
            };
            let saved = this.secrets.set(&remote.secret_key(&local), &session.token);
            let _ = this.registry.set_remote(&local, Some(remote));
            this.save_registry();
            window.close_dialog(cx);
            this.switch_graph(&local, window, cx);
            match saved {
                Ok(Saved::Keychain) => this.inform(format!("Opened {} from {}.", joined.graph_name, session.server)),
                Ok(Saved::Session) => this.inform(format!(
                    "Opened {}. No keychain is available, so you sign in again after {} quits.",
                    joined.graph_name,
                    crate::product!()
                )),
                Err(error) => this.status = Some(format!("Opened {}, but its sign-in was not saved: {error}", joined.graph_name).into()),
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
        self.server_run(approving, window, cx, |this, device, window, cx| {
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
        self.server_run(minting, window, cx, |this, code, _, cx| {
            this.server.shown = Some(("Type this code on the other device within 10 minutes:".into(), code.code));
            cx.notify();
        });
    }

    fn server_forget(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.server.session = None;
        self.server.graphs.clear();
        self.server.shown = None;
        self.server.error = None;
        self.server.waiting += 1;
        cx.notify();
    }

    /// Runs a server call on the sync runtime and hands its result to `done` on this window.
    fn server_run<T: Send + 'static>(
        &mut self, call: impl Future<Output = Result<T, String>> + Send + 'static, window: &mut Window, cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let running = match self.peers.runtime() {
            Ok(runtime) => runtime.spawn(call),
            Err(error) => return self.server_fail(error.to_string(), cx),
        };
        self.server.busy = true;
        self.server.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = running.await.map_err(|error| error.to_string()).and_then(|outcome| outcome);
            this.update_in(cx, |this, window, cx| {
                this.server.busy = false;
                match outcome {
                    Ok(value) => done(this, value, window, cx),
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

/// A typed address as a URL: `https://` unless it names this machine, which gets `http://`.
pub(crate) fn normalize_url(typed: &str) -> String {
    let typed = typed.trim().trim_end_matches('/');
    if typed.is_empty() || typed.contains("://") {
        return typed.to_owned();
    }
    let local = ["localhost", "127.0.0.1", "[::1]", "host.docker.internal"]
        .iter()
        .any(|host| typed == *host || typed.starts_with(&format!("{host}:")));
    format!("{}://{typed}", if local { "http" } else { "https" })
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

fn accounts(url: &str, token: &str) -> Result<AccountServiceClient<Transport>, String> {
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

fn status(status: tonic::Status) -> String {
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
