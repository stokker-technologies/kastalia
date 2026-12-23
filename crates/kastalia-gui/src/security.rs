/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Settings > Security: how each server account's end-to-end encryption key can be recovered.
// Graphs on a server are sealed with keys only the account's devices hold, so losing every device
// would lose the graphs. A recovery password or a Recovery Kit (24 words) each keep a wrapped copy
// of the account key on the server, which only that password or those words open. The same page
// unlocks a device that signed in without the key, and shows the key's fingerprint for comparing
// in person.

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::rc::Rc;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::setting::{SettingGroup, SettingPage};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use kastalia_crypto::unlock::Params;
use kastalia_engine::sync::sealed::{self, RECOVERY_KIT, RECOVERY_PASSKEY, RECOVERY_PASSWORD, Recovery, RecoveryStatus};
use kastalia_engine::sync::{Identity, ServerAddress};

// Local Imports
use crate::app::Outliner;
use crate::components::{h_stack, v_stack};
use crate::settings::{AppLock, Unlock};
use crate::settings_dialog::{Pick, Row, dropdown, page, switch};
use crate::theme::{Palette, mono_family, ui};

/* === Constants === */

/// The shortest recovery password accepted: it guards every graph of the account.
const MIN_PASSWORD: usize = 12;

/* === Structs === */

/// What the Security page shows and what its fields hold.
pub(crate) struct SecurityState {
    /// A new recovery password.
    password: Entity<InputState>,

    /// Recovery words or a password typed to unlock this device.
    recover: Entity<InputState>,

    /// A new app PIN.
    app_pin: Entity<InputState>,

    /// The last outcome of an app lock change.
    lock_note: Option<String>,

    /// What each account's server knows of its key, by url and account, once loaded.
    methods: BTreeMap<(String, String), RecoveryStatus>,

    /// The accounts whose methods were asked for, so a failed load is not retried every frame.
    requested: BTreeSet<(String, String)>,

    /// A Recovery Kit just made, shown until the page closes: its account and its words.
    kit: Option<((String, String), String)>,

    /// The last outcome to show, by account.
    notes: BTreeMap<(String, String), String>,
    busy: bool,
}

/* === Implementations === */

impl SecurityState {
    pub(crate) fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            password: cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Recovery password")),
            recover: cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("24 recovery words, or the recovery password")),
            app_pin: cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("New PIN")),
            lock_note: None,
            methods: BTreeMap::new(),
            requested: BTreeSet::new(),
            kit: None,
            notes: BTreeMap::new(),
            busy: false,
        }
    }
}

impl Outliner {
    /// Asks the servers again, since another device may have changed the account meanwhile, and
    /// forgets what the last visit to the page came to.
    pub(crate) fn reload_security(&mut self, cx: &mut Context<Self>) {
        self.security.requested.clear();
        // The Words of a New Kit Stay on the Page, and What to Do With Them Stays Beside Them.
        let kit = self.security.kit.as_ref().map(|(account, _)| account);
        self.security.notes.retain(|account, _| Some(account) == kit);
        cx.notify();
    }

    /// Loads the recovery methods of every signed-in account the page has not loaded yet.
    pub(crate) fn load_security(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let accounts: Vec<(String, String)> = self
            .registry
            .servers
            .iter()
            .map(|server| (server.url.clone(), server.account.clone()))
            .filter(|key| !self.security.requested.contains(key))
            .collect();
        for (url, account) in accounts {
            self.security.requested.insert((url.clone(), account.clone()));
            self.security_refresh(&url, &account, window, cx);
        }
    }

    fn security_refresh(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(server) = self.security_server(url, account) else { return };
        let key = (url.to_owned(), account.to_owned());
        self.security_call(key.clone(), async move { sealed::recovery_status(&server).await }, window, cx, move |this, methods, _, _| {
            this.security.methods.insert(key, methods);
        });
    }

    /// Sets or replaces the account's recovery password.
    fn security_set_password(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        let key = (url.to_owned(), account.to_owned());
        let password = self.security.password.read(cx).value().to_string();
        if password.chars().count() < MIN_PASSWORD {
            self.security.notes.insert(key, format!("Use at least {MIN_PASSWORD} characters; a password manager can make one."));
            return cx.notify();
        }
        let Some(server) = self.security_server(url, account) else { return self.security_signed_out(key, cx) };
        let identity = self.account_identity(url, account, &server.token);
        let adding = async move {
            let identity = identity.await?;
            sealed::add_recovery(&server, &identity, Recovery::Password(password, Params::default())).await
        };
        self.security_call(key.clone(), adding, window, cx, move |this, (), window, cx| {
            this.security.password.update(cx, |input, cx| input.set_value("", window, cx));
            this.security.notes.insert(key.clone(), "Recovery password saved. Keep it in your password manager.".into());
            this.security_refresh(&key.0, &key.1, window, cx);
        });
    }

    /// Makes a new Recovery Kit, replacing any old one, and shows its words once.
    fn security_new_kit(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        let key = (url.to_owned(), account.to_owned());
        let Some(server) = self.security_server(url, account) else { return self.security_signed_out(key, cx) };
        let identity = self.account_identity(url, account, &server.token);
        let words = match sealed::new_recovery_kit() {
            Ok(words) => words,
            Err(error) => {
                self.security.notes.insert(key, error.to_string());
                return cx.notify();
            }
        };
        let shown = words.clone();
        let adding = async move {
            let identity = identity.await?;
            sealed::add_recovery(&server, &identity, Recovery::Kit(words)).await
        };
        self.security_call(key.clone(), adding, window, cx, move |this, (), window, cx| {
            this.security.kit = Some((key.clone(), shown));
            this.security
                .notes
                .insert(key.clone(), "Write these words down or print them, and keep them offline. Any older kit no longer works.".into());
            this.security_refresh(&key.0, &key.1, window, cx);
        });
    }

    /// Removes a recovery method; the last one stays.
    fn security_remove(&mut self, url: &str, account: &str, method: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let key = (url.to_owned(), account.to_owned());
        let Some(server) = self.security_server(url, account) else { return };
        let removing = async move { sealed::remove_recovery(&server, method).await };
        self.security_call(key.clone(), removing, window, cx, move |this, (), window, cx| {
            if this.security.kit.as_ref().is_some_and(|(shown, _)| *shown == key && method == RECOVERY_KIT) {
                this.security.kit = None;
            }
            this.security.notes.remove(&key);
            this.security_refresh(&key.0, &key.1, window, cx);
        });
    }

    /// Opens the account key with the typed recovery words or password, for a device that signed
    /// in without it, then starts syncing the account's graphs.
    fn security_unlock(&mut self, url: &str, account: &str, window: &mut Window, cx: &mut Context<Self>) {
        let key = (url.to_owned(), account.to_owned());
        let Some(server) = self.security_server(url, account) else { return };
        let typed = self.security.recover.read(cx).value().trim().to_owned();
        if typed.is_empty() {
            self.security.notes.insert(key, "Type the 24 words of a Recovery Kit, or the recovery password.".into());
            return cx.notify();
        }
        // Twenty-Four Words From the Kit's List Are a Kit; Anything Else Is Tried as the Password.
        let recovery = match kastalia_crypto::unlock::recovery_secret(&typed) {
            Ok(_) => Recovery::Kit(typed),
            Err(_) => Recovery::Password(typed, Params::default()),
        };
        let unlocking = async move {
            let identity = sealed::recover(&server, recovery).await?;
            sealed::register(&server, &identity).await?;
            Ok::<_, kastalia_engine::Error>(identity)
        };
        self.security_call(key.clone(), unlocking, window, cx, move |this, identity: Identity, window, cx| {
            this.security.recover.update(cx, |input, cx| input.set_value("", window, cx));
            match this.store_identity(&key.0, &key.1, &identity) {
                Ok(()) => {
                    this.security.notes.insert(key.clone(), "This device is unlocked; its graphs sync again.".into());
                    this.connect_peers(window, cx);
                    if let Some(session) = this.account_session(&key.0, &key.1) {
                        this.sync_account(session, window, cx);
                    }
                }
                Err(error) => {
                    this.security.notes.insert(key.clone(), error);
                }
            }
        });
    }

    fn security_signed_out(&mut self, key: (String, String), cx: &mut Context<Self>) {
        self.security.notes.insert(key, "This device lost its sign-in to this server; add the server again.".into());
        cx.notify();
    }

    fn security_server(&self, url: &str, account: &str) -> Option<ServerAddress> {
        crate::policy::get().server(url).ok()?;
        self.account_session(url, account).map(|session| ServerAddress { url: session.url, token: session.token })
    }

    /// Runs `call` on the sync runtime and hands its value to `done`; a failure becomes the
    /// account's note.
    fn security_call<T: Send + 'static>(
        &mut self, key: (String, String), call: impl Future<Output = kastalia_engine::Result<T>> + Send + 'static, window: &mut Window,
        cx: &mut Context<Self>, done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let running = match crate::service::runtime() {
            Ok(runtime) => runtime.spawn(call),
            Err(error) => {
                self.security.notes.insert(key, error.to_string());
                return cx.notify();
            }
        };
        self.security.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = running.await.map_err(|error| error.to_string()).and_then(|outcome| outcome.map_err(crate::connect::refusal));
            this.update_in(cx, |this, window, cx| {
                this.security.busy = false;
                match outcome {
                    Ok(value) => done(this, value, window, cx),
                    Err(error) => {
                        // Another Device Made the Account's Key Since the Page Loaded, So It Offers to Unlock.
                        if error == sealed::LOCKED {
                            this.security_refresh(&key.0, &key.1, window, cx);
                        }
                        this.security.notes.insert(key, error);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/* === Public Functions === */

impl Outliner {
    /// Turns app lock on or off; on needs a way to unlock first.
    fn set_app_lock(&mut self, on: bool, cx: &mut Context<Self>) {
        if on && self.settings.lock.with == Unlock::Pin && !self.has_app_pin() {
            self.security.lock_note = Some(format!("Set a PIN first: it is how {} unlocks on this computer.", crate::pack::label()));
            return cx.notify();
        }
        self.settings.lock.enabled = on;
        self.security.lock_note = None;
        self.save_settings();
        cx.notify();
    }

    fn set_unlock_with(&mut self, with: Unlock, cx: &mut Context<Self>) {
        self.settings.lock.with = with;
        if with == Unlock::Pin && !self.has_app_pin() {
            self.settings.lock.enabled = false;
            self.security.lock_note = Some("Set a PIN to turn app lock back on.".into());
        }
        self.save_settings();
        cx.notify();
    }

    fn set_lock_after(&mut self, minutes: u32, cx: &mut Context<Self>) {
        self.settings.lock.after = minutes;
        self.save_settings();
        cx.notify();
    }

    fn save_app_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pin = self.security.app_pin.read(cx).value().to_string();
        self.security.lock_note = Some("Saving the PIN…".into());
        cx.notify();
        self.set_app_pin(pin, window, cx, |this, saved, window, cx| {
            this.security.lock_note = Some(match saved {
                Ok(()) => {
                    this.security.app_pin.update(cx, |input, cx| input.set_value("", window, cx));
                    "PIN saved.".into()
                }
                Err(error) => error,
            });
            cx.notify();
        });
    }
}

/// App lock: whether Kastalia locks, how it unlocks and after how long.
fn app_lock_group(entity: &Entity<Outliner>, this: &Outliner) -> SettingGroup {
    let lock = this.settings.lock;
    let system = cfg!(any(target_os = "windows", target_os = "macos"));
    let enabled = Row::new(
        format!("Lock {}", crate::pack::label()),
        switch(entity, "app-lock", |this| this.settings.lock.enabled, |this, cx| this.set_app_lock(!this.settings.lock.enabled, cx)),
    )
    .description("Start locked and lock again when left alone. Sync and agents keep working while it is locked.")
    .keywords(["app lock", "lock", "biometric", "windows hello", "touch id", "pin"]);
    let with = {
        let outliner = entity.downgrade();
        Row::new("Unlock With", move |_, _| {
            let choices: Vec<(String, Unlock)> = match system {
                true => vec![("Windows Hello, Touch ID or Password".into(), Unlock::System), ("App PIN".into(), Unlock::Pin)],
                false => vec![("App PIN".into(), Unlock::Pin)],
            };
            let choices = choices
                .into_iter()
                .map(|(name, choice)| {
                    let outliner = outliner.clone();
                    let pick: Pick = Rc::new(move |_, cx| {
                        outliner.update(cx, |this, cx| this.set_unlock_with(choice, cx)).ok();
                    });
                    (name, choice == lock.with, pick)
                })
                .collect();
            dropdown("app-lock-with", choices).into_any_element()
        })
        .description(match system {
            true => "The system prompt uses your fingerprint, face or the computer's password.".to_owned(),
            false => format!("Linux has no common unlock prompt, so {} uses a PIN of its own.", crate::pack::label()),
        })
        .keywords(["biometric", "fingerprint", "face", "windows hello", "touch id"])
    };
    let after = {
        let outliner = entity.downgrade();
        Row::new("Lock After", move |_, _| {
            let choices = [
                (format!("When {} Loses Focus", crate::pack::label()), 0),
                ("1 Minute Idle".to_owned(), 1),
                ("5 Minutes Idle".to_owned(), 5),
                ("15 Minutes Idle".to_owned(), 15),
                ("1 Hour Idle".to_owned(), 60),
                ("Only at Start".to_owned(), AppLock::NEVER),
            ]
            .into_iter()
            .map(|(name, minutes)| {
                let outliner = outliner.clone();
                let pick: Pick = Rc::new(move |_, cx| {
                    outliner.update(cx, |this, cx| this.set_lock_after(minutes, cx)).ok();
                });
                (name, minutes == lock.after, pick)
            })
            .collect();
            dropdown("app-lock-after", choices).into_any_element()
        })
        .keywords(["idle", "timeout", "minutes"])
    };
    let pin = {
        let (outliner, input) = (entity.downgrade(), this.security.app_pin.clone());
        let held = this.has_app_pin();
        Row::new("App PIN", move |_, _| {
            let outliner = outliner.clone();
            h_stack()
                .gap_2()
                .child(div().w(ui(140.)).child(Input::new(&input).small()))
                .child(Button::new("app-pin-save").label(if held { "Replace" } else { "Save" }).small().outline().on_click(
                    move |_, window, cx| {
                        outliner.update(cx, |this, cx| this.save_app_pin(window, cx)).ok();
                    },
                ))
                .into_any_element()
        })
        .description(format!("At least {} characters, kept only on this computer.", crate::lock::MIN_PIN))
        .keywords(["pin", "code"])
    };
    let now = {
        let outliner = entity.downgrade();
        Row::new("Lock Now", move |_, _| {
            let outliner = outliner.clone();
            Button::new("app-lock-now").label("Lock").small().outline().disabled(!lock.enabled).on_click(move |_, window, cx| {
                window.close_all_dialogs(cx);
                outliner.update(cx, |this, cx| this.lock_app(window, cx)).ok();
            })
        })
        .keywords(["lock"])
    };
    let description = this.security.lock_note.clone().unwrap_or_else(|| {
        "Stops someone at an unlocked computer from reading or editing graphs here. Files on disk stay as they are; full-disk encryption covers those.".into()
    });
    SettingGroup::new()
        .title("App Lock")
        .description(description)
        .item(enabled.managed("lock.enabled").item())
        .item(with.managed("lock.with").item())
        .item(after.managed("lock.after").item())
        .item(pin.item())
        .item(now.item())
}

/// The Security page: one group per signed-in server account.
pub(crate) fn settings_page(entity: &Entity<Outliner>, window: &mut Window, cx: &mut App) -> SettingPage {
    let this = entity.read(cx);
    if this.registry.servers.iter().any(|server| !this.security.requested.contains(&(server.url.clone(), server.account.clone()))) {
        let outliner = entity.downgrade();
        window.defer(cx, move |window, cx| {
            outliner.update(cx, |this, cx| this.load_security(window, cx)).ok();
        });
    }
    let this = entity.read(cx);
    let mut page = page("Security").group(app_lock_group(entity, this));
    if !crate::policy::get().pairing() {
        let pairing = Row::text("Agent Pairing").locked("agents.pairing", &false.into());
        page = page.group(SettingGroup::new().item(pairing.item()));
    }
    if this.registry.servers.is_empty() {
        let none = Row::text("No Server Account")
            .description(format!(
                "Graphs you keep only on this device are not encrypted by {}; full-disk encryption covers them. Sign in to a server to set up recovery.",
                crate::pack::label()
            ))
            .keywords(["encryption", "recovery", "end-to-end"]);
        return page.group(SettingGroup::new().item(none.item()));
    }
    this.registry.servers.iter().fold(page, |page, server| {
        let key = (server.url.clone(), server.account.clone());
        page.group(account_group(entity, this, key, format!("{} · {}", server.label(), server.name)))
    })
}

/// A lock beside a graph synced end-to-end encrypted, naming its servers on hover; `None` for a
/// graph kept only here or shared from a PC, whose sync is not sealed. `held_keys` says whether
/// the open graph holds keys, which is certain; other graphs go by their links.
pub(crate) fn encryption_badge(
    id: impl Into<ElementId>, graph: &kastalia_registry::Graph, held_keys: Option<bool>, palette: &Palette,
) -> Option<AnyElement> {
    let servers: Vec<String> = graph
        .remotes
        .iter()
        .filter(|remote| remote.is_server() && !remote.url.starts_with("iroh:"))
        .map(|remote| remote.host().to_owned())
        .collect();
    if servers.is_empty() || held_keys == Some(false) {
        return None;
    }
    let tip = format!("End-to-end encrypted. {} stores only data it cannot read.", servers.join(", "));
    Some(
        div()
            .id(id.into())
            .flex_none()
            .child(crate::components::icon("lock", palette.muted, 13.))
            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
            .into_any_element(),
    )
}

/* === Private Functions === */

fn account_group(entity: &Entity<Outliner>, this: &Outliner, key: (String, String), title: String) -> SettingGroup {
    let status = this.security.methods.get(&key).cloned();
    let fresh = status.as_ref().is_some_and(|status| !status.registered());
    // A Key That Is Not the Account's Opens Nothing, So It Counts as None.
    let identity =
        this.stored_identity(&key.0, &key.1).filter(|held| status.as_ref().is_none_or(|status| !status.locks_out(Some(held.as_ref()))));
    let methods = status.map(|status| status.methods);
    let note = this.security.notes.get(&key).cloned();
    let busy = this.security.busy;
    let has = |method: &str| methods.as_ref().is_some_and(|methods| methods.iter().any(|held| held == method));
    let description = match (&identity, &methods) {
        (None, _) if fresh => "No way back in yet: if you lose every device, these graphs are lost. Add a recovery method.".to_owned(),
        (None, None) => "Loading…".to_owned(),
        (None, _) => {
            "This device cannot open the account's graphs yet. Unlock it below; what you changed here is kept and syncs afterwards."
                .to_owned()
        }
        (Some(_), None) => "Loading recovery methods…".to_owned(),
        (Some(_), Some(methods)) if methods.is_empty() => {
            "No way back in yet: if you lose every device, these graphs are lost. Add a recovery method.".to_owned()
        }
        (Some(_), Some(methods)) => {
            format!("Recovery methods: {}.", methods.iter().map(|method| method_label(method)).collect::<Vec<_>>().join(", "))
        }
    };
    let mut group = SettingGroup::new().title(title).description(note.unwrap_or(description));
    if identity.is_none() && !fresh {
        return group.item(unlock_row(entity, &key, busy).item());
    }
    if let Some(identity) = identity {
        let public = identity.account.public();
        let fingerprint = kastalia_crypto::fingerprint(&[&public.exchange, &public.signing]);
        group = group.item(
            Row::new("Encryption Fingerprint", move |_, cx| {
                div().font_family(mono_family()).text_size(ui(12.)).text_color(Palette::get(cx).muted).child(fingerprint.clone())
            })
            .description("The same on every device of this account. Compare it in person to be sure nobody slipped in a key.")
            .keywords(["fingerprint", "safety number", "verify", "encryption"])
            .item(),
        );
    }
    let password = {
        let (outliner, key) = (entity.downgrade(), key.clone());
        let held = has(RECOVERY_PASSWORD);
        let input = this.security.password.clone();
        Row::new("Recovery Password", move |_, _| {
            let (set, remove) = ((outliner.clone(), key.clone()), (outliner.clone(), key.clone()));
            h_stack()
                .gap_2()
                .child(div().w(ui(180.)).child(Input::new(&input).small()))
                .child(
                    Button::new("security-password")
                        .label(if held { "Replace" } else { "Save" })
                        .small()
                        .outline()
                        .disabled(busy)
                        .on_click(move |_, window, cx| {
                            let (outliner, (url, account)) = &set;
                            outliner.update(cx, |this, cx| this.security_set_password(url, account, window, cx)).ok();
                        }),
                )
                .when(held, |row| {
                    row.child(Button::new("security-password-remove").label("Remove").small().ghost().disabled(busy).on_click(
                        move |_, window, cx| {
                            let (outliner, (url, account)) = &remove;
                            outliner.update(cx, |this, cx| this.security_remove(url, account, RECOVERY_PASSWORD, window, cx)).ok();
                        },
                    ))
                })
                .into_any_element()
        })
        .description("Unlocks this account on a new device. Keep it in your password manager; nobody can reset it.")
        .keywords(["password", "recovery", "argon2"])
    };
    let kit = {
        let (outliner, key) = (entity.downgrade(), key.clone());
        let held = has(RECOVERY_KIT);
        let words = this.security.kit.as_ref().filter(|(shown, _)| *shown == key).map(|(_, words)| words.clone());
        let copied = words.clone();
        let row = Row::new("Recovery Kit", move |_, _| {
            let (make, remove) = ((outliner.clone(), key.clone()), (outliner.clone(), key.clone()));
            h_stack()
                .gap_2()
                .when_some(copied.clone(), |row, words| {
                    row.child(
                        Button::new("security-kit-copy")
                            .label("Copy Words")
                            .small()
                            .outline()
                            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(words.clone()))),
                    )
                })
                .child(
                    Button::new("security-kit").label(if held { "New Kit" } else { "Make Kit" }).small().outline().disabled(busy).on_click(
                        move |_, window, cx| {
                            let (outliner, (url, account)) = &make;
                            outliner.update(cx, |this, cx| this.security_new_kit(url, account, window, cx)).ok();
                        },
                    ),
                )
                .when(held, |row| {
                    row.child(Button::new("security-kit-remove").label("Remove").small().ghost().disabled(busy).on_click(
                        move |_, window, cx| {
                            let (outliner, (url, account)) = &remove;
                            outliner.update(cx, |this, cx| this.security_remove(url, account, RECOVERY_KIT, window, cx)).ok();
                        },
                    ))
                })
                .into_any_element()
        })
        .keywords(["recovery kit", "words", "mnemonic", "print", "paper"]);
        match words {
            Some(words) => row.description(format!("Your 24 words, shown once: {words}")),
            None => row.description("24 words to print or write down and keep offline. A new kit replaces the old one."),
        }
    };
    group.item(password.item()).item(kit.item())
}

/// For a device without the account key: recovery words or the password unlock it.
fn unlock_row(entity: &Entity<Outliner>, key: &(String, String), busy: bool) -> Row {
    let (outliner, key) = (entity.downgrade(), key.clone());
    Row::new("Unlock This Device", move |_, cx| {
        let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
        let input = entity.read(cx).security.recover.clone();
        let (outliner, (url, account)) = (outliner.clone(), key.clone());
        v_stack()
            .gap_2()
            .child(div().w(ui(280.)).child(Input::new(&input).mask_toggle().small()))
            .child(Button::new("security-unlock").label("Unlock").small().outline().disabled(busy).on_click(move |_, window, cx| {
                outliner.update(cx, |this, cx| this.security_unlock(&url, &account, window, cx)).ok();
            }))
            .into_any_element()
    })
    .description("Approve this device from another of your devices in Settings > Server, or type the account's Recovery Kit words or recovery password.")
    .keywords(["unlock", "recover", "recovery", "lost device"])
}

fn method_label(method: &str) -> &str {
    match method {
        RECOVERY_PASSWORD => "recovery password",
        RECOVERY_KIT => "Recovery Kit",
        RECOVERY_PASSKEY => "passkey",
        other => other,
    }
}
