/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// App lock: when on, Kastalia starts locked and locks again after it is left idle, or as soon as
// its window loses focus. A locked window shows only the organization pack's logo, the graph's name and
// an Unlock button; nothing else is drawn, so nothing can be read or edited. It unlocks with the
// system's own prompt (Windows Hello, Touch ID, or the account password) where Kastalia can show
// one, or with a PIN kept for this app only. Sync and agents keep working while it is locked.
//
// App lock guards the open app, not the files: graph.db stays plaintext on disk, which full-disk
// encryption covers.

/* === Imports === */

// Standard Library Imports
use std::time::{Duration, Instant};

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use kastalia_crypto::unlock::Params;

// Local Imports
use crate::app::Outliner;
use crate::components::v_stack;
use crate::settings::{AppLock, Unlock};
use crate::theme::{serif_family, ui};

/* === Constants === */

/// How often the idle time is checked.
const CHECK: Duration = Duration::from_secs(10);

/// The keychain entry of the app PIN: a random salt and the PIN's Argon2id key, in hex.
const PIN_KEY: &str = "app-lock|pin";

/// The shortest PIN accepted.
pub(crate) const MIN_PIN: usize = 4;

/// Salt bytes in the stored PIN.
const SALT_LEN: usize = 16;

/// Argon2id costs for the PIN: the normal ones, or cheap ones so tests stay fast.
const PIN_COST: Params = if cfg!(test) {
    Params { memory_kib: 64, passes: 1, lanes: 1 }
} else {
    Params {
        memory_kib: 64 * 1024,
        passes: 3,
        lanes: 1,
    }
};

/* === Structs === */

/// Whether the app is locked, and what the lock screen holds.
pub(crate) struct LockState {
    pub(crate) locked: bool,
    last_active: Instant,
    pin: Entity<InputState>,
    error: Option<SharedString>,

    /// Whether an unlock prompt or PIN check is running.
    checking: bool,
    _ticker: Option<Task<()>>,
}

/* === Implementations === */

impl LockState {
    pub(crate) fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            locked: false,
            last_active: Instant::now(),
            pin: cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("PIN")),
            error: None,
            checking: false,
            _ticker: None,
        }
    }
}

impl Outliner {
    /// Locks at launch when app lock is on, and starts watching for idle time and lost focus.
    pub(crate) fn start_app_lock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.lock.enabled {
            self.lock_app(window, cx);
        }
        let pin = self.lock.pin.clone();
        let entered = cx.subscribe_in(&pin, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.unlock_app(window, cx);
            }
        });
        let blurred = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() && this.settings.lock.enabled && this.settings.lock.after == 0 {
                this.lock_app(window, cx);
            }
        });
        self.push_subscriptions([entered, blurred]);
        self.lock._ticker = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(CHECK).await;
                let alive = this.update_in(cx, |this, window, cx| {
                    let lock = this.settings.lock;
                    let idle = Duration::from_secs(u64::from(lock.after) * 60);
                    let due = lock.enabled && lock.after != AppLock::NEVER && lock.after > 0;
                    if due && !this.lock.locked && this.lock.last_active.elapsed() >= idle {
                        this.lock_app(window, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    /// Notes input, which keeps an idle lock away.
    pub(crate) fn note_activity(&mut self) {
        self.lock.last_active = Instant::now();
    }

    /// Locks the window now, when app lock is on: open dialogs close and typing is kept.
    pub(crate) fn lock_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings.lock.enabled || self.lock.locked {
            return;
        }
        self.commit_text(window, cx);
        self.stop_editing();
        window.close_all_dialogs(cx);
        // Notifications Can Quote the Graph, So None Stays Over the Lock Screen.
        window.clear_notifications(cx);
        self.lock.locked = true;
        self.lock.error = None;
        self.lock.pin.update(cx, |input, cx| input.set_value("", window, cx));
        if self.settings.lock.with == Unlock::Pin {
            self.lock.pin.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    /// Asks the system prompt, or checks the typed PIN, and unlocks when it passes.
    pub(crate) fn unlock_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.lock.locked || self.lock.checking {
            return;
        }
        let checking: Task<Result<(), String>> = match self.settings.lock.with {
            Unlock::System => {
                let prompt = system::prompt();
                cx.background_spawn(prompt)
            }
            Unlock::Pin => {
                let typed = self.lock.pin.read(cx).value().to_string();
                let stored = self.secrets.get(PIN_KEY);
                cx.background_spawn(async move { check_pin(stored.as_deref(), &typed) })
            }
        };
        self.lock.checking = true;
        self.lock.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = checking.await;
            this.update_in(cx, |this, window, cx| {
                this.lock.checking = false;
                match outcome {
                    Ok(()) => {
                        this.lock.locked = false;
                        this.note_activity();
                        this.lock.pin.update(cx, |input, cx| input.set_value("", window, cx));
                        window.focus(&this.focus, cx);
                    }
                    Err(error) => {
                        this.lock.error = Some(error.into());
                        this.lock.pin.update(cx, |input, cx| input.set_value("", window, cx));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Whether a PIN is set for app lock.
    pub(crate) fn has_app_pin(&self) -> bool {
        self.secrets.get(PIN_KEY).is_some()
    }

    /// Keeps `pin` as the app PIN, through Argon2id with a fresh salt; the hashing runs off the
    /// UI thread. `done` gets the outcome.
    pub(crate) fn set_app_pin(
        &mut self, pin: String, window: &mut Window, cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<(), String>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let hashing = cx.background_spawn(async move { pin_record(&pin) });
        cx.spawn_in(window, async move |this, cx| {
            let record = hashing.await;
            this.update_in(cx, |this, window, cx| {
                let saved = record.and_then(|record| {
                    this.secrets.set(PIN_KEY, &record).map(drop).map_err(|error| format!("Cannot keep the PIN: {error}"))
                });
                done(this, saved, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// The lock screen, drawn instead of everything else while locked.
    pub(crate) fn render_lock(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let pack = crate::pack::Pack::get(cx);
        let logo = pack.crisp_logo(crate::pack::Treatment::Transparent, palette.dark, px(64.));
        let pin = self.settings.lock.with == Unlock::Pin;
        let checking = self.lock.checking;
        let label = if checking { "Checking…" } else { "Unlock" };
        v_stack()
            .id("app-lock")
            .size_full()
            .items_center()
            .justify_center()
            .gap_4()
            .bg(palette.ground)
            .text_color(palette.ink)
            .children(logo.map(|logo| img(logo).size(px(64.))))
            .child(div().font_family(serif_family()).text_size(ui(22.)).child(self.graph_name.clone()))
            .child(div().text_size(ui(13.)).text_color(palette.muted).child(format!("{} is locked.", pack.name())))
            .when(pin, |screen| screen.child(div().w(ui(220.)).child(Input::new(&self.lock.pin))))
            .child(
                Button::new("app-unlock")
                    .label(label)
                    .primary()
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| this.unlock_app(window, cx))),
            )
            .children(self.lock.error.clone().map(|error| div().text_size(ui(13.)).text_color(palette.danger).child(error)))
            .into_any_element()
    }
}

/* === Private Functions === */

/// What the keychain keeps for `pin`: a random salt and the PIN's Argon2id key, in hex.
fn pin_record(pin: &str) -> Result<String, String> {
    if pin.chars().count() < MIN_PIN {
        return Err(format!("Use at least {MIN_PIN} characters."));
    }
    let mut salt = [0; SALT_LEN];
    salt.copy_from_slice(&kastalia_crypto::Key::random().map_err(|error| error.to_string())?.as_bytes()[..SALT_LEN]);
    let key = kastalia_crypto::unlock::password_key(pin, &salt, PIN_COST).map_err(|error| error.to_string())?;
    Ok(salt.iter().chain(key.as_bytes()).map(|byte| format!("{byte:02x}")).collect())
}

/// Whether `typed` is the PIN `stored` holds, as Argon2id would derive it.
fn check_pin(stored: Option<&str>, typed: &str) -> Result<(), String> {
    let stored = stored.ok_or("No PIN is set; unlock with the system instead, or set one in Settings > Security.")?;
    let bytes: Option<Vec<u8>> =
        (0..stored.len()).step_by(2).map(|at| stored.get(at..at + 2).and_then(|pair| u8::from_str_radix(pair, 16).ok())).collect();
    let bytes = bytes.filter(|bytes| bytes.len() == SALT_LEN + 32).ok_or("The stored PIN is damaged; set a new one.")?;
    let key = kastalia_crypto::unlock::password_key(typed, &bytes[..SALT_LEN], PIN_COST).map_err(|error| error.to_string())?;
    // Every Byte Is Compared, So the Time Taken Says Nothing About How Much Matched.
    let differs = key.as_bytes().iter().zip(&bytes[SALT_LEN..]).fold(0u8, |acc, (a, b)| acc | (a ^ b));
    match differs {
        0 => Ok(()),
        _ => Err("That PIN is not right.".into()),
    }
}

/* === System Prompt === */

mod system {
    //! The operating system's own unlock prompt.

    use std::future::Future;

    /// Shows the prompt; resolves once the person answers it.
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    pub(super) fn prompt() -> impl Future<Output = Result<(), String>> + Send + 'static {
        use robius_authentication::{Context, Error, PolicyBuilder, Text, WindowsText};
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let sender = std::sync::Mutex::new(Some(sender));
        let started = PolicyBuilder::new().build().ok_or_else(|| "No unlock method is available.".to_owned()).and_then(|policy| {
            let text = Text {
                android: robius_authentication::AndroidText {
                    title: "Unlock",
                    subtitle: None,
                    description: None,
                },
                apple: concat!("unlock ", crate::product!()),
                windows: WindowsText::new(concat!("Unlock ", crate::product!()), "Confirm it is you to open your notes.")
                    .ok_or("bad prompt text")?,
            };
            Context::new(())
                .authenticate(text, &policy, move |result| {
                    if let Some(sender) = sender.lock().ok().and_then(|mut sender| sender.take()) {
                        let _ = sender.send(result);
                    }
                })
                .map_err(|error| format!("{error:?}"))
        });
        async move {
            started?;
            match receiver.await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(Error::UserCanceled)) => Err("Unlock was canceled.".into()),
                Ok(Err(Error::Unavailable)) => Err("This computer offers no unlock prompt; use a PIN in Settings > Security.".into()),
                Ok(Err(_)) => Err("Unlock did not succeed.".into()),
                Err(_) => Err("The unlock prompt closed.".into()),
            }
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    pub(super) fn prompt() -> impl Future<Output = Result<(), String>> + Send + 'static {
        std::future::ready(Err(concat!(
            "This system offers no unlock prompt to ",
            crate::product!(),
            "; set a PIN in Settings > Security."
        )
        .to_owned()))
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn a_pin_checks_against_its_record_only() {
        let record = pin_record("2468").unwrap();
        assert_eq!(record.len(), (SALT_LEN + 32) * 2);
        assert!(check_pin(Some(&record), "2468").is_ok());
        assert!(check_pin(Some(&record), "2469").is_err());
        assert!(check_pin(None, "2468").is_err(), "no PIN set");
        assert!(check_pin(Some("zz"), "2468").is_err(), "a damaged record");
        assert!(pin_record("12").is_err(), "too short");
        assert_ne!(pin_record("2468").unwrap(), record, "a fresh salt each time");
    }
}
