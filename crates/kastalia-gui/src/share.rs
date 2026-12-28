/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Sharing a graph: who can open it, and the links that let people in.
//
// Every share goes through a server. A graph on a server is shared there; a local graph is shared from
// This Device, whose own server the app runs (`crate::peers`). Either way the graph's owner signs the list of
// people and links, and hands out links, `kastalia://connect/<server>#<secret>`, that people open with
// File > Add Server…, and tokens in the same form, with which machines such as CI jobs open it.

/* === Imports === */

// Standard Library Imports
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ClipboardItem, Context, Entity, IntoElement, SharedString, WeakEntity, Window, div, px};
use kastalia_crypto::link::LinkSecret;
use kastalia_engine::sync::sharing::{
    self, Change, MACHINE_DAYS, MOST_MACHINE_DAYS, NewLink, NewMachine, OpenLink, Person, Pin, Pins, Shared,
};
use kastalia_engine::sync::{Role, ShareLink, pin_at};
use kastalia_registry::Auth;
use kastalia_runtime::LinkState as _;

// Local Imports
use crate::app::Outliner;
use crate::components::{LIST_ROW, ListRow, LongList, h_stack, icon, label, v_stack};
use crate::connect::{Attempt, ServerSession};
use crate::server_settings::{link_detail, ms, now, role_name, until};
use crate::theme::{mono_family, ui};

/* === Constants === */

/// How long a new share link lasts unless the person picks another expiry, in days.
pub const LINK_DAYS: u32 = 7;

/// How many people and links show before their lists scroll.
const VISIBLE_PEOPLE: usize = 5;
const VISIBLE_LINKS: usize = 3;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/* === Structs === */

/// The Share dialog's own fields, kept by the outliner between frames.
pub struct ShareForm {
    selected: Option<(String, String)>,
    /// The next link: its role, how many days it lasts, and whether one person can use it.
    pub role: Role,
    pub days: u32,
    pub single_use: bool,

    /// Whether the next one is a token for a machine instead, and what to call the machine.
    machine: bool,
    machine_name: Option<Entity<InputState>>,

    /// The latest link or token, shown until the dialog closes.
    pub last_link: Option<String>,

    /// Who and what the graph is shared with, once the server has said it.
    people: Rc<Vec<Person>>,
    links: Rc<Vec<OpenLink>>,
    mine: Option<Role>,

    /// The number to compare with the graph's owner, whose keys changed without their Recovery Phrase.
    owner_number: Option<String>,

    /// The person or link whose Remove was pressed once and waits for a second press.
    arming: Option<String>,
    pub(crate) attempt: Attempt,
}

/// The server that shares the open graph, This Device or another.
struct Target {
    session: ServerSession,
    graph: String,

    /// The address share links name, where others reach the server; `None` until This Device's
    /// tunnel is open.
    public: Option<String>,
}

/// What came of asking the server about the graph.
enum Answer {
    Shared(Box<Shared>),

    /// The owner's keys changed, and this is the number to compare with them.
    CheckOwner(String),
}

/* === Implementations === */

impl Default for ShareForm {
    fn default() -> Self {
        Self {
            selected: None,
            role: Role::Editor,
            days: LINK_DAYS,
            single_use: true,
            machine: false,
            machine_name: None,
            last_link: None,
            people: Rc::default(),
            links: Rc::default(),
            mine: None,
            owner_number: None,
            arming: None,
            attempt: Attempt::default(),
        }
    }
}

impl Target {
    /// What the server says about the graph now, after `change` when there is one. The owner's device
    /// also takes in whoever joined meanwhile. Returns how many links ended with the change, too.
    async fn ask(self, pins: Pins, change: Option<Change>) -> kastalia_engine::Result<(Answer, usize)> {
        let (address, identity, graph) = (self.session.address(), &self.session.identity, self.graph.as_str());
        let ended = match &change {
            Some(change) => sharing::change(&address, identity, graph, &pins, change).await?,
            None => 0,
        };
        let shared = match sharing::read(&address, identity, graph, pins.get(graph), &[]).await {
            Ok(shared) if shared.role == Role::Owner => sharing::settle(&address, identity, graph, pins.get(graph), &[]).await?,
            Ok(shared) => shared,
            Err(kastalia_engine::Error::Unconfirmed(who)) => {
                let number = sharing::owner_number(&address, identity, graph, pins.get(graph)).await?;
                let number = number.ok_or(kastalia_engine::Error::Unconfirmed(who))?;
                return Ok((Answer::CheckOwner(number), ended));
            }
            Err(error) => return Err(error),
        };
        Ok((Answer::Shared(Box::new(shared)), ended))
    }
}

impl Outliner {
    /// Opens the Share dialog for the open graph.
    pub(crate) fn open_share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.share.attempt.give_up();
        self.share = ShareForm {
            attempt: std::mem::take(&mut self.share.attempt),
            machine_name: Some(cx.new(|cx| InputState::new(window, cx).placeholder("Such as Nightly Tests"))),
            ..ShareForm::default()
        };
        self.load_people(window, cx);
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
        let graph = self.workspace.store().graph_id().to_string();
        if let Some(remote) = self.share_remote().filter(|remote| remote.auth == Auth::Token) {
            crate::policy::get().server(&remote.url)?;
            let session = self
                .account_session(&remote.url, &remote.account)
                .ok_or("This device is not connected to this graph's server. Press Reconnect on the Graphs page first.")?;
            return Ok(Some(Target {
                public: Some(session.url.clone()),
                session,
                graph,
            }));
        }
        if !self.peers.shares_here() {
            return Ok(None);
        }
        Ok(Some(Target {
            public: self.peers.tunnel_url().map(str::to_owned),
            session: self.this_device().ok_or("This device's server is not running.")?,
            graph,
        }))
    }

    /// Asks the server who the open graph is shared with.
    pub(crate) fn load_people(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_sharing(None, window, cx, |_, _, _| {});
    }

    /// Changes who may open the graph when there is a `change`, shows who may then, and hands `done`
    /// how many links ended with it.
    fn ask_sharing(
        &mut self, change: Option<Change>, window: &mut Window, cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, usize, &mut Context<Self>) + 'static,
    ) {
        self.share.arming = None;
        let target = match self.share_target() {
            Ok(Some(target)) => target,
            Ok(None) => return cx.notify(),
            Err(error) => {
                self.share.attempt.error = Some(error);
                return cx.notify();
            }
        };
        let changes = change.is_some();
        let database = self.workspace.path().map(Path::to_path_buf);
        let asking = async move {
            let ((url, account), graph) = (target.session.link(), target.graph.clone());
            let pin = tokio::task::spawn_blocking(move || pin_at(&database?, &url, &account).ok().flatten());
            let pins: Pins = pin.await.ok().flatten().map(|pin| (graph, pin)).into_iter().collect();
            target.ask(pins, change).await
        };
        self.attempt(
            |this| &mut this.share.attempt,
            asking,
            window,
            cx,
            move |this, (answer, ended), _, cx| {
                match answer {
                    Answer::Shared(shared) => {
                        let Shared { people, links, role, .. } = *shared;
                        (this.share.people, this.share.links) = (Rc::new(people), Rc::new(links));
                        (this.share.mine, this.share.owner_number) = (Some(role), None);
                    }
                    Answer::CheckOwner(number) => this.share.owner_number = Some(number),
                }
                if changes {
                    this.forget_server_list();
                }
                done(this, ended, cx);
            },
        );
    }

    /// Makes a share link for the open graph, or a machine's token, and copies it.
    fn create_share_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let machine = self.share.machine.then(|| {
            let name = self.share.machine_name.as_ref().map(|name| name.read(cx).value().trim().to_owned()).unwrap_or_default();
            match name.as_str() {
                "" => Err("Name the machine first, so that you find it in the list later.".to_owned()),
                name if self.share.people.iter().any(|person| person.name.eq_ignore_ascii_case(name)) => {
                    Err(format!("{name} is on the list already. Choose another name, or remove that one first."))
                }
                _ => Ok(name),
            }
        });
        let machine = match machine.transpose() {
            Ok(machine) => machine,
            Err(error) => {
                self.share.attempt.error = Some(error);
                return cx.notify();
            }
        };
        let made = self.share_target().and_then(|target| {
            let Some(target) = target else { return Ok(None) };
            let public = target.public.ok_or("Still getting online. Try again in a moment.")?;
            crate::policy::get().server(&public)?;
            let secret = LinkSecret::generate(target.session.identity.keys.account).map_err(|error| error.to_string())?;
            Ok(Some(ShareLink { url: public, secret }))
        });
        let link = match made {
            Ok(Some(link)) => link,
            Ok(None) => return,
            Err(error) => {
                self.share.attempt.error = Some(error);
                return cx.notify();
            }
        };
        let expires_at = now() as i64 * 1000 + i64::from(self.share.days) * DAY.as_millis() as i64;
        let (secret, role, is_machine) = (link.secret.clone(), self.share.role, machine.is_some());
        let change = match machine {
            Some(name) => Change {
                new_machine: Some(NewMachine { secret, name, role, expires_at }),
                ..Change::default()
            },
            None => Change {
                new_link: Some(NewLink {
                    secret,
                    role,
                    expires_at,
                    uses: self.share.single_use.then_some(1),
                }),
                ..Change::default()
            },
        };
        self.ask_sharing(Some(change), window, cx, move |this, _, cx| {
            let link = link.to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
            this.share.last_link = Some(link);
            // Either One Carries What Opens the Graph, So Whoever Holds It Can Read It.
            this.inform(match is_machine {
                true => "Token copied. Anyone with it can read the graph, so keep it as a secret.",
                false => "Share link copied. Anyone with it can read the graph, so send it privately.",
            });
        });
    }

    /// Stops sharing the open graph with `account`, on the second press of Remove.
    fn remove_person(&mut self, account: String, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.arm_share(&account, cx) {
            return;
        }
        let name = name.to_owned();
        let change = Change {
            remove: vec![account],
            ..Change::default()
        };
        self.ask_sharing(Some(change), window, cx, move |this, ended, _| {
            this.inform(match ended {
                0 => format!("Removed {name}. The graph has a new key, so nothing new reaches them."),
                _ => format!("Removed {name} and ended the share link they joined with. The graph has a new key."),
            });
        });
    }

    fn end_share_link(&mut self, link: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.arm_share(&link, cx) {
            return;
        }
        let change = Change {
            end_links: vec![link],
            ..Change::default()
        };
        self.ask_sharing(Some(change), window, cx, |this, _, _| {
            this.share.last_link = None;
            this.inform("The share link no longer works.");
        });
    }

    /// Whether `id`'s button was pressed before; the first press only asks for the second.
    fn arm_share(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let armed = self.share.arming.as_deref() == Some(id);
        self.share.arming = (!armed).then(|| id.to_owned());
        cx.notify();
        armed
    }

    fn set_person_role(&mut self, account: String, role: Role, window: &mut Window, cx: &mut Context<Self>) {
        let change = Change {
            roles: vec![(account, role)],
            ..Change::default()
        };
        self.ask_sharing(Some(change), window, cx, |_, _, _| {});
    }

    /// Trusts someone's new keys once the person compared the number with them.
    fn confirm_person(&mut self, account: String, window: &mut Window, cx: &mut Context<Self>) {
        let change = Change {
            confirm: vec![account],
            ..Change::default()
        };
        self.ask_sharing(Some(change), window, cx, |_, _, _| {});
    }

    /// Trusts the new keys of the graph's owner once the person compared the number with them.
    fn confirm_owner(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(Some(Target { session, graph, .. })) = self.share_target() else { return };
        let link = self.peers.link_of(&session.url, &session.account);
        let pin = link.and_then(|link| self.workspace.store().pin(link).ok().flatten()).and_then(|pin| Pin::from_bytes(&pin));
        let trusting = async move { sharing::trust_owner(&session.address(), &session.identity, &graph, pin.as_ref()).await };
        self.attempt(
            |this| &mut this.share.attempt,
            trusting,
            window,
            cx,
            move |this, pin, window, cx| {
                if let Some(link) = link
                    && let Err(error) = this.workspace.store_mut().set_pin(link, &pin.to_bytes())
                {
                    this.share.attempt.error = Some(error.to_string());
                    return;
                }
                this.share.owner_number = None;
                this.connect_peers(window, cx);
                this.load_people(window, cx);
            },
        );
    }

    fn render_share(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let palette = self.palette;
        let remote = self.share_remote();
        if remote.as_ref().is_some_and(|remote| remote.auth == Auth::Invite) {
            return div()
                .text_size(ui(14.))
                .child(format!(
                    "This graph was joined from someone's PC with an older version of {}. Ask them for a share link, then open it with File > Add Server…",
                    crate::pack::label()
                ))
                .into_any_element();
        }
        let local = remote.is_none();
        if local && !self.peers.shares_here() {
            return self.render_share_intro(cx).into_any_element();
        }
        let share = &self.share;
        let caption = match &remote {
            Some(remote) => format!("On {} as {}.", remote.url, remote.who()),
            None => {
                format!(
                    "Shared from this device as {}. People sync with it while {} is open here.",
                    self.display_name(),
                    crate::pack::label()
                )
            }
        };
        let error = share.attempt.error.clone();
        let body = v_stack()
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
                        .disabled(share.attempt.busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.share = ShareForm {
                                selected: Some(key.clone()),
                                attempt: std::mem::take(&mut this.share.attempt),
                                machine_name: this.share.machine_name.take(),
                                ..ShareForm::default()
                            };
                            this.load_people(window, cx);
                        }))
                }))
            })
            .children(share.owner_number.clone().map(|number| self.render_check("the graph's owner", number, None, cx)))
            .child(div().pt_1().child(label("People", &palette)))
            .child(self.render_people(&cx.entity()))
            .children(share.people.iter().filter_map(|person| {
                let number = person.unconfirmed.clone().filter(|_| share.mine == Some(Role::Owner))?;
                Some(self.render_check(&person.name, number, Some(person.account.clone()), cx))
            }));
        let body = match share.mine {
            Some(Role::Owner) => self.render_new_link(body, local, cx),
            Some(_) => body.child(div().text_size(ui(13.)).text_color(palette.muted).child("Only the graph's owner can share it.")),
            None => body,
        };
        body.when(local, |stack| {
            stack.child(
                h_stack().pt_2().gap_2().child(div().flex_1()).child(
                    Button::new("share-stop")
                        .label("Stop Sharing")
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, window, cx| this.stop_sharing(window, cx))),
                ),
            )
        })
        .when_some(error, |stack, error| stack.child(div().text_size(ui(13.)).text_color(palette.danger).child(error)))
        .into_any_element()
    }

    /// Everyone who may open the graph, with their roles, which its owner can change.
    fn render_people(&self, entity: &Entity<Self>) -> impl IntoElement + use<> {
        let share = &self.share;
        let (people, busy, arming) = (Rc::clone(&share.people), share.attempt.busy, share.arming.clone());
        let owner = share.mine == Some(Role::Owner);
        let here: Vec<String> = self.peers.here.iter().filter(|presence| presence.online).map(|presence| presence.name.clone()).collect();
        let (palette, outliner, now) = (self.palette, entity.downgrade(), now());
        LongList::new("share-people", people.len(), LIST_ROW, move |range, _, _| {
            range
                .map(|index| {
                    let person = &people[index];
                    let present = !person.you && here.contains(&person.name);
                    let row = ListRow::new(index, if person.you { format!("{} (You)", person.name) } else { person.name.clone() }).leading(
                        icon(if person.machine { "bot" } else { "user" }, if present { palette.accent } else { palette.muted }, 14.),
                    );
                    let row = if present { row.badge("Here Now") } else { row };
                    let row = if person.machine { row.detail(machine_detail(now, person, owner)) } else { row };
                    match owner && !person.you {
                        true => person_controls(row, index, person, busy, arming.as_deref(), &outliner),
                        false => row.trailing(role_text(person.role, palette.muted)).into_any_element(),
                    }
                })
                .collect()
        })
        .visible(VISIBLE_PEOPLE)
        .empty(if busy { "Loading…" } else { "Nobody to show." })
    }

    /// Asks the person to compare a number with someone whose keys changed without their Recovery
    /// Phrase: `account` on the graph, or its owner when there is none.
    fn render_check(&self, name: &str, number: String, account: Option<String>, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let id = SharedString::from(format!("share-check-{}", account.as_deref().unwrap_or("owner")));
        v_stack()
            .gap_1()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(palette.danger)
            .child(div().child(format!(
                "The keys of {name} changed without their Recovery Phrase. Call them, and compare this number with the one in their Settings > Server."
            )))
            .child(
                h_stack()
                    .gap_2()
                    .child(div().flex_1().font_family(mono_family()).child(number))
                    .child(Button::new(id).label("It Matches").small().outline().disabled(self.share.attempt.busy).on_click(cx.listener(
                        move |this, _, window, cx| match account.clone() {
                            Some(account) => this.confirm_person(account, window, cx),
                            None => this.confirm_owner(window, cx),
                        },
                    ))),
            )
            .into_any_element()
    }

    /// The open share links and the fields of the next one.
    fn render_new_link(&self, body: gpui_kit::Div, local: bool, cx: &mut Context<Self>) -> gpui_kit::Div {
        let palette = self.palette;
        let share = &self.share;
        let online = !local || self.peers.tunnel_url().is_some();
        let links = {
            let (links, busy, arming) = (Rc::clone(&share.links), share.attempt.busy, share.arming.clone());
            let (now, outliner) = (now(), cx.entity().downgrade());
            LongList::new("share-links", links.len(), LIST_ROW, move |range, _, _| {
                range
                    .map(|index| {
                        let link = &links[index];
                        let armed = arming.as_deref() == Some(link.id.as_str());
                        let (outliner, id) = (outliner.clone(), link.id.clone());
                        let end = Button::new(("share-link-end", index))
                            .label(if armed { "Confirm End Link" } else { "End Link" })
                            .small()
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                let id = id.clone();
                                outliner.update(cx, |this, cx| this.end_share_link(id, window, cx)).ok();
                            });
                        let made = crate::updates::ago(now, ms(link.created_at));
                        ListRow::new(index, format!("Made {made}"))
                            .detail(link_detail(now, link))
                            .trailing(if armed { end.danger() } else { end.ghost() })
                            .into_any_element()
                    })
                    .collect()
            })
            .visible(VISIBLE_LINKS)
        };
        let role_button = |id: &'static str, role: Role| {
            Button::new(id).label(role_name(role)).small().outline().selected(share.role == role).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.share.role = role;
                    cx.notify();
                },
            ))
        };
        let create_label = match (online, share.attempt.busy) {
            (false, _) => "Getting Online…",
            (true, true) => "Working…",
            (true, false) if share.machine => "Create Token",
            (true, false) => "Create Link",
        };
        let kind_button = |id: &'static str, caption: &'static str, machine: bool| {
            Button::new(id).label(caption).small().outline().selected(share.machine == machine).on_click(cx.listener(
                move |this, _, _, cx| {
                    if this.share.machine != machine {
                        this.share.days = if machine { MACHINE_DAYS } else { LINK_DAYS };
                    }
                    this.share.machine = machine;
                    this.share.last_link = None;
                    cx.notify();
                },
            ))
        };
        let expiries = match share.machine {
            true => [("share-30", "30 Days", 30), ("share-90", "90 Days", MACHINE_DAYS), ("share-365", "1 Year", MOST_MACHINE_DAYS)],
            false => [("share-1", "1 Day", 1), ("share-7", "7 Days", LINK_DAYS), ("share-30", "30 Days", 30)],
        };
        let row = |caption: &'static str| h_stack().gap_2().child(div().w(px(64.)).text_color(palette.muted).child(caption));
        body.when(!share.links.is_empty(), |stack| stack.child(div().pt_2().child(label("Open Share Links", &palette))).child(links))
            .child(div().pt_2().child(label("Share With", &palette)))
            .child(row("For").child(kind_button("share-person", "Person", false)).child(kind_button("share-machine", "Machine", true)))
            .when_some(share.machine_name.as_ref().filter(|_| share.machine), |stack, name| {
                stack.child(row("Name").child(div().flex_1().child(Input::new(name).small())))
            })
            .child(row("Role").child(role_button("share-editor", Role::Editor)).child(role_button("share-viewer", Role::Viewer)))
            .child(row("Expires").children(expiries.map(|(id, caption, days)| {
                Button::new(id).label(caption).small().outline().selected(share.days == days).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.share.days = days;
                        cx.notify();
                    },
                ))
            })))
            .child(
                h_stack()
                    .gap_2()
                    .when(!share.machine, |stack| {
                        stack.child(Checkbox::new("share-single").label("Single Use").checked(share.single_use).on_click(cx.listener(
                            |this, checked: &bool, _, cx| {
                                this.share.single_use = *checked;
                                cx.notify();
                            },
                        )))
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new("share-create")
                            .label(create_label)
                            .small()
                            .primary()
                            .disabled(!online || share.attempt.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.create_share_link(window, cx))),
                    ),
            )
            .child(div().text_size(ui(13.)).text_color(palette.muted).child(match share.machine {
                true => "For a script or CI job. It gets a token, shown once, that goes into KASTALIA_TOKEN.",
                false => "People open the link with File > Add Server…",
            }))
            .when_some(share.last_link.clone(), |stack, link| {
                stack.child(
                    h_stack()
                        .gap_2()
                        .child(icon("link", palette.muted, 14.))
                        .child(div().flex_1().min_w_0().truncate().text_size(ui(12.)).text_color(palette.muted).child(link.clone()))
                        .child(Button::new("share-copy").label("Copy").small().ghost().on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
                            this.inform(if this.share.machine { "Token copied." } else { "Share link copied." });
                        }))),
                )
            })
    }

    /// A local graph nobody shares yet: share it from this device, or move it to a server.
    fn render_share_intro(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let palette = self.palette;
        v_stack()
            .gap_3()
            .text_size(ui(14.))
            .child(div().child(
                "Share this graph straight from this device. People you send a link get their own copy, can work on it offline, and sync with this device while it is open.",
            ))
            .child(
                h_stack()
                    .gap_2()
                    .justify_end()
                    .child(Button::new("share-publish").label("Publish to Server…").small().ghost().on_click(cx.listener(
                        |this, _, window, cx| {
                            window.close_dialog(cx);
                            let name = this.graph_name.clone();
                            this.open_publish(&name, window, cx);
                        },
                    )))
                    .child(
                        Button::new("share-host")
                            .label("Share From This Device")
                            .small()
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| this.share_from_this_pc(window, cx))),
                    ),
            )
            .when_some(self.share.attempt.error.clone(), |stack, error| {
                stack.child(div().text_size(ui(13.)).text_color(palette.danger).child(error))
            })
    }
}

/* === Private Functions === */

fn role_text(role: Role, color: gpui_kit::Hsla) -> gpui_kit::Div {
    div().text_size(ui(13.)).text_color(color).child(role_name(role))
}

/// What a machine's row says under its name: for the graph's owner also when it last ran.
fn machine_detail(now: u64, machine: &Person, owner: bool) -> String {
    let expires = machine.expires_at.map(|at| format!("expires {}", until(now, ms(at)))).unwrap_or_default();
    match machine.last_used_at {
        _ if !owner => format!("Machine · {expires}"),
        Some(at) => format!("Machine · last run {} · {expires}", crate::updates::ago(now, ms(at))),
        None => format!("Machine · never ran · {expires}"),
    }
}

/// The end of someone's row for the graph's owner: a menu with their role, and Remove.
fn person_controls(
    row: ListRow, index: usize, person: &Person, busy: bool, arming: Option<&str>, outliner: &WeakEntity<Outliner>,
) -> AnyElement {
    let role = {
        let (outliner, account, current) = (outliner.clone(), person.account.clone(), person.role);
        Button::new(("share-role", index)).label(role_name(current)).small().ghost().dropdown_caret(true).disabled(busy).dropdown_menu(
            move |menu, _, _| {
                [Role::Editor, Role::Viewer].into_iter().fold(menu, |menu, role| {
                    let (outliner, account) = (outliner.clone(), account.clone());
                    menu.item(PopupMenuItem::new(role_name(role)).checked(role == current).on_click(
                        move |_, window: &mut Window, cx: &mut App| {
                            let account = account.clone();
                            outliner.update(cx, |this, cx| this.set_person_role(account, role, window, cx)).ok();
                        },
                    ))
                })
            },
        )
    };
    let armed = arming == Some(person.account.as_str());
    let remove = {
        let (outliner, account, name) = (outliner.clone(), person.account.clone(), person.name.clone());
        Button::new(("share-remove", index)).label(if armed { "Confirm Remove" } else { "Remove" }).small().disabled(busy).on_click(
            move |_, window, cx| {
                let account = account.clone();
                outliner.update(cx, |this, cx| this.remove_person(account, &name, window, cx)).ok();
            },
        )
    };
    row.trailing(role).trailing(if armed { remove.danger() } else { remove.ghost() }).into_any_element()
}
