/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Settings > Profile: the name other people see for this person. It identifies nobody, which an
// account's keys do, so it is optional and the system's user name stands in for it. Every server
// account of this device is given the name when it changes here, or at its next check when its server
// cannot be reached; a name another of the person's devices gave the account is left alone.

/* === Imports === */

// Third Party Imports
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::setting::{SettingGroup, SettingPage};
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::connect::ServerSession;
use crate::settings::Settings;
use crate::settings_dialog::{Page, Row, page, reader, writer};
use crate::theme::ui;

/* === Constants === */

/// The longest name kept, in characters.
const LONGEST: usize = 60;

/* === Implementations === */

impl Outliner {
    /// The name others see for this person.
    pub(crate) fn display_name(&self) -> String {
        let name = self.settings.name.as_deref().map(str::trim).filter(|name| !name.is_empty());
        name.map_or_else(system_user, |name| name.chars().take(LONGEST).collect())
    }

    /// Changes the name others see; an empty one goes back to the system's.
    pub(crate) fn set_name(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let name: String = name.trim().chars().take(LONGEST).collect();
        let name = (!name.is_empty()).then_some(name);
        if self.settings.name != name {
            self.settings.name = name;
            self.save_settings();
        }
        self.name_changed(window, cx);
    }

    /// Shows the name in Settings everywhere, and gives it to the accounts that have another one.
    pub(crate) fn name_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.settings.name.clone().unwrap_or_default();
        if self.name_input.read(cx).value() != shown.as_str() {
            self.name_input.update(cx, |input, cx| input.set_value(shown, window, cx));
        }
        let name = self.display_name();
        let old: Vec<(String, String)> = self
            .registry
            .servers
            .iter()
            .filter(|server| server.named != self.settings.name)
            .map(|server| (server.url.clone(), server.account.clone()))
            .collect();
        for (url, account) in &old {
            self.registry.name_account(url, account, &name);
        }
        if !old.is_empty() {
            self.save_registry();
            for session in self.sessions().into_iter().filter(|session| old.contains(&session.key())) {
                self.check_account(session, window, cx);
            }
        }
        // This Device's Server Takes the Name as It Is Signed In To.
        if self.peers.shares_here() {
            self.this_device();
        }
        cx.notify();
    }

    /// The name the account of `session` still has to be given, after the setting it comes from.
    pub(crate) fn unsent_name(&self, session: &ServerSession) -> Option<(Option<String>, String)> {
        let server = self.registry.server(&session.url, &session.account)?;
        (server.named != self.settings.name).then(|| (self.settings.name.clone(), self.display_name()))
    }
}

/* === Public Functions === */

/// The Name field, which saves on Enter and when it loses focus.
pub(crate) fn name_input(settings: &Settings, window: &mut Window, cx: &mut Context<Outliner>) -> (Entity<InputState>, Subscription) {
    let name = settings.name.clone().unwrap_or_default();
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(system_user()).default_value(name));
    let saving = cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| {
        if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
            let name = input.read(cx).value().to_string();
            this.set_name(&name, window, cx);
        }
    });
    (input, saving)
}

/// The Profile page: the name, and what it is for.
pub(crate) fn settings_page(entity: &Entity<Outliner>, cx: &App) -> SettingPage {
    let input = entity.read(cx).name_input.clone();
    let name = Row::new("Name", move |_, _| div().w(ui(220.)).child(Input::new(&input).small()))
        .description(
            "What people you share graphs with see. Optional: your computer's user name is used until you set one. \
             Graphs others shared with you keep the name you joined with.",
        )
        .keywords(["user", "username", "display name", "account", "identity", "share"])
        .resets(
            reader(entity, false, |this, _| this.settings.name.is_some()),
            writer(entity, |this, window, cx| this.set_name("", window, cx)),
        );
    page(Page::Profile.title()).group(SettingGroup::new().item(name.managed("name").item()))
}

/* === Private Functions === */

/// The person's user name, as the system knows it.
fn system_user() -> String {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .ok()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "Someone".into())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    // Named One by One: a Glob Would Bring In `gpui_kit::test` in Place of the Standard `#[test]`.
    use super::system_user;
    use crate::app::tests::{act, open};
    use crate::settings_dialog::Page;
    use gpui_kit::TestAppContext;
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::test::TestWindowExt as _;
    use kastalia_registry::{Auth, Remote, Server};

    const URL: &str = "https://notes.example";

    #[gpui_kit::test]
    fn a_name_typed_in_settings_reaches_the_accounts_and_their_graphs(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let data = tempfile::tempdir().unwrap();
        outliner.update(cx, |this, _| this.data_dir = data.path().to_owned());
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.switch_graph("Team", window, cx)));
        outliner.update(cx, |this, _| {
            assert_eq!(this.display_name(), system_user(), "nobody has to set a name");
            this.registry.sign_in(Server {
                url: URL.into(),
                account: "me".into(),
                name: "ricca".into(),
                ..Server::default()
            });
            let remote = Remote {
                url: URL.into(),
                account: "me".into(),
                auth: Auth::Token,
                name: "ricca".into(),
                ..Remote::default()
            };
            this.registry.add_remote("Team", remote).unwrap();
        });
        // GPUI Tells Only an Active Window That a Field Lost Focus.
        act(window, cx, |window, _| window.activate_window());
        let handle = outliner.downgrade();
        act(window, cx, |window, cx| crate::settings_dialog::open(window, cx, handle, Some(Page::Profile)));
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| this.name_input.update(cx, |input, cx| input.focus(window, cx)));
        });
        act(window, cx, |window, cx| window.input("  Riccardo ", cx));
        // Leaving the Field Is Enough.
        act(window, cx, |window, cx| window.close_dialog(cx));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| window.focus(&this.focus, cx)));
        let names = |cx: &mut TestAppContext| {
            outliner.read_with(cx, |this, _| {
                let server = this.registry.server(URL, "me").unwrap();
                (this.settings.name.clone(), server.name.clone(), this.registry.get("Team").unwrap().remotes[0].name.clone())
            })
        };
        assert_eq!(names(cx), (Some("Riccardo".into()), "Riccardo".into(), "Riccardo".into()));
        outliner.read_with(cx, |this, _| {
            let server = this.registry.server(URL, "me").unwrap();
            assert_eq!(server.named, None, "the server was not reached, so the account is given the name later");
        });

        // An Empty Name Goes Back to the System's, but Never Over One That Was Not Set Here.
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.set_name(" ", window, cx)));
        assert_eq!(names(cx).0, None);
        outliner.read_with(cx, |this, cx| assert_eq!(this.name_input.read(cx).value(), ""));
        outliner.update(cx, |this, _| this.registry.name_account(URL, "me", "Set on My Laptop"));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.set_name("", window, cx)));
        assert_eq!(names(cx).1, "Set on My Laptop");
    }
}
