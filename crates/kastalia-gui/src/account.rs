/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The dialogs that look after a server account: letting another device in, the list of devices,
// reporting one as lost, a new Recovery Phrase, inviting people to the server, logging out and
// deleting the account. Settings > Server opens them.

/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use kastalia_crypto::phrase::RecoveryPhrase;
use kastalia_engine::sync::account::{self, Asking, Device, NewKeys};
use kastalia_engine::sync::sharing::{self, Pins};
use kastalia_engine::sync::{pin_at, unsent};
use kastalia_registry::identity_key;

// Local Imports
use crate::app::Outliner;
use crate::components::{LIST_ROW, ListRow, LongList, h_stack, label, v_stack};
use crate::connect::{Attempt, ServerSession};
use crate::dialog::{Confirm, Form};
use crate::phrase::{Keep, words_field};
use crate::server_settings::{ms, now, until};
use crate::theme::{mono_family, ui};

/* === Constants === */

/// How many devices the list shows before it scrolls.
const VISIBLE_DEVICES: usize = 6;

/* === Structs === */

/// What an account's dialogs show and what their fields hold. One is open at a time.
pub(crate) struct AccountForm {
    /// The account at hand, by url and account id.
    key: (String, String),
    code: Entity<InputState>,
    words: Entity<InputState>,

    /// The first or second of a dialog's two choices.
    second: bool,
    attempt: Attempt,

    /// The device whose code was right, waiting for a yes or no.
    asking: Option<Asking>,
    devices: Rc<Vec<Device>>,

    /// The device whose Log Out was pressed once and waits for a second press.
    arming: Option<String>,

    /// The device to report as lost, by id and name.
    lost: Option<(String, String)>,

    /// How many changes this device has that the server does not.
    unsent: i64,

    /// Whether Add a Device opened by itself, because a device logged in and shows a code.
    pub(crate) asked_for: bool,

    /// A new invite to the server and when it expires.
    invite: Option<(String, i64)>,
}

/* === Implementations === */

impl AccountForm {
    pub(crate) fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            key: Default::default(),
            code: cx.new(|cx| InputState::new(window, cx).placeholder("WDJB-MJHT")),
            words: words_field(window, cx),
            second: false,
            attempt: Attempt::default(),
            asking: None,
            devices: Rc::default(),
            arming: None,
            lost: None,
            unsent: 0,
            asked_for: false,
            invite: None,
        }
    }
}

impl Outliner {
    /// Starts a dialog about the account `account` on `url`, with nothing left of the last one.
    fn begin_account(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        let form = &mut self.account;
        form.key = (url.to_owned(), account.to_owned());
        form.attempt.give_up();
        (form.second, form.unsent, form.asked_for) = (false, 0, false);
        (form.asking, form.arming, form.lost, form.invite) = (None, None, None, None);
        form.devices = Rc::default();
        for field in [&form.code, &form.words] {
            field.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.keep = None;
    }

    /// Forgets what the dialog held, words included, and drops the answer to what it waited for.
    fn leave_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.account.attempt.give_up();
        self.account.asked_for = false;
        self.account.words.update(cx, |input, cx| input.set_value("", window, cx));
        self.keep = None;
        // A Device Left Without an Answer Would Wait Until Its Code Expires.
        if let Some(asking) = self.account.asking.take()
            && let Ok(runtime) = crate::service::runtime()
        {
            runtime.spawn(async move {
                if let Err(error) = asking.refuse().await {
                    tracing::debug!(%error, "cannot turn a device away");
                }
            });
        }
    }

    /// The account at hand as a session, or why it has none.
    fn account_at_hand(&mut self) -> Option<ServerSession> {
        let (url, account) = self.account.key.clone();
        let session = self.account_session(&url, &account);
        if session.is_none() {
            self.account.attempt.error = Some(crate::connect::SIGNED_OUT.into());
        }
        session
    }

    fn account_server(&self) -> String {
        let (url, account) = &self.account.key;
        self.registry.server(url, account).map_or_else(|| url.clone(), |server| server.label().to_owned())
    }

    fn account_call<T: Send + 'static>(
        &mut self, call: impl Future<Output = kastalia_engine::Result<T>> + Send + 'static, window: &mut Window, cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.attempt(|this| &mut this.account.attempt, call, window, cx, done);
    }

    /// Opens a form about the account at hand, which stays open until its action succeeds.
    fn open_account_form(
        title: impl Fn(&Self) -> SharedString + 'static, body: impl Fn(&Self, WeakEntity<Self>, &App) -> AnyElement + 'static,
        confirm: impl Fn(&Self, &App) -> Option<Confirm> + 'static, run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        let outliner = cx.entity().downgrade();
        let (titled, built, confirmed, dismissed) = (outliner.clone(), outliner.clone(), outliner.clone(), outliner.clone());
        let held = outliner.clone();
        Form::new("", move |window, cx| {
            outliner
                .update(cx, |this, cx| {
                    this.account.attempt.error = None;
                    run(this, window, cx);
                    cx.notify();
                })
                .ok();
        })
        .title(move |cx| titled.upgrade().map(|this| title(this.read(cx))).unwrap_or_default())
        .body(move |_, cx| {
            let Some(entity) = built.upgrade() else { return div().into_any_element() };
            let this = entity.read(cx);
            let error = this.account.attempt.error.clone();
            v_stack()
                .gap_3()
                .text_size(ui(14.))
                .child(body(this, built.clone(), cx))
                .children(error.map(|error| div().text_size(ui(13.)).text_color(this.palette.danger).child(error)))
                .into_any_element()
        })
        .confirm(move |cx| {
            let this = confirmed.upgrade()?;
            let this = this.read(cx);
            let confirm = confirm(this, cx)?;
            let enabled = confirm.enabled && !this.account.attempt.busy;
            Some(confirm.enabled(enabled))
        })
        .hold(move |cx| held.upgrade().is_some_and(|this| this.read(cx).keep.is_some()))
        .on_dismiss(move |window, cx| {
            dismissed.update(cx, |this, cx| this.leave_account(window, cx)).ok();
        })
        .keep_open()
        .open(window, cx);
    }

    /// Closes the dialog once its action is done, saying `notice`.
    fn end_account_form(&mut self, notice: String, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_account(window, cx);
        window.close_dialog(cx);
        self.inform(notice);
    }

    fn account_note(&self, text: impl Into<SharedString>) -> Div {
        div().text_size(ui(13.)).text_color(self.palette.muted).child(text.into())
    }

    /// Two ways to do something, each with what it means.
    fn account_choice(
        &self, outliner: WeakEntity<Self>, choices: [(&'static str, String); 2],
        chosen: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> RadioGroup {
        let options = choices.into_iter().enumerate().map(|(index, (title, text))| {
            // The Radio's Text Column Is as Wide as the Radio, Beside Its Indicator, So the Text Leaves That Room.
            Radio::new(("account-choice", index)).w_full().label(title).child(self.account_note(text).pr_6())
        });
        RadioGroup::vertical("account-choices").selected_index(Some(usize::from(self.account.second))).children(options).on_click(
            move |index, window, cx| {
                let second = *index == 1;
                outliner
                    .update(cx, |this, cx| {
                        this.account.second = second;
                        chosen(this, window, cx);
                        cx.notify();
                    })
                    .ok();
            },
        )
    }

    /// Lets another device into the account: types the code it shows, then says yes to its name.
    pub(crate) fn open_add_device(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_account(url, account, window, cx);
        Self::open_account_form(
            |this| match &this.account.asking {
                Some(asking) => format!("Add “{}”?", asking.name).into(),
                None => "Add a Device".into(),
            },
            |this, _, _| {
                match &this.account.asking {
                Some(_) => v_stack()
                    .gap_2()
                    .child(div().child("Only add it if it is in front of you."))
                    .child(this.account_note("It will open every graph of this account."))
                    .into_any_element(),
                None => v_stack()
                    .gap_2()
                    .child(div().child(match this.account.asked_for {
                        true => format!(
                            "Another device logged in to your account on {}. If it is yours, type the code it shows.",
                            this.account_server()
                        ),
                        false => format!(
                            "On the new device, choose File > Add Server, type {} and choose “Yes, Bring My Graphs Here”. Then type the code it shows.",
                            this.account.key.0
                        ),
                    }))
                    .child(label("Code", &this.palette))
                    .child(Input::new(&this.account.code).small())
                    .into_any_element(),
            }
            },
            |this, cx| {
                Some(match this.account.asking {
                    Some(_) => Confirm::primary("Add Device"),
                    None => Confirm::primary("Continue").enabled(!this.account.code.read(cx).value().trim().is_empty()),
                })
            },
            Self::add_device,
            window,
            cx,
        );
        self.account.code.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Closes Add a Device when it opened by itself and nobody typed the code before the other device
    /// gave up.
    pub(crate) fn device_left(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = &self.account;
        let untouched = form.asking.is_none() && !form.attempt.busy && form.code.read(cx).value().trim().is_empty();
        if form.asked_for && untouched && window.has_active_dialog(cx) {
            self.leave_account(window, cx);
            window.close_dialog(cx);
        }
    }

    fn add_device(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.account_at_hand() else { return };
        if let Some(asking) = self.account.asking.take() {
            let name = asking.name.clone();
            let adding = async move { asking.add(&session.identity).await };
            return self.account_call(adding, window, cx, move |this, (), window, cx| {
                this.server.added.push(name.clone());
                this.end_account_form(format!("Added {name}. It can open every graph of this account."), window, cx);
            });
        }
        let typed = self.account.code.read(cx).value().to_string();
        let checking = async move { account::approve(&session.address(), &typed).await };
        self.account_call(checking, window, cx, |this, asking, window, cx| {
            this.account.code.update(cx, |input, cx| input.set_value("", window, cx));
            this.account.asking = Some(asking);
        });
    }

    /// The account's devices, to sign out or report as lost.
    pub(crate) fn open_devices(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_account(url, account, window, cx);
        self.load_devices(window, cx);
        let outliner = cx.entity().downgrade();
        crate::dialog::open(window, cx, format!("Devices on {}", self.account_server()), move |_, cx| {
            outliner.upgrade().map_or_else(|| div().into_any_element(), |this| this.read(cx).render_devices(outliner.clone()))
        });
    }

    fn load_devices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.account_at_hand() else { return };
        let listing = async move { account::devices(&session.address(), &session.identity).await };
        self.account_call(listing, window, cx, |this, devices, _, _| this.account.devices = Rc::new(devices));
    }

    fn render_devices(&self, outliner: WeakEntity<Self>) -> AnyElement {
        let form = &self.account;
        let (devices, busy, arming) = (Rc::clone(&form.devices), form.attempt.busy, form.arming.clone());
        let rows = {
            let (outliner, now) = (outliner.clone(), now());
            LongList::new("account-devices", devices.len(), LIST_ROW, move |range, _, _| {
                range.map(|index| device_row(&devices[index], index, now, busy, arming.as_deref(), &outliner)).collect()
            })
            .visible(VISIBLE_DEVICES)
            .empty(if busy { "Loading…" } else { "No devices." })
        };
        let error = form.attempt.error.clone().map(|error| div().text_size(ui(13.)).text_color(self.palette.danger).child(error));
        v_stack()
            .gap_3()
            .text_size(ui(14.))
            .child(rows)
            .children(error)
            .child(h_stack().justify_end().child(Button::new("devices-add").label("Add a Device…").small().outline().on_click(
                move |_, window, cx| {
                    window.close_dialog(cx);
                    outliner
                        .update(cx, |this, cx| {
                            let (url, account) = this.account.key.clone();
                            this.open_add_device(&url, &account, window, cx);
                        })
                        .ok();
                },
            )))
            .into_any_element()
    }

    /// Signs a device out on the second press of its Log Out button. It keeps what it has.
    fn sign_out_device(&mut self, device: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.account.arming.as_deref() != Some(device.as_str()) {
            self.account.arming = Some(device);
            return cx.notify();
        }
        self.account.arming = None;
        let Some(session) = self.account_at_hand() else { return };
        let signing_out = async move { account::sign_out(&session.address(), &device).await };
        self.account_call(signing_out, window, cx, |this, (), window, cx| this.load_devices(window, cx));
    }

    /// Reports a device as lost: it is signed out, and the account and its graphs get new keys.
    fn open_lost(&mut self, device: (String, String), window: &mut Window, cx: &mut Context<Self>) {
        let (url, account) = self.account.key.clone();
        self.begin_account(&url, &account, window, cx);
        self.account.lost = Some(device);
        self.open_new_keys(window, cx);
    }

    /// Replaces the Recovery Phrase.
    pub(crate) fn open_new_phrase(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_account(url, account, window, cx);
        self.open_new_keys(window, cx);
    }

    fn open_new_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        Self::open_account_form(
            |this| match (&this.keep, &this.account.lost) {
                (Some(_), _) => "Keep Your Recovery Phrase".into(),
                (None, Some((_, name))) => format!("Report “{name}” as Lost").into(),
                (None, None) => "Make a New Recovery Phrase".into(),
            },
            |this, outliner, _| match this.keep {
                Some(_) => this.render_keep(outliner),
                None => this.render_new_keys(outliner),
            },
            |this, cx| {
                let words = !this.account.words.read(cx).value().trim().is_empty();
                Some(match (&this.keep, &this.account.lost) {
                    (Some(keep), lost) => {
                        let label = if lost.is_some() { "Report as Lost" } else { "Use This Phrase" };
                        Confirm::primary(label).enabled(keep.phrase(cx).is_some())
                    }
                    // With the Phrase, Nothing Is Left to Keep.
                    (None, Some(_)) if !this.account.second => Confirm::danger("Report as Lost").enabled(words),
                    (None, _) => Confirm::primary("Continue"),
                })
            },
            Self::change_account_keys,
            window,
            cx,
        );
    }

    fn render_new_keys(&self, outliner: WeakEntity<Self>) -> AnyElement {
        let form = &self.account;
        let words = || Input::new(&form.words).mask_toggle().small();
        let without = "Your other devices are logged out too, so add them again. For 7 days you cannot share or delete graphs, and the old phrase can undo this.";
        let chosen = |_: &mut Self, _: &mut Window, _: &mut Context<Self>| {};
        match form.lost {
            Some(_) => v_stack()
                .gap_3()
                .child(div().child("It is logged out, and your account and your graphs get new keys. What is already on it stays there."))
                .child(self.account_choice(
                    outliner,
                    [
                        ("I Have My Recovery Phrase", "Your other devices stay logged in.".into()),
                        ("I Do Not Have It", format!("You get a new one. {without}")),
                    ],
                    chosen,
                ))
                .when(!form.second, |body| body.child(words()))
                .into_any_element(),
            None => v_stack()
                .gap_3()
                .child(div().child("The old words stop working on this server."))
                .child(self.account_choice(
                    outliner,
                    [
                        ("I Lost It", "Your devices and graphs stay as they are. For 7 days the old words can undo this.".into()),
                        ("Someone May Have Seen It", "Your account and your graphs also get new keys.".into()),
                    ],
                    chosen,
                ))
                .when(form.second, |body| {
                    body.child(label("Current Recovery Phrase, if You Have It", &self.palette))
                        .child(words())
                        .child(self.account_note(format!("Without it: {}{}", without[..1].to_lowercase(), &without[1..])))
                })
                .into_any_element(),
        }
    }

    /// Changes the account's keys once it is clear which phrase opens them afterwards.
    fn change_account_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.account_at_hand() else { return };
        let lost = self.account.lost.clone();
        let second = self.account.second;
        let typed = self.account.words.read(cx).value().trim().to_owned();
        // The Words Are Asked for on One of the Two Choices Only.
        let asked = lost.is_some() != second;
        let proof = match RecoveryPhrase::parse(&typed) {
            _ if !asked || typed.is_empty() => None,
            Ok(phrase) => Some(Arc::new(phrase)),
            Err(_) => {
                self.account.attempt.error = Some("These are not the 12 words of a Recovery Phrase. Check them for a typo.".into());
                return;
            }
        };
        let phrase = match (&self.keep, &proof) {
            (Some(keep), _) => match keep.phrase(cx) {
                Some(phrase) => phrase,
                None => return,
            },
            (None, Some(proof)) if lost.is_some() => Arc::clone(proof),
            (None, _) => {
                match Keep::new(&session.url, false, window, cx) {
                    Ok(keep) => self.keep = Some(keep),
                    Err(error) => self.account.attempt.error = Some(error),
                }
                return;
            }
        };
        let replaces_key = lost.is_some() || second;
        let device = lost.as_ref().map(|(id, _)| id.clone());
        let changed = session.clone();
        let changing = async move {
            let address = changed.address();
            let keys = NewKeys {
                proof: proof.as_deref(),
                phrase: &phrase,
                account: replaces_key,
                lost: device.as_deref(),
            };
            account::change_keys(&address, &changed.identity, keys).await
        };
        self.account_call(changing, window, cx, move |this, identity, window, cx| {
            if let Err(error) = this.store_identity(&session.url, &identity) {
                this.account.attempt.error = Some(error);
                return;
            }
            if replaces_key {
                // Graphs That Are Not Synced Here Move to New Keys, Too.
                this.settle_graphs(&session.url, &session.account);
                this.connect_peers(window, cx);
            }
            this.forget_server_list();
            let notice = match &lost {
                Some((_, name)) => format!("{name} is logged out, and your graphs get new keys."),
                None => "Your new Recovery Phrase works now. Throw the old one away.".to_owned(),
            };
            this.end_account_form(notice, window, cx);
        });
    }

    /// Makes a one-time invite to the server, for someone new.
    pub(crate) fn open_invite(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_account(url, account, window, cx);
        Self::open_account_form(
            |this| format!("Invite Someone to {}", this.account_server()).into(),
            |this, outliner, _| match &this.account.invite {
                Some((code, expires_at)) => {
                    let (code, url) = (code.clone(), this.account.key.0.clone());
                    let text = format!("Server: {url}\nInvite: {code}");
                    v_stack()
                        .gap_2()
                        .child(div().child("Send them the server's address and this invite. It works once."))
                        .child(h_stack().gap_2().child(div().flex_1().min_w_0().truncate().font_family(mono_family()).child(code)).child(
                            Button::new("invite-copy").label("Copy").small().outline().on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                            }),
                        ))
                        .child(this.account_note(format!("Expires {}.", until(now(), ms(*expires_at)))))
                        .into_any_element()
                }
                None => {
                    let owner = this.server.facts.get(&this.account.key).is_some_and(|facts| facts.owner);
                    v_stack()
                        .gap_2()
                        .child(div().child("They get an account of their own, and see only graphs that are shared with them."))
                        .when(owner, |body| {
                            body.child(Checkbox::new("invite-admin").label("Make Them an Admin").checked(this.account.second).on_click(
                                move |checked: &bool, _, cx| {
                                    let checked = *checked;
                                    outliner
                                        .update(cx, |this, cx| {
                                            this.account.second = checked;
                                            cx.notify();
                                        })
                                        .ok();
                                },
                            ))
                        })
                        .into_any_element()
                }
            },
            |this, _| {
                Some(match this.account.invite {
                    Some(_) => Confirm::primary("Done"),
                    None => Confirm::primary("Create Invite"),
                })
            },
            |this, window, cx| {
                if this.account.invite.is_some() {
                    this.leave_account(window, cx);
                    return window.close_dialog(cx);
                }
                let Some(session) = this.account_at_hand() else { return };
                let operator = this.account.second;
                let inviting = async move { account::invite(&session.address(), operator).await };
                this.account_call(inviting, window, cx, |this, invite, _, _| this.account.invite = Some(invite));
            },
            window,
            cx,
        );
    }

    /// Logs this device out, keeping the account's graphs here or removing them.
    pub(crate) fn open_log_out(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_account(url, account, window, cx);
        self.weigh_log_out(window, cx);
        Self::open_account_form(
            |this| format!("Log Out of {}", this.account_server()).into(),
            |this, outliner, _| {
                let form = &this.account;
                let only = form.devices.len() == 1;
                let mut warnings = Vec::new();
                if form.unsent > 0 && form.second {
                    warnings.push(format!("{} not on the server yet, and will be lost.", changes(form.unsent)));
                }
                if only && form.second {
                    warnings.push("This is your only device here. Afterwards only your Recovery Phrase opens these graphs.".to_owned());
                }
                v_stack()
                    .gap_3()
                    .child(div().child("This account's graphs stop syncing on this device."))
                    .child(this.account_choice(
                        outliner,
                        [
                            ("Keep Graphs on This Device", "You can go on editing them, and reconnect without a code.".into()),
                            ("Remove Graphs From This Device", "They stay on the server. Copies here go to the trash.".into()),
                        ],
                        |_, _, _| {},
                    ))
                    .children(warnings.into_iter().map(|warning| div().text_size(ui(13.)).text_color(this.palette.danger).child(warning)))
                    .into_any_element()
            },
            |this, _| {
                Some(match this.account.second {
                    false => Confirm::primary("Log Out"),
                    true => Confirm::danger("Log Out and Remove"),
                })
            },
            |this, window, cx| {
                let (url, account) = this.account.key.clone();
                match this.account.second {
                    false => this.log_out(&url, &account, window, cx),
                    true => this.remove_account(&url, &account, window, cx),
                }
            },
            window,
            cx,
        );
    }

    /// Finds out what logging out would cost: changes the server lacks, and whether another device
    /// has the account.
    fn weigh_log_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (url, account) = self.account.key.clone();
        let session = self.account_session(&url, &account);
        let graphs: Vec<PathBuf> = self.account_graphs(&url, &account).into_iter().map(|graph| graph.path).collect();
        let weighing = async move {
            let counting = tokio::task::spawn_blocking(move || {
                graphs.iter().map(|path| unsent(path, &url, &account).unwrap_or_default()).sum::<i64>()
            });
            let devices = match session {
                Some(session) => account::devices(&session.address(), &session.identity).await.unwrap_or_default(),
                None => Vec::new(),
            };
            Ok((counting.await.unwrap_or_default(), devices))
        };
        self.account_call(weighing, window, cx, |this, (unsent, devices), _, _| {
            (this.account.unsent, this.account.devices) = (unsent, Rc::new(devices));
        });
    }

    /// The graphs here that sync with the account.
    pub(crate) fn account_graphs(&self, url: &str, account: &str) -> Vec<kastalia_registry::Graph> {
        let syncs = |graph: &&kastalia_registry::Graph| graph.remotes.iter().any(|remote| remote.url == url && remote.account == account);
        self.registry.graphs.iter().filter(syncs).cloned().collect()
    }

    /// What the graphs here remember about who is on them, for changing them on the server.
    pub(crate) fn account_pins(&self, url: &str, account: &str) -> impl FnOnce() -> Pins + Send + use<> {
        let graphs: Vec<(String, PathBuf)> = self
            .account_graphs(url, account)
            .into_iter()
            .filter_map(|graph| {
                let remote = graph.remotes.iter().find(|remote| remote.url == url && remote.account == account)?;
                Some((remote.graph.clone(), graph.path.clone()))
            })
            .collect();
        let (url, account) = (url.to_owned(), account.to_owned());
        move || {
            let pin = |(id, path): (String, PathBuf)| Some((id, pin_at(&path, &url, &account).ok().flatten()?));
            graphs.into_iter().filter_map(pin).collect()
        }
    }

    /// Brings the member lists of the graphs the account owns up to date with its keys and its name, in
    /// the background, also of those that are not synced here.
    pub(crate) fn settle_graphs(&self, url: &str, account: &str) {
        let Some(session) = self.account_session(url, account) else { return };
        let Ok(runtime) = crate::service::runtime() else { return };
        let pins = self.account_pins(url, account);
        runtime.spawn(async move {
            if let Err(error) = sharing::settle_all(&session.address(), &session.identity, &pins()).await {
                tracing::warn!(%error, "not every graph has the account's new key or name yet");
            }
        });
    }

    /// Stops syncing the account here and keeps its graphs, its keys and its sign-in, so logging in
    /// again takes one press.
    fn log_out(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(server) = self.registry.server_mut(url, account) else { return };
        server.logged_out = true;
        self.save_registry();
        self.drop_account(url, account);
        self.forget_server_list();
        self.connect_peers(window, cx);
        self.end_account_form("Logged out. The graphs on this device no longer sync.".into(), window, cx);
    }

    /// Logs in again to an account that was logged out here and kept its keys. Whether it had them.
    pub(crate) fn log_in_again(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(server) = self.registry.server_mut(url, account) else { return false };
        server.logged_out = false;
        let Some(session) = self.account_session(url, account) else {
            if let Some(server) = self.registry.server_mut(url, account) {
                server.logged_out = true;
            }
            return false;
        };
        self.save_registry();
        self.forget_server_list();
        self.connect_peers(window, cx);
        self.inform(format!("Connected to {} as {}.", session.server, session.name));
        self.sync_account(session.clone(), window, cx);
        self.check_account(session, window, cx);
        true
    }

    /// Signs this device out of the account and removes what it has of it: its graphs here, its keys
    /// and its sign-in. Graphs that sync elsewhere too only stop syncing there.
    fn remove_account(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        let graphs = self.account_graphs(url, account);
        let leaves = |graph: &kastalia_registry::Graph| graph.remotes.len() == 1;
        let going: Vec<String> = graphs.iter().filter(|graph| leaves(graph)).map(|graph| graph.name.clone()).collect();
        if going.iter().any(|name| name.eq_ignore_ascii_case(&self.graph_name)) {
            let staying = self.registry.graphs.iter().find(|graph| !going.contains(&graph.name)).map(|graph| graph.name.clone());
            let Some(staying) = staying else {
                self.account.attempt.error = Some("Add a graph that stays on this device first, so there is one to open.".into());
                return;
            };
            let (url, account) = (url.to_owned(), account.to_owned());
            return self.switch_then(&staying, window, cx, move |this, opened, window, cx| match opened {
                true => this.finish_removal(&url, &account, going, window, cx),
                false => {
                    this.account.attempt.error = Some("The open graph cannot be closed yet. Try again in a moment.".into());
                    cx.notify();
                }
            });
        }
        self.finish_removal(url, account, going, window, cx);
    }

    /// Forgets the account and deletes `going`, its graphs here, none of which is open.
    fn finish_removal(&mut self, url: &str, account: &str, going: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let server = self.account_server();
        self.forget_account(url, account, window, cx);
        self.end_account_form(format!("Logged out of {server}."), window, cx);
        for name in going {
            self.delete_graph(&name, format!("Removed {name} from this device. It stays on {server}."), cx);
        }
    }

    /// Signs this device out of the account and forgets it. Its graphs here stay and stop syncing.
    pub(crate) fn forget_account(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(server) = self.registry.server(url, account).cloned() else { return };
        if let Some(token) = self.secrets.get(&server.secret_key()) {
            let url = url.to_owned();
            self.end_sign_in(kastalia_engine::sync::ServerAddress { url, token }, None);
        }
        for secret in [server.secret_key(), identity_key(url, account)] {
            if let Err(error) = self.secrets.delete(&secret) {
                tracing::warn!(%error, "cannot delete a removed account's secret");
            }
        }
        for graph in self.account_graphs(url, account) {
            for remote in graph.remotes.iter().filter(|remote| remote.url == url && remote.account == account) {
                self.disconnect_remote(&graph.name, remote, window, cx);
            }
        }
        self.registry.sign_out(url, account);
        self.server.facts.remove(&(url.to_owned(), account.to_owned()));
        self.save_registry();
        self.drop_account(url, account);
        self.forget_server_list();
        cx.notify();
    }

    /// Asks before forgetting an account this device is not signed in to.
    pub(crate) fn open_forget_account(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(server) = self.registry.server(url, account).map(|server| server.label().to_owned()) else { return };
        let (outliner, url, account) = (cx.entity().downgrade(), url.to_owned(), account.to_owned());
        let paragraphs = vec![
            format!("This device forgets {server} and its keys for your account there.").into(),
            "Graphs on this device stay and no longer sync. You can publish them again.".into(),
        ];
        crate::dialog::confirm(window, cx, format!("Remove {server}?"), paragraphs, "Remove Server", move |window, cx| {
            outliner.update(cx, |this, cx| this.forget_account(&url, &account, window, cx)).ok();
        });
    }

    /// Deletes the account on the server, now with the Recovery Phrase or in 30 days without it.
    pub(crate) fn open_delete_account(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_account(url, account, window, cx);
        Self::open_account_form(
            |this| format!("Delete Your Account on {}", this.account_server()).into(),
            |this, outliner, _| {
                v_stack()
                    .gap_3()
                    .child(div().child(
                        "Your account and the graphs you own are deleted on the server, for everyone they are shared with. Copies on this device stay.",
                    ))
                    .child(this.account_choice(
                        outliner,
                        [
                            ("In 30 Days", "Until then you can keep it after all, on any of your devices.".into()),
                            ("Now", "This cannot be undone. Type your Recovery Phrase.".into()),
                        ],
                        |_, _, _| {},
                    ))
                    .when(this.account.second, |body| body.child(Input::new(&this.account.words).mask_toggle().small()))
                    .into_any_element()
            },
            |this, cx| {
                let words = !this.account.words.read(cx).value().trim().is_empty();
                Some(Confirm::danger("Delete Account").enabled(!this.account.second || words))
            },
            Self::delete_account,
            window,
            cx,
        );
    }

    fn delete_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.account_at_hand() else { return };
        let phrase = match self.account.second.then(|| RecoveryPhrase::parse(&self.account.words.read(cx).value())).transpose() {
            Ok(phrase) => phrase,
            Err(_) => {
                self.account.attempt.error = Some("These are not the 12 words of a Recovery Phrase. Check them for a typo.".into());
                return;
            }
        };
        let deleted = session.clone();
        let deleting = async move { account::delete(&deleted.address(), phrase.as_ref()).await };
        self.account_call(deleting, window, cx, move |this, deleted_at, window, cx| {
            let notice = if deleted_at == 0 {
                this.forget_account(&session.url, &session.account, window, cx);
                format!("Your account on {} is deleted.", session.server)
            } else {
                this.server.facts.entry(session.key()).or_default().deleted_at = deleted_at;
                format!("Your account on {} is deleted {}. Settings > Server can keep it.", session.server, until(now(), ms(deleted_at)))
            };
            this.end_account_form(notice, window, cx);
        });
    }

    /// Keeps an account that waits to be deleted.
    pub(crate) fn keep_account(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.account_session(url, account) else { return };
        let kept = session.clone();
        let restoring = async move { account::restore(&kept.address()).await.map_err(crate::connect::refusal) };
        self.server_call(true, restoring, window, cx, move |this, (), _, _| {
            this.server.facts.entry(session.key()).or_default().deleted_at = 0;
            this.inform(format!("Your account on {} stays.", session.server));
        });
    }
}

/* === Private Functions === */

/// One of the account's devices, with Log Out and Report as Lost unless it is this one.
fn device_row(device: &Device, index: usize, now: u64, busy: bool, arming: Option<&str>, outliner: &WeakEntity<Outliner>) -> AnyElement {
    let row = ListRow::new(index, device.name.clone()).detail(format!("Last seen {}", crate::updates::ago(now, ms(device.last_used_at))));
    if device.current {
        return row.badge("This Device").into_any_element();
    }
    let armed = arming == Some(device.id.as_str());
    let sign_out = {
        let (outliner, id) = (outliner.clone(), device.id.clone());
        Button::new(("device-sign-out", index))
            .label(if armed { "Confirm Log Out" } else { "Log Out" })
            .small()
            .when(armed, |button| button.danger())
            .when(!armed, |button| button.ghost())
            .disabled(busy)
            .on_click(move |_, window, cx| {
                let id = id.clone();
                outliner.update(cx, |this, cx| this.sign_out_device(id, window, cx)).ok();
            })
    };
    let lost = {
        let (outliner, device) = (outliner.clone(), (device.id.clone(), device.name.clone()));
        Button::new(("device-lost", index)).label("Report as Lost…").small().ghost().disabled(busy).on_click(move |_, window, cx| {
            window.close_dialog(cx);
            let device = device.clone();
            outliner.update(cx, |this, cx| this.open_lost(device, window, cx)).ok();
        })
    };
    row.trailing(sign_out).trailing(lost).into_any_element()
}

/// `count` changes, as the start of a sentence.
fn changes(count: i64) -> String {
    match count {
        1 => "1 change is".to_owned(),
        count => format!("{count} changes are"),
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    // Named One by One: a Glob Would Bring In `gpui_kit::test` in Place of the Standard `#[test]`.
    use gpui_kit::TestAppContext;
    use kastalia_registry::{Auth, Remote, Server, identity_key};

    const URL: &str = "https://notes.example";

    #[gpui_kit::test]
    fn removing_an_account_forgets_its_secrets_and_keeps_graphs_that_sync_elsewhere(cx: &mut TestAppContext) {
        let (window, outliner) = crate::app::tests::open(cx);
        let data = tempfile::tempdir().unwrap();
        outliner.update(cx, |this, _| this.data_dir = data.path().to_owned());
        crate::app::tests::act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.switch_graph("Team", window, cx)));
        let remote = |url: &str| Remote {
            url: url.into(),
            account: "me".into(),
            auth: Auth::Token,
            ..Remote::default()
        };
        crate::app::tests::act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                let server = Server {
                    url: URL.into(),
                    account: "me".into(),
                    ..Server::default()
                };
                this.secrets.set(&identity_key(URL, "me"), "keys").unwrap();
                this.registry.sign_in(server);
                this.registry.add_remote("Team", remote(URL)).unwrap();
                this.registry.add_remote("Team", remote("https://second.example")).unwrap();
                assert!(!this.log_in_again(URL, "me", window, cx), "it has no sign-in to go on with");
                // Without the Dialog, Whose Look at the Server Would End on Another Thread.
                this.begin_account(URL, "me", window, cx);
                this.remove_account(URL, "me", window, cx);
            })
        });
        outliner.read_with(cx, |this, _| {
            assert!(this.registry.server(URL, "me").is_none());
            assert_eq!(this.secrets.get(&identity_key(URL, "me")), None);
            let graph = this.registry.get("Team").unwrap();
            assert_eq!(graph.remotes, [remote("https://second.example")], "the graph stays and syncs with its other server");
        });
    }

    #[gpui_kit::test]
    fn accounts_of_an_older_version_offer_log_in_and_make_way_for_a_new_one(cx: &mut TestAppContext) {
        let (window, outliner) = crate::app::tests::open(cx);
        let data = tempfile::tempdir().unwrap();
        outliner.update(cx, |this, _| this.data_dir = data.path().to_owned());
        crate::app::tests::act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.switch_graph("Team", window, cx)));
        let remote = |account: &str| Remote {
            url: URL.into(),
            account: account.into(),
            auth: Auth::Token,
            ..Remote::default()
        };
        crate::app::tests::act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                let server = Server {
                    url: URL.into(),
                    account: "old".into(),
                    ..Server::default()
                };
                this.secrets.set(&identity_key(URL, "old"), "keys nobody can read").unwrap();
                this.registry.sign_in(server);
                this.registry.add_remote("Team", remote("old")).unwrap();
                this.sync_servers(window, cx);
                assert!(this.registry.server(URL, "old").unwrap().logged_out, "its place offers Reconnect");
                assert_eq!(this.forget_unreadable(URL, "new", window, cx), 1);
            })
        });
        outliner.read_with(cx, |this, _| {
            assert!(this.registry.server(URL, "old").is_none());
            assert!(this.registry.get("Team").unwrap().remotes.is_empty(), "the graph stays and can be published again");
        });
    }

    #[gpui_kit::test]
    fn a_lost_phrase_leads_to_a_new_one(cx: &mut TestAppContext) {
        let (window, outliner) = crate::app::tests::open(cx);
        crate::app::tests::act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                this.open_new_phrase(URL, "me", window, cx);
                this.change_account_keys(window, cx);
                assert_eq!(this.account.attempt.error.as_deref(), Some(crate::connect::SIGNED_OUT), "nothing changes without a sign-in");
                assert!(this.keep.is_none());
            })
        });
    }
}
