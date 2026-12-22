/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Sharing a graph: who can open it, and the links that let people in.
//!
//! Every share goes through a Kastalia server. A graph on a server is shared there; a local graph
//! is shared from this PC's own embedded server (`crate::peers`). Either way the dialog mints a share
//! code and hands out a link, `kastalia://connect/<code>/<server>`, that people open with File >
//! File > Add Server…, and lists the people who joined.

/* === Imports === */

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{Context, FontWeight, IntoElement, SharedString, Window, div, px};
use kastalia_engine::sync::Role;
use kastalia_protocol::server::v1 as pb;
use kastalia_registry::Auth;

// Local Imports
use crate::app::Outliner;
use crate::components::{h_stack, icon, label, v_stack};
use crate::connect::{accounts, share_link, status};
use crate::service::{embedded, runtime};
use crate::theme::ui;

/* === Type Aliases === */

type Client = kastalia_protocol::server::v1::account_service_client::AccountServiceClient<kastalia_transport::web::Transport>;

/* === Constants === */

/// How long a new share link lasts unless the person picks another expiry, in days.
pub const LINK_DAYS: u32 = 7;

/* === Structs === */

/// The Share dialog's own fields, kept by the outliner between frames.
pub struct ShareForm {
    selected: Option<(String, String)>,
    /// The next link: its role, how many days it lasts, and whether one person can use it.
    pub role: Role,
    pub days: u32,
    pub single_use: bool,

    /// The latest link, shown until the dialog closes.
    pub last_link: Option<String>,

    /// The people the graph is shared with, as the server last said.
    pub people: Vec<Person>,

    /// Whether a call to a remote server is under way.
    pub busy: bool,

    pub error: Option<String>,
}

/// Someone a graph is shared with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub account: String,
    pub name: String,
    pub role: Role,
}

/* === Enums === */

/// The server that shares the open graph.
enum Target {
    /// This PC's own server, in process; the graph is shared from here.
    Local { owner: String, graph: String },

    /// A server the graph lives on, reached with this device's token as `account`.
    Remote { url: String, token: String, account: String, graph: String },
}

/* === Implementations === */

impl Default for ShareForm {
    fn default() -> Self {
        Self {
            selected: None,
            role: Role::Editor,
            days: LINK_DAYS,
            single_use: true,
            last_link: None,
            people: Vec::new(),
            busy: false,
            error: None,
        }
    }
}

impl Outliner {
    /// Opens the Share dialog for the open graph.
    pub(crate) fn open_share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.share = ShareForm::default();
        self.load_people(cx);
        let outliner = cx.entity().downgrade();
        let title = format!("Share {}", self.graph_name);
        crate::dialog::open(window, cx, title, move |window, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            entity.update(cx, |this, cx| this.render_share(window, cx)).into_any_element()
        });
    }

    fn share_remote(&self) -> Option<kastalia_registry::Remote> {
        let graph = self.registry.get(&self.graph_name)?;
        let chosen =
            self.share.selected.as_ref().and_then(|(url, account)| graph.remotes.iter().find(|r| &r.url == url && &r.account == account));
        chosen.or_else(|| graph.remotes.iter().find(|r| r.is_server())).or_else(|| graph.remote()).cloned()
    }

    /// The server that shares the open graph, if any does.
    fn share_target(&self) -> Result<Option<Target>, String> {
        let remote = self.share_remote();
        if let Some(remote) = remote.filter(|remote| remote.auth == Auth::Token) {
            crate::policy::get().server(&remote.url)?;
            let (url, token) = crate::connect::server_token(self, &remote).ok_or("Sign in to this graph's server again first.")?;
            return Ok(Some(Target::Remote {
                url,
                token,
                account: remote.account.clone(),
                graph: self.workspace.store().graph_id().to_string(),
            }));
        }
        if self.peers.hosting.is_none() {
            return Ok(None);
        }
        let server = &embedded(&self.data_dir, &self.library())?.server;
        let owner = server.local_owner(&self.display_name()).map_err(|error| error.to_string())?;
        Ok(Some(Target::Local {
            owner: owner.id,
            graph: self.workspace.store().graph_id().to_string(),
        }))
    }

    /// Asks the server who the open graph is shared with.
    fn load_people(&mut self, cx: &mut Context<Self>) {
        match self.share_target() {
            Ok(None) => {}
            Ok(Some(Target::Local { owner, graph })) => {
                let people = embedded(&self.data_dir, &self.library())
                    .and_then(|embedded| embedded.server.members(&owner, &graph).map_err(|error| error.to_string()));
                match people {
                    Ok(members) => {
                        self.share.people = members
                            .into_iter()
                            .map(|member| Person {
                                account: member.account,
                                name: member.name,
                                role: member.role,
                            })
                            .collect();
                    }
                    Err(error) => self.share.error = Some(error),
                }
            }
            Ok(Some(Target::Remote { url, token, graph, .. })) => {
                let call = move |mut client: Client| async move {
                    let listed = client.list_members(pb::ListMembersRequest { graph }).await.map_err(status)?.into_inner();
                    Ok(listed.members)
                };
                self.remote_call(
                    (url, token),
                    call,
                    |this, members: Vec<pb::Member>, _| {
                        this.share.people = members
                            .into_iter()
                            .filter_map(|member| {
                                Some(Person {
                                    role: Role::parse(&member.role)?,
                                    account: member.account,
                                    name: member.name,
                                })
                            })
                            .collect();
                    },
                    cx,
                );
            }
            Err(error) => self.share.error = Some(error),
        }
    }

    /// Mints a share code for the open graph and copies its link.
    fn create_share_link(&mut self, cx: &mut Context<Self>) {
        let (role, days) = (self.share.role, self.share.days);
        let uses = self.share.single_use.then_some(1);
        match self.share_target() {
            Ok(None) => {}
            Ok(Some(Target::Local { owner, graph })) => {
                let Some(url) = self.peers.tunnel_url().map(str::to_owned) else {
                    self.share.error = Some("Still getting online. Try again in a moment.".into());
                    return cx.notify();
                };
                if let Err(error) = crate::policy::get().server(&url) {
                    self.share.error = Some(error);
                    return cx.notify();
                }
                let minted = embedded(&self.data_dir, &self.library()).and_then(|embedded| {
                    embedded.server.share_code(&owner, &graph, role, uses, Some(days), None).map_err(|error| error.to_string())
                });
                match minted {
                    Ok((code, _)) => self.share_link_ready(share_link(&url, &code, None), cx),
                    Err(error) => self.share.error = Some(error),
                }
            }
            Ok(Some(Target::Remote { url, token, graph, .. })) => {
                let server = url.clone();
                // The Link Carries the Graph's Keys, So Whoever Opens It Reads the Graph Without
                // Waiting for a Member to Come Online.
                let (secret, sealed_keys) = match self.link_keys() {
                    Ok(Some((secret, sealed))) => (Some(secret), sealed),
                    Ok(None) => (None, Vec::new()),
                    Err(error) => {
                        self.share.error = Some(error);
                        return cx.notify();
                    }
                };
                let request = pb::CreateShareCodeRequest {
                    graph,
                    role: role.as_str().to_owned(),
                    uses: uses.unwrap_or(0),
                    days,
                    sealed_keys,
                };
                let call = move |mut client: Client| async move {
                    let created = client.create_share_code(request).await.map_err(status)?.into_inner();
                    created.code.map(|code| code.code).ok_or_else(|| "The server sent no code.".to_owned())
                };
                self.remote_call(
                    (url, token),
                    call,
                    move |this, code: String, cx| this.share_link_ready(share_link(&server, &code, secret.as_ref()), cx),
                    cx,
                );
            }
            Err(error) => self.share.error = Some(error),
        }
        cx.notify();
    }

    /// Calls the open graph's server on the app's runtime, then hands the answer to `done` on this
    /// window's thread, or shows what went wrong.
    fn remote_call<T, F, Fut>(
        &mut self, (url, token): (String, String), call: F, done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) where
        T: Send + 'static,
        F: FnOnce(Client) -> Fut,
        Fut: Future<Output = Result<T, String>> + Send + 'static,
    {
        let call = runtime().map_err(|error| error.to_string()).and_then(|runtime| {
            // The client's channel starts its worker on the runtime it is made in.
            let _guard = runtime.enter();
            Ok(runtime.spawn(call(accounts(&url, &token)?)))
        });
        let call = match call {
            Ok(call) => call,
            Err(error) => {
                self.share.error = Some(error);
                return;
            }
        };
        self.share.busy = true;
        cx.spawn(async move |this, cx| {
            let answer = call.await.map_err(|error| error.to_string()).and_then(|answer| answer);
            this.update(cx, |this, cx| {
                this.share.busy = false;
                match answer {
                    Ok(answer) => done(this, answer, cx),
                    Err(error) => this.share.error = Some(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The open graph's keys sealed for a share link, with the secret the link carries; `None` for
    /// a graph that holds no keys.
    fn link_keys(&self) -> Result<Option<(kastalia_crypto::Key, Vec<u8>)>, String> {
        let store = self.workspace.store();
        let keys = kastalia_engine::sync::sealed::keys_from_store(store.graph_keys().map_err(|error| error.to_string())?);
        if keys.is_empty() {
            return Ok(None);
        }
        kastalia_engine::sync::sealed::link_keys(store.graph_id(), &keys).map(Some).map_err(|error| error.to_string())
    }

    fn share_link_ready(&mut self, link: String, cx: &mut Context<Self>) {
        crate::clipboard::copy(crate::clipboard::Copy::Text(link.clone()), cx).ok();
        let keyed = link.contains('#');
        self.share.last_link = Some(link);
        self.share.error = None;
        // A Link Carrying the Graph's Key Opens It for Whoever Holds It, So It Says So.
        self.inform(match keyed {
            true => "Share link copied. Anyone with it can read the graph, so send it privately.",
            false => "Share link copied.",
        });
    }

    /// Stops sharing the open graph with `account`.
    fn remove_person(&mut self, account: String, cx: &mut Context<Self>) {
        match self.share_target() {
            Ok(None) => {}
            Ok(Some(Target::Local { owner, graph })) => {
                let removed = embedded(&self.data_dir, &self.library())
                    .and_then(|embedded| embedded.server.remove_member(&owner, &graph, &account).map_err(|error| error.to_string()));
                match removed {
                    Ok(()) => self.share.people.retain(|person| person.account != account),
                    Err(error) => self.share.error = Some(error),
                }
            }
            Ok(Some(Target::Remote { url, token, account: me, graph })) => {
                let gone = account.clone();
                let identity = self.stored_identity(&url, &me);
                let address = (url.clone(), token.clone());
                let call = move |mut client: Client| async move {
                    client.remove_member(pb::RemoveMemberRequest { graph: graph.clone(), account }).await.map_err(status)?;
                    // What is written from now on is sealed with a key the person who left never gets.
                    match identity {
                        Some(identity) => crate::connect::rotate_keys(&url, &token, &identity, &[graph]).await,
                        None => Ok(()),
                    }
                };
                self.remote_call(
                    address,
                    call,
                    move |this, (), _| {
                        this.share.people.retain(|person| person.account != gone);
                        this.inform("Removed. They keep what they already synced; new edits use a new key.");
                    },
                    cx,
                );
            }
            Err(error) => self.share.error = Some(error),
        }
        cx.notify();
    }

    fn render_share(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let palette = self.palette;
        let remote = self.share_remote();
        if remote.as_ref().is_some_and(|remote| remote.auth == Auth::Invite) {
            return div()
                .text_size(ui(14.))
                .child(format!(
                    "This graph was joined from someone's PC with an older version of {}. Ask them for a share link, then open it with File > Add Server….",
                    crate::pack::label()
                ))
                .into_any_element();
        }
        let local = remote.is_none();
        if local && self.peers.hosting.is_none() {
            return self.render_share_intro(cx).into_any_element();
        }
        let share = &self.share;
        let online = !local || self.peers.tunnel_url().is_some();
        let here: Vec<String> = self.peers.here.iter().filter(|presence| presence.online).map(|presence| presence.name.clone()).collect();
        let caption = match &remote {
            Some(remote) => format!("On {} as {}.", remote.url, remote.account),
            None => {
                format!("Shared from this PC as {}. People sync with it while {} is open here.", self.display_name(), crate::pack::label())
            }
        };
        let role_button = |id: &'static str, role: Role, selected: bool| {
            Button::new(id).label(role_title(role)).small().outline().selected(selected).on_click(cx.listener(move |this, _, _, cx| {
                this.share.role = role;
                cx.notify();
            }))
        };
        let create_label = match (online, share.busy) {
            (false, _) => "Getting Online…",
            (true, true) => "Working…",
            (true, false) => "Create Link",
        };
        v_stack()
            .gap_2()
            .text_size(ui(14.))
            .child(div().text_size(ui(13.)).text_color(palette.muted).child(caption))
            .when_some(self.registry.get(&self.graph_name).filter(|g| g.remotes.len() > 1), |body, graph| {
                body.children(graph.remotes.iter().filter(|r| r.is_server()).map(|r| {
                    let key = (r.url.clone(), r.account.clone());
                    let state = self.peers.describe(r).unwrap_or_default();
                    Button::new(SharedString::from(format!("share-{}", r.secret_key(&graph.name))))
                        .label(format!("{} ({})  {state}", r.host(), r.who()))
                        .small()
                        .outline()
                        .selected(remote.as_ref() == Some(r))
                        .disabled(share.busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.share = ShareForm {
                                selected: Some(key.clone()),
                                ..ShareForm::default()
                            };
                            this.load_people(cx);
                            cx.notify();
                        }))
                }))
            })
            // People
            .child(div().pt_1().child(label("People", &palette)))
            .child(person_row(&format!("{} (You)", self.display_name()), Role::Owner, false, &palette))
            .children(share.people.iter().map(|person| {
                let account = person.account.clone();
                h_stack().gap_2().child(person_row(&person.name, person.role, here.contains(&person.name), &palette).flex_1()).child(
                    Button::new(SharedString::from(format!("remove-{account}")))
                        .label("Remove")
                        .small()
                        .ghost()
                        .on_click(cx.listener(move |this, _, _, cx| this.remove_person(account.clone(), cx))),
                )
            }))
            .when(share.people.is_empty(), |stack| {
                stack.child(div().text_size(ui(13.)).text_color(palette.muted).child("Nobody has joined yet."))
            })
            // Link
            .child(div().pt_2().child(label("Share Link", &palette)))
            .child(
                h_stack()
                    .gap_2()
                    .child(div().w(px(64.)).text_color(palette.muted).child("Role"))
                    .child(role_button("share-editor", Role::Editor, share.role == Role::Editor))
                    .child(role_button("share-viewer", Role::Viewer, share.role == Role::Viewer)),
            )
            .child(h_stack().gap_2().child(div().w(px(64.)).text_color(palette.muted).child("Expires")).children(
                [("share-1", "1 Day", 1), ("share-7", "7 Days", LINK_DAYS), ("share-30", "30 Days", 30)].map(|(id, caption, days)| {
                    Button::new(id).label(caption).small().outline().selected(share.days == days).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.share.days = days;
                            cx.notify();
                        },
                    ))
                }),
            ))
            .child(
                h_stack()
                    .gap_2()
                    .child(Checkbox::new("share-single").label("Single Use").checked(share.single_use).on_click(cx.listener(
                        |this, checked: &bool, _, cx| {
                            this.share.single_use = *checked;
                            cx.notify();
                        },
                    )))
                    .child(div().flex_1())
                    .child(
                        Button::new("share-create")
                            .label(create_label)
                            .small()
                            .primary()
                            .disabled(!online || share.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.create_share_link(cx))),
                    ),
            )
            .child(div().text_size(ui(13.)).text_color(palette.muted).child("People open the link with File > Add Server…."))
            .when_some(share.last_link.clone(), |stack, link| {
                stack.child(
                    h_stack()
                        .gap_2()
                        .child(icon("link", palette.muted, 14.))
                        .child(div().flex_1().min_w_0().truncate().text_size(ui(12.)).text_color(palette.muted).child(link.clone()))
                        .child(Button::new("share-copy").label("Copy").small().ghost().on_click(cx.listener(move |this, _, _, cx| {
                            crate::clipboard::copy(crate::clipboard::Copy::Text(link.clone()), cx).ok();
                            this.inform("Share link copied.");
                        }))),
                )
            })
            .when(local, |stack| {
                stack.child(
                    h_stack().pt_2().gap_2().child(div().flex_1()).child(
                        Button::new("share-stop")
                            .label("Stop Sharing")
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| this.stop_sharing(cx))),
                    ),
                )
            })
            .when_some(share.error.clone(), |stack, error| stack.child(div().text_size(ui(13.)).text_color(palette.danger).child(error)))
            .into_any_element()
    }

    /// A local graph nobody shares yet: share it from this PC, or move it to a server.
    fn render_share_intro(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let palette = self.palette;
        v_stack()
            .gap_3()
            .text_size(ui(14.))
            .child(div().child(
                "Share this graph straight from this PC. People you send a link get their own copy, can work on it offline, and sync with this PC while it is open.",
            ))
            .child(
                h_stack()
                    .gap_2()
                    .justify_end()
                    .child(Button::new("share-publish").label("Publish to Server").small().ghost().on_click(cx.listener(
                        |this, _, window, cx| {
                            window.close_dialog(cx);
                            let name = this.graph_name.clone();
                            this.open_publish(&name, window, cx);
                        },
                    )))
                    .child(
                        Button::new("share-host")
                            .label("Share From This PC")
                            .small()
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| this.share_from_this_pc(window, cx))),
                    ),
            )
            .when_some(self.share.error.clone(), |stack, error| {
                stack.child(div().text_size(ui(13.)).text_color(palette.danger).child(error))
            })
    }
}

/* === Private Functions === */

fn role_title(role: Role) -> &'static str {
    match role {
        Role::Owner => "Owner",
        Role::Editor => "Editor",
        Role::Viewer => "Viewer",
    }
}

fn person_row(name: &str, role: Role, here: bool, palette: &crate::theme::Palette) -> gpui_kit::Div {
    let name = match here {
        true => format!("{name} · Here Now"),
        false => name.to_owned(),
    };
    h_stack()
        .gap_2()
        .child(icon("user", if here { palette.accent } else { palette.muted }, 14.))
        .child(div().flex_1().min_w_0().truncate().child(name))
        .child(div().text_size(ui(13.)).font_weight(FontWeight::MEDIUM).text_color(palette.muted).child(role_title(role)))
}
