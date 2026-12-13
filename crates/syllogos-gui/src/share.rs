/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Sharing a graph: who can open it and the links that let people join.
//!
//! Sharing lives on a Syllogos server. [`Sharing`] is the client's view of it; until the server and
//! its client exist, [`Offline`] answers every change with [`NOT_YET`], so the dialog is laid out
//! and ready to wire.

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
use syllogos_registry::Remote;

// Local Imports
use crate::app::{Outliner, Route};
use crate::components::{h_stack, icon, label, v_stack};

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
        let Some(remote) = remote else {
            let name = self.graph_name.clone();
            return v_stack()
                .gap_3()
                .text_size(px(14.))
                .child(div().child(concat!(
                    "This graph is only on this device. Connect it to a ",
                    crate::product!(),
                    " server to invite people or create links."
                )))
                .child(h_stack().justify_end().child(Button::new("share-connect").label("Connect to Server").small().primary().on_click(
                    cx.listener(move |this, _, window, cx| {
                        window.close_dialog(cx);
                        this.navigate(Route::Graphs, window, cx);
                        this.edit_remote(&name, window, cx);
                    }),
                )))
                .into_any_element();
        };
        let members = self.sharing.members(&remote).unwrap_or_default();
        let links = self.sharing.links(&remote).unwrap_or_default();
        let invited = !self.share.invite.read(cx).value().trim().is_empty();
        let link = self.share.link;
        let role_button =
            |id: &'static str, role: Role, selected: bool| Button::new(id).label(role.title()).small().outline().selected(selected);
        v_stack()
            .gap_2()
            .text_size(px(14.))
            .child(div().text_size(px(13.)).text_color(palette.muted).child(format!("On {} as {}.", remote.url, remote.account)))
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
            .when(links.is_empty(), |stack| stack.child(div().text_size(px(13.)).text_color(palette.muted).child("No links yet.")))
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
                    .child(div().flex_1().text_size(px(13.)).text_color(palette.muted).child("Anyone who opens a link signs in first."))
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
                stack.child(div().text_size(px(13.)).text_color(palette.danger).child(error))
            })
            .into_any_element()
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

fn member_row(account: &str, role: Role, group: bool, palette: &crate::theme::Palette) -> impl IntoElement + use<> {
    h_stack()
        .gap_2()
        .child(icon(if group { "users" } else { "user" }, palette.muted, 14.))
        .child(div().flex_1().min_w_0().truncate().child(account.to_owned()))
        .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(palette.muted).child(role.title()))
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
            auth: syllogos_registry::Auth::Password,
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
