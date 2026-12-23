/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Settings > Security: whether the app locks, how it unlocks, and the lock that marks graphs synced end
// to end encrypted. An account's devices and Recovery Phrase are in Settings > Server.

/* === Imports === */

// Standard Library Imports
use std::rc::Rc;

// Third Party Imports
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::setting::{SettingGroup, SettingPage};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::components::h_stack;
use crate::settings::{AppLock, Unlock};
use crate::settings_dialog::{Pick, Row, dropdown, page, switch};
use crate::theme::{Palette, ui};

/* === Structs === */

/// What the Security page shows and what its fields hold.
pub(crate) struct SecurityState {
    /// A new app PIN.
    app_pin: Entity<InputState>,

    /// The last outcome of an app lock change.
    lock_note: Option<String>,
}

/* === Implementations === */

impl SecurityState {
    pub(crate) fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            app_pin: cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("New PIN")),
            lock_note: None,
        }
    }
}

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

/// The Security page: the app lock, and whether agents may pair.
pub(crate) fn settings_page(entity: &Entity<Outliner>, cx: &App) -> SettingPage {
    let page = page("Security").group(app_lock_group(entity, entity.read(cx)));
    if crate::policy::get().pairing() {
        return page;
    }
    let pairing = Row::text("Agent Pairing").locked("agents.pairing", &false.into());
    page.group(SettingGroup::new().item(pairing.item()))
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
