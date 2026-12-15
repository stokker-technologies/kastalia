/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Sharing a graph: who can open it and the links that let people join.
//!
//! A local graph can be shared straight from this PC: the app hosts it, and invite links let people
//! join with a role (`crate::peers`). A graph on a Kastalia server is shared there: [`Sharing`] is
//! the client's view of it; until the server and its client exist, [`Offline`] answers every change
//! with [`NOT_YET`]. A graph joined from someone's PC shows who shares it.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fmt;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, FontWeight, IntoElement, Window, div, px};
use kastalia_engine::sync::Role as PeerRole;
use kastalia_registry::{Auth, Remote};

// Local Imports
use crate::app::{Outliner, Route};
use crate::components::{h_stack, icon, label, v_stack};
use crate::theme::ui;

/* === Constants === */

/// What [`Offline`] says to every change.
pub const NOT_YET: &str = concat!("Sharing needs the ", crate::product!(), " server, which is not available yet.");

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Someone who can open a graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub account: String,
    pub role: Role,
    // A group's name, when the member is a group rather than one person.
    pub group: bool,
}

/// A link that lets people who sign in join a graph with a role.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub id: String,
    pub url: String,
    pub role: Role,
    pub expiry: Expiry,
    pub organization_only: bool,
    pub uses: u32,
}

/// What the dialog asks for when creating a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewLink {
    pub role: Role,
    pub expiry: Expiry,
    pub organization_only: bool,
}

/// The Share dialog's own fields, kept by the outliner between frames.
pub struct ShareForm {
    pub invite: Entity<InputState>,
    pub invite_role: Role,
    pub link: NewLink,
    pub error: Option<String>,

    /// The next invite from this PC: its role, how many days it lasts, and whether one device can
    /// use it.
    pub peer_role: PeerRole,
    pub peer_days: Option<u16>,
    pub single_use: bool,

    /// The latest invite link, shown until the dialog closes.
    pub last_invite: Option<String>,

    /// The Join Shared Graph dialog's fields.
    pub join_link: Entity<InputState>,
    pub join_name: Entity<InputState>,
    pub join_error: Option<String>,
    pub joining: bool,
}

/// A server that cannot be reached yet: nobody to list, and every change refused.
pub struct Offline;

/* === Enums === */

/// What someone may do with a shared graph. Links never grant [`Role::Owner`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Owner,
    Editor,
    Viewer,
}

/// When a link stops letting people join.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expiry {
    Never,
    Days(u16),
}

/* === Traits === */

/// The server's sharing for one graph. Every call names the graph by its remote.
pub trait Sharing {
    /// The people and groups who can open the graph.
    fn members(&self, remote: &Remote) -> Result<Vec<Member>, String>;
    /// The graph's live links.
    fn links(&self, remote: &Remote) -> Result<Vec<Link>, String>;
    /// Gives an account or group a role; they still sign in to open the graph.
    fn invite(&mut self, remote: &Remote, account: &str, role: Role) -> Result<(), String>;
    /// Creates a link; people who open it sign in, then join with its role.
    fn create_link(&mut self, remote: &Remote, link: NewLink) -> Result<Link, String>;
    /// Stops a link letting anyone else join.
    fn revoke(&mut self, remote: &Remote, link: &str) -> Result<(), String>;
}

/* === Implementations === */

impl Role {
    pub fn title(self) -> &'static str {
        match self {
            Role::Owner => "Owner",
            Role::Editor => "Editor",
            Role::Viewer => "Viewer",
        }
    }
}

impl fmt::Display for Expiry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Expiry::Never => f.write_str("Never Expires"),
            Expiry::Days(days) => write!(f, "Expires in {days} Days"),
        }
    }
}

impl ShareForm {
    pub fn new(window: &mut Window, cx: &mut Context<Outliner>) -> Self {
        Self {
            invite: cx.new(|cx| InputState::new(window, cx).placeholder("Account or group")),
            invite_role: Role::Editor,
            link: NewLink {
                role: Role::Viewer,
                expiry: Expiry::Never,
                organization_only: false,
            },
            error: None,
            peer_role: PeerRole::Editor,
            peer_days: Some(crate::peers::INVITE_DAYS),
            single_use: true,
            last_invite: None,
            join_link: cx.new(|cx| InputState::new(window, cx).placeholder("kastalia://join/…")),
            join_name: cx.new(|cx| InputState::new(window, cx).placeholder("Your name")),
            join_error: None,
            joining: false,
        }
    }
}

impl Sharing for Offline {
    fn members(&self, _: &Remote) -> Result<Vec<Member>, String> {
        Ok(Vec::new())
    }

    fn links(&self, _: &Remote) -> Result<Vec<Link>, String> {
        Ok(Vec::new())
    }

    fn invite(&mut self, _: &Remote, _: &str, _: Role) -> Result<(), String> {
        Err(NOT_YET.to_owned())
    }

    fn create_link(&mut self, _: &Remote, _: NewLink) -> Result<Link, String> {
        Err(NOT_YET.to_owned())
    }

    fn revoke(&mut self, _: &Remote, _: &str) -> Result<(), String> {
        Err(NOT_YET.to_owned())
    }
}

impl Outliner {
    /// Opens the Share dialog for the open graph.
    pub(crate) fn open_share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.share.error = None;
        self.share.last_invite = None;
        self.share.invite.update(cx, |input, cx| input.set_value("", window, cx));
        let outliner = cx.entity().downgrade();
        let title = format!("Share {}", self.graph_name);
        crate::dialog::open(window, cx, title, move |window, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            entity.update(cx, |this, cx| this.render_share(window, cx)).into_any_element()
        });
    }

    fn render_share(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let palette = self.palette;
        let remote = self.registry.get(&self.graph_name).and_then(|graph| graph.remote.clone());
        let Some(remote) = remote else { return self.render_share_from_this_pc(cx).into_any_element() };
        if remote.auth == Auth::Invite {
            return self.render_shared_with_me(&remote).into_any_element();
        }
        let members = self.sharing.members(&remote).unwrap_or_default();
        let links = self.sharing.links(&remote).unwrap_or_default();
        let invited = !self.share.invite.read(cx).value().trim().is_empty();
        let link = self.share.link;
        let role_button =
            |id: &'static str, role: Role, selected: bool| Button::new(id).label(role.title()).small().outline().selected(selected);
        v_stack()
            .gap_2()
            .text_size(ui(14.))
            .child(div().text_size(ui(13.)).text_color(palette.muted).child(format!("On {} as {}.", remote.url, remote.account)))
            // People
            .child(div().pt_1().child(label("People", &palette)))
            .child(member_row(&remote.account, Role::Owner, false, &palette))
            .children(
                members
                    .iter()
                    .filter(|member| member.account != remote.account)
                    .map(|member| member_row(&member.account, member.role, member.group, &palette)),
            )
            .child(
                h_stack()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.share.invite).small()))
                    .child(role_button("invite-editor", Role::Editor, self.share.invite_role == Role::Editor).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.share.invite_role = Role::Editor;
                            cx.notify();
                        },
                    )))
                    .child(role_button("invite-viewer", Role::Viewer, self.share.invite_role == Role::Viewer).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.share.invite_role = Role::Viewer;
                            cx.notify();
                        },
                    )))
                    .child(
                        Button::new("invite")
                            .label("Invite")
                            .small()
                            .primary()
                            .disabled(!invited)
                            .on_click(cx.listener(|this, _, window, cx| this.invite(window, cx))),
                    ),
            )
            // Links
            .child(div().pt_2().child(label("Links", &palette)))
            .children(links.iter().map(|link| {
                let id = link.id.clone();
                h_stack()
                    .gap_2()
                    .child(icon("link", palette.muted, 14.))
                    .child(div().flex_1().min_w_0().truncate().child(format!(
                        "{} · {} · {} uses",
                        link.role.title(),
                        link.expiry,
                        link.uses
                    )))
                    .child(Button::new(gpui_kit::SharedString::from(format!("revoke-{id}"))).label("Revoke").small().ghost().on_click(
                        cx.listener(move |this, _, _, cx| {
                            let result = this
                                .registry
                                .get(&this.graph_name)
                                .and_then(|graph| graph.remote.clone())
                                .map(|remote| this.sharing.revoke(&remote, &id));
                            this.share.error = result.and_then(Result::err);
                            cx.notify();
                        }),
                    ))
            }))
            .when(links.is_empty(), |stack| stack.child(div().text_size(ui(13.)).text_color(palette.muted).child("No links yet.")))
            .child(
                h_stack()
                    .gap_2()
                    .child(div().w(px(64.)).text_color(palette.muted).child("Role"))
                    .child(Button::new("link-view").label("View").small().outline().selected(link.role == Role::Viewer).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.share.link.role = Role::Viewer;
                            cx.notify();
                        }),
                    ))
                    .child(Button::new("link-edit").label("Edit").small().outline().selected(link.role == Role::Editor).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.share.link.role = Role::Editor;
                            cx.notify();
                        }),
                    )),
            )
            .child(
                h_stack().gap_2().child(div().w(px(64.)).text_color(palette.muted).child("Expires")).children(
                    [
                        ("expiry-never", "Never", Expiry::Never),
                        ("expiry-7", "7 Days", Expiry::Days(7)),
                        ("expiry-30", "30 Days", Expiry::Days(30)),
                    ]
                    .map(|(id, caption, expiry)| {
                        Button::new(id).label(caption).small().outline().selected(link.expiry == expiry).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.share.link.expiry = expiry;
                                cx.notify();
                            },
                        ))
                    }),
                ),
            )
            .child(Checkbox::new("link-organization").label("Only People in My Organization").checked(link.organization_only).on_click(
                cx.listener(|this, checked: &bool, _, cx| {
                    this.share.link.organization_only = *checked;
                    cx.notify();
                }),
            ))
            .child(
                h_stack()
                    .gap_2()
                    .child(div().flex_1().text_size(ui(13.)).text_color(palette.muted).child("Anyone who opens a link signs in first."))
                    .child(Button::new("create-link").label("Create Link").small().primary().on_click(cx.listener(|this, _, _, cx| {
                        let result = this
                            .registry
                            .get(&this.graph_name)
                            .and_then(|graph| graph.remote.clone())
                            .map(|remote| this.sharing.create_link(&remote, this.share.link));
                        this.share.error = match result {
                            Some(Ok(link)) => {
                                crate::clipboard::copy(crate::clipboard::Copy::Text(link.url), cx).ok();
                                this.inform("Link copied.");
                                None
                            }
                            Some(Err(error)) => Some(error),
                            None => None,
                        };
                        cx.notify();
                    }))),
            )
            .when_some(self.share.error.clone(), |stack, error| {
                stack.child(div().text_size(ui(13.)).text_color(palette.danger).child(error))
            })
            .into_any_element()
    }

    /// A local graph: share it from this PC, or manage who it is shared with.
    fn render_share_from_this_pc(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let palette = self.palette;
        let name = self.graph_name.clone();
        let connect =
            Button::new("share-connect").label("Connect to Server").small().ghost().on_click(cx.listener(move |this, _, window, cx| {
                window.close_dialog(cx);
                this.navigate(Route::Graphs, window, cx);
                this.edit_remote(&name, window, cx);
            }));
        let error = self.share.error.clone();
        if self.peers.hosting.is_none() {
            return v_stack()
                .gap_3()
                .text_size(ui(14.))
                .child(div().child(
                    "Share this graph straight from this PC. People you invite get their own copy, can work on it offline, and sync with this PC while it is open.",
                ))
                .child(
                    h_stack()
                        .gap_2()
                        .justify_end()
                        .child(connect)
                        .child(Button::new("share-host").label("Share From This PC").small().primary().on_click(
                            cx.listener(|this, _, window, cx| this.share_from_this_pc(window, cx)),
                        )),
                )
                .when_some(error, |stack, error| stack.child(div().text_size(ui(13.)).text_color(palette.danger).child(error)))
                .into_any_element();
        }
        let store = self.workspace.store();
        let peers = store.peers().unwrap_or_default();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis() as i64);
        let invites: Vec<_> = store
            .invites()
            .unwrap_or_default()
            .into_iter()
            .filter(|invite| !invite.revoked && invite.expires_at.is_none_or(|at| at > now) && invite.uses_left != Some(0))
            .collect();
        let here: Vec<String> = self.peers.here.iter().map(|presence| presence.device.clone()).collect();
        let share = &self.share;
        let role_button = |id: &'static str, role: PeerRole, selected: bool| {
            Button::new(id).label(peer_role_title(role)).small().outline().selected(selected).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.share.peer_role = role;
                    cx.notify();
                },
            ))
        };
        v_stack()
            .gap_2()
            .text_size(ui(14.))
            .child(div().text_size(ui(13.)).text_color(palette.muted).child(format!(
                "Shared from this PC as {}. People sync with it while {} is open here.",
                self.display_name(),
                crate::product!()
            )))
            .child(div().pt_1().child(label("People", &palette)))
            .child(member_row(&format!("{} (You)", self.display_name()), Role::Owner, false, &palette))
            .children(peers.into_iter().map(|peer| {
                let key = peer.key.clone();
                let online = here.contains(&peer.key);
                h_stack()
                    .gap_2()
                    .child(icon("user", if online { palette.accent } else { palette.muted }, 14.))
                    .child(div().flex_1().min_w_0().truncate().child(format!("{}{}", peer.name, if online { " · Here Now" } else { "" })))
                    .child(div().text_size(ui(13.)).text_color(palette.muted).child(peer_role_title(peer.role)))
                    .child(Button::new(gpui_kit::SharedString::from(format!("remove-{key}"))).label("Remove").small().ghost().on_click(
                        cx.listener(move |this, _, _, cx| {
                            if let Err(error) = this.workspace.store_mut().remove_peer(&key) {
                                this.share.error = Some(error.to_string());
                            }
                            cx.notify();
                        }),
                    ))
            }))
            .child(div().pt_2().child(label("Invite", &palette)))
            .child(
                h_stack()
                    .gap_2()
                    .child(div().w(px(64.)).text_color(palette.muted).child("Role"))
                    .child(role_button("peer-editor", PeerRole::Editor, share.peer_role == PeerRole::Editor))
                    .child(role_button("peer-viewer", PeerRole::Viewer, share.peer_role == PeerRole::Viewer)),
            )
            .child(h_stack().gap_2().child(div().w(px(64.)).text_color(palette.muted).child("Expires")).children(
                [("peer-1", "1 Day", Some(1)), ("peer-7", "7 Days", Some(crate::peers::INVITE_DAYS)), ("peer-never", "Never", None)].map(
                    |(id, caption, days)| {
                        Button::new(id).label(caption).small().outline().selected(share.peer_days == days).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.share.peer_days = days;
                                cx.notify();
                            },
                        ))
                    },
                ),
            ))
            .child(
                h_stack()
                    .gap_2()
                    .child(Checkbox::new("peer-single").label("Single Use").checked(share.single_use).on_click(cx.listener(
                        |this, checked: &bool, _, cx| {
                            this.share.single_use = *checked;
                            cx.notify();
                        },
                    )))
                    .child(div().flex_1())
                    .child(Button::new("peer-invite").label("Create Invite").small().primary().on_click(cx.listener(|this, _, _, cx| {
                        let (role, days, single) = (this.share.peer_role, this.share.peer_days, this.share.single_use);
                        match this.create_invite(role, days, single) {
                            Ok(link) => {
                                crate::clipboard::copy(crate::clipboard::Copy::Text(link.clone()), cx).ok();
                                this.share.last_invite = Some(link);
                                this.share.error = None;
                                this.inform("Invite link copied.");
                            }
                            Err(error) => this.share.error = Some(error),
                        }
                        cx.notify();
                    }))),
            )
            .when_some(share.last_invite.clone(), |stack, link| {
                stack.child(
                    h_stack()
                        .gap_2()
                        .child(icon("link", palette.muted, 14.))
                        .child(div().flex_1().min_w_0().truncate().text_size(ui(12.)).text_color(palette.muted).child(link.clone()))
                        .child(Button::new("peer-copy").label("Copy").small().ghost().on_click(cx.listener(move |this, _, _, cx| {
                            crate::clipboard::copy(crate::clipboard::Copy::Text(link.clone()), cx).ok();
                            this.inform("Invite link copied.");
                        }))),
                )
            })
            .children(invites.into_iter().map(|invite| {
                let id = invite.id.clone();
                let expires = match invite.expires_at {
                    None => "Never Expires".to_owned(),
                    Some(at) => format!("Expires in {} Days", ((at - now) / 86_400_000).max(0) + 1),
                };
                let uses = match invite.uses_left {
                    None => "Any Number of Uses".to_owned(),
                    Some(1) => "1 Use Left".to_owned(),
                    Some(left) => format!("{left} Uses Left"),
                };
                h_stack()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(ui(13.))
                            .child(format!("{} · {expires} · {uses}", peer_role_title(invite.role))),
                    )
                    .child(
                        Button::new(gpui_kit::SharedString::from(format!("revoke-invite-{id}"))).label("Revoke").small().ghost().on_click(
                            cx.listener(move |this, _, _, cx| {
                                if let Err(error) = this.workspace.store_mut().revoke_invite(&id) {
                                    this.share.error = Some(error.to_string());
                                }
                                cx.notify();
                            }),
                        ),
                    )
            }))
            .child(
                h_stack().pt_2().gap_2().child(div().flex_1()).child(
                    Button::new("share-stop")
                        .label("Stop Sharing")
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| this.stop_sharing(cx))),
                ),
            )
            .when_some(error, |stack, error| stack.child(div().text_size(ui(13.)).text_color(palette.danger).child(error)))
            .into_any_element()
    }

    /// A graph joined from someone's PC: who shares it, and how it syncs.
    fn render_shared_with_me(&self, remote: &Remote) -> impl IntoElement + use<> {
        let palette = self.palette;
        let host = self.workspace.store().sync_value(kastalia_engine::sync::replica::HOST_NAME_KEY).ok().flatten().unwrap_or_default();
        let role = self.peers.role.map_or("Viewer", peer_role_title);
        let status = self.sharing_line().unwrap_or_else(|| "Not Syncing".into());
        let _ = remote;
        v_stack().gap_2().text_size(ui(14.)).child(div().child(format!("{host} shares this graph with you as {role}."))).child(
            div()
                .text_size(ui(13.))
                .text_color(palette.muted)
                .child(format!("{status}. Your copy stays on this PC; changes sync while {host} is open.")),
        )
    }

    /// Opens the Join Shared Graph dialog.
    pub(crate) fn open_join(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.share.join_error = None;
        let name = self.display_name();
        self.share.join_name.update(cx, |input, cx| input.set_value(name, window, cx));
        self.share.join_link.update(cx, |input, cx| input.set_value("", window, cx));
        let outliner = cx.entity().downgrade();
        crate::dialog::open(window, cx, "Join Shared Graph", move |window, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            entity.update(cx, |this, cx| this.render_join(window, cx)).into_any_element()
        });
    }

    fn render_join(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let palette = self.palette;
        let ready = !self.share.join_link.read(cx).value().trim().is_empty() && !self.share.join_name.read(cx).value().trim().is_empty();
        let joining = self.share.joining;
        v_stack()
            .gap_2()
            .text_size(ui(14.))
            .child(div().child("Paste the invite link someone sent you. You get your own copy of their graph, kept in your Graph Library."))
            .child(div().pt_1().child(label("Invite Link", &palette)))
            .child(Input::new(&self.share.join_link).small())
            .child(div().pt_1().child(label("Your Name", &palette)))
            .child(Input::new(&self.share.join_name).small())
            .child(
                h_stack().pt_1().justify_end().child(
                    Button::new("join")
                        .label(if joining { "Joining…" } else { "Join" })
                        .small()
                        .primary()
                        .disabled(!ready || joining)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let link = this.share.join_link.read(cx).value().trim().to_owned();
                            let name = this.share.join_name.read(cx).value().trim().to_owned();
                            this.join_shared_graph(&link, &name, window, cx);
                        })),
                ),
            )
            .when_some(self.share.join_error.clone(), |stack, error| {
                stack.child(div().text_size(ui(13.)).text_color(palette.danger).child(error))
            })
    }

    pub(crate) fn invite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let account = self.share.invite.read(cx).value().trim().to_owned();
        let Some(remote) = self.registry.get(&self.graph_name).and_then(|graph| graph.remote.clone()) else { return };
        match self.sharing.invite(&remote, &account, self.share.invite_role) {
            Ok(()) => {
                self.share.error = None;
                self.share.invite.update(cx, |input, cx| input.set_value("", window, cx));
            }
            Err(error) => self.share.error = Some(error),
        }
        cx.notify();
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn peer_role_title(role: PeerRole) -> &'static str {
    match role {
        PeerRole::Owner => "Owner",
        PeerRole::Editor => "Editor",
        PeerRole::Viewer => "Viewer",
    }
}

fn member_row(account: &str, role: Role, group: bool, palette: &crate::theme::Palette) -> impl IntoElement + use<> {
    h_stack()
        .gap_2()
        .child(icon(if group { "users" } else { "user" }, palette.muted, 14.))
        .child(div().flex_1().min_w_0().truncate().child(account.to_owned()))
        .child(div().text_size(ui(13.)).font_weight(FontWeight::MEDIUM).text_color(palette.muted).child(role.title()))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn offline_sharing_lists_nobody_and_refuses_changes() {
        let remote = Remote {
            url: "https://notes.example".into(),
            account: "dana".into(),
            auth: kastalia_registry::Auth::Password,
        };
        let mut sharing = Offline;
        assert!(sharing.members(&remote).unwrap().is_empty());
        let link = NewLink {
            role: Role::Viewer,
            expiry: Expiry::Days(7),
            organization_only: true,
        };
        assert_eq!(sharing.create_link(&remote, link).unwrap_err(), NOT_YET);
        assert_eq!(Expiry::Days(7).to_string(), "Expires in 7 Days");
    }
}
