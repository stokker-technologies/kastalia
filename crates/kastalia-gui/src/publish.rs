/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Publish to Server: moves a local graph onto a server this device is signed in to. The server
// adopts the graph's id, the graph starts following the server, and every change it holds uploads
// on its first connection, so it keeps its name, folder, pages, history and attached files.

/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, WindowExt as _};
use gpui_kit::*;
use kastalia_engine::sync::{ServerAddress, follow_state, publishable, publishable_at, set_follow_state};
use kastalia_protocol::server::v1 as pb;
use kastalia_registry::{Auth, Remote, Saved};

// Local Imports
use crate::app::Outliner;
use crate::components::{h_stack, label, v_stack};
use crate::connect::{accounts, refusal, status};
use crate::dialog::{Confirm, Form};
use crate::theme::ui;

/* === Implementations === */

impl Outliner {
    /// Asks which server to publish the local graph `name` to.
    pub(crate) fn open_publish(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(graph) = self.registry.get(name).cloned() else { return };
        if let Err(error) = self.publishable(&graph.name, &graph.path) {
            self.status = Some(format!("Cannot publish {}: {error}.", graph.name).into());
            return cx.notify();
        }
        let available = |url: &str, account: &str| !graph.remotes.iter().any(|r| r.url == url && r.account == account);
        let chosen =
            self.server.publish_to.clone().filter(|(url, account)| available(url, account) && self.registry.server(url, account).is_some());
        self.server.publish_to = chosen
            .or_else(|| self.registry.servers.iter().find(|s| available(&s.url, &s.account)).map(|s| (s.url.clone(), s.account.clone())));
        self.server.error = None;
        self.server.busy = false;
        let outliner = cx.entity().downgrade();
        let (body, confirm, run) = (outliner.clone(), outliner.clone(), outliner);
        let (body_name, run_name) = (graph.name.clone(), graph.name);
        Form::new("Publish to Server", move |window, cx| {
            run.update(cx, |this, cx| this.publish_graph(&run_name, window, cx)).ok();
        })
        .body(move |_, cx| {
            body.upgrade().map_or_else(|| div().into_any_element(), |this| this.read(cx).render_publish(&body_name, this.downgrade()))
        })
        .confirm(move |cx| {
            let this = confirm.upgrade()?;
            let this = this.read(cx);
            let ready = this.server.publish_to.is_some() && !this.server.busy;
            (!this.registry.servers.is_empty()).then(|| Confirm::primary("Publish").enabled(ready))
        })
        .keep_open()
        .enter_confirms()
        .open(window, cx);
    }

    /// The Publish to Server dialog's body: what publishing does, and the server it goes to.
    fn render_publish(&self, name: &str, outliner: WeakEntity<Self>) -> AnyElement {
        let palette = self.palette;
        if self.registry.servers.is_empty() {
            return v_stack()
                .gap_3()
                .text_size(ui(14.))
                .child(div().child(format!("Sign in to a server first, then publish {name} to it.")))
                .child(h_stack().justify_end().child(Button::new("publish-add-server").label("Add Server…").small().primary().on_click(
                    move |_, window, cx| {
                        window.close_dialog(cx);
                        outliner.update(cx, |this, cx| this.open_add_server(window, cx)).ok();
                    },
                )))
                .into_any_element();
        }
        let picker = self.server_picker("publish-server", outliner.clone(), self.server.publish_to.clone(), |this, url, account, _, cx| {
            this.server.publish_to = Some((url, account));
            cx.notify();
        });
        v_stack()
            .gap_3()
            .text_size(ui(14.))
            .child(div().child(format!(
                "{name} will sync with this server, including its history and attached files. Changes also go to any other servers linked to this graph."
            )))
            .child(h_stack().gap_2().child(div().flex_1().child(label("Server", &palette))).child(picker))
            .children(self.render_server_error(outliner))
            .into_any_element()
    }

    /// The id of the graph `name`, stored at `path`, if it can be published as it is.
    fn publishable(&self, name: &str, path: &std::path::Path) -> Result<kastalia_engine::model::NodeId, String> {
        let found = if name.eq_ignore_ascii_case(&self.graph_name) { publishable(self.workspace.store()) } else { publishable_at(path) };
        found.map_err(|error| error.to_string())
    }

    /// Creates the graph `name` on the chosen server under its own id, and makes it follow the
    /// server, which then receives every change the graph holds.
    fn publish_graph(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(graph) = self.registry.get(name).cloned() else { return };
        let Some((url, account)) = self.server.publish_to.clone() else { return };
        if let Err(error) = crate::policy::get().server(&url) {
            self.server.error = Some(error);
            return cx.notify();
        }
        if graph.remotes.iter().any(|r| r.url == url && r.account == account) {
            self.server.error = Some("This graph already syncs with that account.".into());
            return cx.notify();
        }
        let Some(session) = self.account_session(&url, &account) else {
            self.server.error = Some("This device lost its sign-in to this server; add the server again.".into());
            return cx.notify();
        };
        let id = match self.publishable(&graph.name, &graph.path) {
            Ok(id) => id,
            Err(error) => {
                self.server.error = Some(format!("Cannot publish {}: {error}.", graph.name));
                return cx.notify();
            }
        };
        // A Closed Graph Gets Its Sync State Away From the Window; the Open One Through Its Workspace.
        let closed: Option<PathBuf> = (!graph.name.eq_ignore_ascii_case(&self.graph_name)).then(|| graph.path.clone());
        let (server_name, token) = (graph.name.clone(), session.token.clone());
        let identity = self.account_identity(&url, &account, &token);
        let publishing = async move {
            // Checked First: a Graph Published From a Device That Is Still Locked Would Never Upload.
            identity.await.map_err(refusal)?;
            let mut client = accounts(&url, &token)?;
            let request = pb::CreateGraphRequest { name: server_name, id: id.to_string() };
            match client.create_graph(request).await {
                Ok(response) => {
                    if response.into_inner().graph.is_none_or(|graph| graph.id != id.to_string()) {
                        return Err("The server returned a different graph ID.".into());
                    }
                }
                // An Earlier Attempt Created It Already; Following It Below Shows Whether It Is Ours.
                Err(refused) if refused.code() == tonic::Code::AlreadyExists => {}
                Err(refused) => return Err(status(refused)),
            }
            let server = ServerAddress { url, token };
            let values = follow_state(&server, id).await.map_err(|error| error.to_string())?;
            if values.account != account || values.role != kastalia_engine::sync::Role::Owner {
                return Err("Sign in as the owner of this graph on the destination server.".into());
            }
            if let Some(database) = closed {
                let written = values.clone();
                tokio::task::spawn_blocking(move || set_follow_state(&database, &written))
                    .await
                    .map_err(|error| error.to_string())?
                    .map_err(|error| error.to_string())?;
            }
            Ok(values)
        };
        let name = graph.name.clone();
        self.server_call(false, publishing, window, cx, move |this, values, window, cx| {
            let open = name.eq_ignore_ascii_case(&this.graph_name);
            if open {
                let store = this.workspace.store_mut();
                if let Err(error) = values.install(store) {
                    this.server.error = Some(format!("Cannot publish {name}: {error}"));
                    return cx.notify();
                }
            }
            let remote = Remote {
                url: session.url.clone(),
                account: session.account.clone(),
                auth: Auth::Token,
                name: session.name.clone(),
                graph: id.to_string(),
            };
            if let Err(error) = this.registry.add_remote(&name, remote.clone()) {
                this.server.error = Some(error.to_string());
                return cx.notify();
            }
            this.registry.set_stopped(&remote.url, &remote.account, &remote.graph, false);
            let saved = this.secrets.set(&remote.secret_key(&name), &session.token);
            this.save_registry();
            if open {
                this.connect_peers(window, cx);
            }
            window.close_dialog(cx);
            match saved {
                Ok(Saved::Keychain) => {
                    this.inform(format!("Published {name} to {}. Its changes upload in the background.", session.server));
                }
                Ok(Saved::Session) => this.inform(format!(
                    "Published {name} to {}. No keychain is available, so you sign in again after {} quits.",
                    session.server,
                    crate::pack::label()
                )),
                Err(error) => this.status = Some(format!("Published {name}, but its sign-in was not saved: {error}").into()),
            }
            cx.notify();
        });
    }
}
