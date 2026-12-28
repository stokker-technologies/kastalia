/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Signing this device in to a server: the first screen, Add Server and the steps after them. Someone
// new types a setup code or an invite, or pastes a share link, and gets a Recovery Phrase. Someone who
// has an account there shows a code to type on a device that is signed in, or types the phrase. A server
// with a login service opens the browser first, which tells whether the person is new.

/* === Imports === */

// Standard Library Imports
use std::future::Future;
use std::sync::Arc;

// Third Party Imports
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use kastalia_crypto::phrase::RecoveryPhrase;
use kastalia_engine::sync::account::{self, NewAccount, Proven, SignedIn};
use kastalia_engine::sync::login::{self, LoggedIn};
use kastalia_engine::sync::sharing::Invitation;
use kastalia_engine::sync::{ServerAddress, ShareLink, server_url};
use kastalia_protocol::server::v2::CodeKind;
use tokio::sync::oneshot;

// Local Imports
use crate::add_graph::AddMode;
use crate::app::Outliner;
use crate::components::{h_stack, label, v_stack};
use crate::connect::{Attempt, ServerSession};
use crate::dialog::{Confirm, Form};
use crate::phrase::{Keep, words_field};
use crate::theme::{mono_family, ui};

/* === Constants === */

/// How the address of a server on someone's own device starts. It has no accounts to come back to.
const TUNNEL: &str = "iroh:";

/// What to know before connecting to a server again whose old accounts its new version does not read.
const UPGRADED: &str = "The new version starts empty. The server sets the old data aside for 30 days before deleting it, and your graphs on this device are still here. Connect with a new setup code or invite, then publish them again. If another of your devices has done that already, connect with that one.";

/* === Structs === */

/// What the sign-in dialog shows and what its fields hold.
pub(crate) struct SignInForm {
    pub(crate) url: Entity<InputState>,
    code: Entity<InputState>,
    words: Entity<InputState>,
    step: Step,

    /// On the first screen, where graphs should live.
    home: Home,

    /// Whether the person has an account on the server; `None` until they say so.
    returning: Option<bool>,

    /// The servers this device has an account on whose keys an older version kept. Their new version
    /// starts empty, so the person needs a new account there.
    upgraded: Vec<String>,

    /// The server at hand, as its address and the name it gives itself.
    server: (String, String),

    /// What a pasted share link opens, for a new account.
    invitation: Option<Arc<Invitation>>,

    /// The login service of the server at hand, by name; empty without one.
    provider: String,

    /// The page of the login service, while the browser is there.
    page: Option<String>,

    /// The finished login. An account can be made with it for an hour.
    login: Option<String>,

    /// Whether the login leaves the account it has, whose graphs the person cannot open any more.
    start_again: bool,

    /// The code to type on another device, and what keeps this device asking whether someone did:
    /// dropping it ends that, so the code is not announced any longer.
    shown: Option<(String, oneshot::Sender<()>)>,

    /// The account a Recovery Phrase opened, whose keys were changed without it.
    proven: Option<Proven>,
    attempt: Attempt,
    open: bool,
}

/* === Enums === */

/// Where someone's graphs should live, in the order the first screen offers it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Home {
    #[default]
    Local,
    OwnServer,

    /// The service the organization pack names.
    Hosted,
}

/// Where a sign-in stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// Welcome: where graphs should live.
    Welcome,
    /// The server's address, and whether the person is new there.
    Server,
    /// The login service, in the browser.
    Browser,
    /// A code to type on another device.
    Unlock,
    /// A new account for a login that has one.
    StartAgain,
    /// The Recovery Phrase, typed.
    Phrase,
    /// The account's keys were changed without the phrase.
    Replaced,
    /// The new account's Recovery Phrase, shown.
    Keep,
}

/// How a device got into an account, which decides what is shown next.
enum Way {
    /// A new account, and the graph of the share link that made it, as id and name.
    New(Option<(String, String)>),
    Code,
    Phrase,
}

/* === Implementations === */

impl SignInForm {
    pub(crate) fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            url: cx.new(|cx| InputState::new(window, cx).placeholder("sync.example.com")),
            code: cx.new(|cx| InputState::new(window, cx).placeholder("Setup code or invite")),
            words: words_field(window, cx),
            step: Step::Server,
            home: Home::default(),
            returning: None,
            upgraded: Vec::new(),
            server: Default::default(),
            invitation: None,
            provider: String::new(),
            page: None,
            login: None,
            start_again: false,
            shown: None,
            proven: None,
            attempt: Attempt::default(),
            open: false,
        }
    }

    /// The share link pasted into either field.
    fn link(&self, cx: &App) -> Option<ShareLink> {
        ShareLink::parse(&self.url.read(cx).value()).or_else(|| ShareLink::parse(&self.code.read(cx).value()))
    }

    /// Where the server is, whose token this device does not have yet.
    fn address(&self) -> ServerAddress {
        ServerAddress {
            url: self.server.0.clone(),
            token: String::new(),
        }
    }
}

impl Outliner {
    /// The first screen: whether graphs stay on this device or sync with a server.
    pub(crate) fn open_first_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sign_in.home = Home::Local;
        self.open_sign_in(Step::Welcome, window, cx);
    }

    /// Add Server: signs this device in to a server. Signing in adds no graph: graphs come here from
    /// Add Graph, or by Publish to Server.
    pub(crate) fn open_add_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_sign_in(Step::Server, window, cx);
        self.sign_in.url.update(cx, |input, cx| input.focus(window, cx));
    }

    fn open_sign_in(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        let form = &mut self.sign_in;
        form.step = step;
        form.open = true;
        form.attempt.give_up();
        (form.returning, form.shown) = (None, None);
        (form.proven, form.invitation) = (None, None);
        (form.page, form.login, form.start_again) = (None, None, false);
        form.provider.clear();
        for field in [&form.code, &form.words] {
            field.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.sign_in.upgraded = self.upgraded_servers();
        self.keep = None;
        self.server.error = None;
        self.server.busy = false;
        // The Organization Pack Can Name the Server Its People Use, So They Only Need a Code.
        let url = crate::pack::Pack::get(cx).default_server().map(|preset| preset.url.clone()).unwrap_or_default();
        self.sign_in.url.update(cx, |input, cx| input.set_value(url, window, cx));
        let outliner = cx.entity().downgrade();
        let (title, body, confirm, dismiss) = (outliner.clone(), outliner.clone(), outliner.clone(), outliner.clone());
        let held = outliner.clone();
        Form::new("", move |window, cx| {
            outliner.update(cx, |this, cx| this.continue_sign_in(window, cx)).ok();
        })
        .title(move |cx| title.upgrade().map(|this| this.read(cx).sign_in_title()).unwrap_or_default())
        .body(move |_, cx| {
            body.upgrade().map_or_else(|| div().into_any_element(), |this| this.read(cx).render_sign_in(this.downgrade(), cx))
        })
        .confirm(move |cx| confirm.upgrade()?.read(cx).sign_in_confirm(cx))
        .on_dismiss(move |_, cx| {
            dismiss.update(cx, |this, _| this.leave_sign_in()).ok();
        })
        .hold(move |cx| held.upgrade().is_some_and(|this| this.read(cx).keep.is_some()))
        .keep_open()
        .open(window, cx);
    }

    fn sign_in_title(&self) -> SharedString {
        match self.sign_in.step {
            Step::Welcome => format!("Welcome to {}", crate::pack::label()).into(),
            // Without a Phrase to Keep, the Account Is Being Made.
            Step::Keep if self.keep.is_some() => "Keep Your Recovery Phrase".into(),
            Step::Server | Step::Keep => "Connect This Device to Your Server".into(),
            Step::Browser => format!("Log In to {}", self.sign_in.server.1).into(),
            Step::Unlock => "Unlock Your Graphs".into(),
            Step::StartAgain => "Start Again?".into(),
            Step::Phrase => "Type Your Recovery Phrase".into(),
            Step::Replaced => "Someone Changed This Account's Keys".into(),
        }
    }

    /// Gives up what the dialog waited for. An account that is being made is still kept once it is
    /// there, because its code is used up.
    fn leave_sign_in(&mut self) {
        self.sign_in.open = false;
        if self.sign_in.step != Step::Keep || !self.sign_in.attempt.busy {
            self.sign_in.attempt.give_up();
            self.keep = None;
        }
        (self.sign_in.proven, self.sign_in.shown, self.sign_in.page) = (None, None, None);
    }

    fn sign_in_confirm(&self, cx: &App) -> Option<Confirm> {
        let form = &self.sign_in;
        let ready = !form.attempt.busy && !self.server.busy;
        let (label, filled) = match form.step {
            Step::Welcome => ("Continue", true),
            Step::Server => ("Continue", form.link(cx).is_some() || !form.url.read(cx).value().trim().is_empty()),
            // The Browser or Another Device Does the Work.
            Step::Browser | Step::Unlock => return None,
            Step::StartAgain => return Some(Confirm::danger("Start Again").enabled(ready)),
            Step::Phrase => ("Unlock", !form.words.read(cx).value().trim().is_empty()),
            Step::Replaced => ("Take It Back", true),
            Step::Keep => ("Continue", self.keep.as_ref().is_some_and(|keep| keep.phrase(cx).is_some())),
        };
        Some(Confirm::primary(label).enabled(ready && filled))
    }

    /// Whether the person has no account on the server yet, once that is known. A share link is for
    /// someone new unless they say otherwise.
    fn is_new_here(&self, cx: &App) -> Option<bool> {
        let link = self.sign_in.link(cx);
        match &link {
            Some(link) if link.url.starts_with(TUNNEL) => Some(true),
            _ => self.sign_in.returning.map(|returning| !returning).or(link.map(|_| true)),
        }
    }

    fn render_sign_in(&self, outliner: WeakEntity<Self>, cx: &App) -> AnyElement {
        let palette = self.palette;
        let form = &self.sign_in;
        let body = match form.step {
            Step::Welcome => self.render_first_screen(outliner, cx),
            Step::Server => self.render_server_step(outliner, cx),
            Step::Browser => self.render_browser_step(outliner),
            Step::StartAgain => v_stack()
                .gap_3()
                .child(div().child(format!("You get a new, empty account on {}.", form.server.1)))
                .child(div().text_size(ui(13.)).text_color(palette.muted).child(
                    "Nobody can open your old graphs there without one of your devices or your Recovery Phrase, not even the people who run it. They are deleted in 30 days, unless you find one of those before then. Graphs on this device stay.",
                ))
                .child(self.render_back(outliner)),
            Step::Unlock => self.render_unlock(outliner),
            Step::Phrase => v_stack()
                .gap_3()
                .child(div().child(format!("The 12 words you kept when you first connected to {}.", form.server.1)))
                .child(Input::new(&form.words).mask_toggle().small())
                .child(self.render_back(outliner)),
            Step::Replaced => {
                v_stack().gap_2().child(div().child("In the last 7 days, someone replaced them without this Recovery Phrase.")).child(
                    div().text_size(ui(13.)).text_color(palette.muted).child(
                        "If that was not you, take the account back. It gets new keys, and every other device is logged out. You then add your own devices again.",
                    ),
                )
            }
            Step::Keep if self.keep.is_none() => div().child(format!("Connecting to {}…", form.server.1)),
            Step::Keep => div().child(self.render_keep(outliner)),
        };
        let error = form.attempt.error.clone().or_else(|| self.server.error.clone());
        v_stack()
            .gap_3()
            .text_size(ui(14.))
            .child(body)
            .when_some(error, |body, error| body.child(div().text_size(ui(13.)).text_color(palette.danger).child(error)))
            .into_any_element()
    }

    /// The way back to the code, for someone who has another device after all.
    fn render_back(&self, outliner: WeakEntity<Self>) -> Div {
        let back = Button::new("sign-in-back").label("Use a Code Instead").small().ghost().disabled(self.sign_in.attempt.busy);
        h_stack().child(back.on_click(move |_, window, cx| {
            outliner.update(cx, |this, cx| this.show_sign_in_code(window, cx)).ok();
        }))
    }

    fn render_first_screen(&self, outliner: WeakEntity<Self>, cx: &App) -> Div {
        let hosted = crate::pack::Pack::get(cx).hosted_server().map(|preset| {
            let text = preset.description.clone().unwrap_or_else(|| "Hosted. Opens your browser to log in.".to_owned());
            self.choice("first-hosted", preset.name.clone(), text)
        });
        v_stack().gap_3().child(div().child("Where should your graphs live? You can change this at any time.")).child(
            RadioGroup::vertical("first-screen")
                .selected_index(Some(self.sign_in.home as usize))
                .child(self.choice("first-local", "Stay Local", "No account. Everything stays on this device."))
                .child(self.choice("first-server", "Use My Own Server", "No account. One that you or your team runs."))
                .children(hosted)
                .on_click(move |index, _, cx| {
                    let home = [Home::Local, Home::OwnServer, Home::Hosted].get(*index).copied().unwrap_or_default();
                    outliner
                        .update(cx, |this, cx| {
                            this.sign_in.home = home;
                            cx.notify();
                        })
                        .ok();
                }),
        )
    }

    /// What to do while the browser is at the login service.
    fn render_browser_step(&self, outliner: WeakEntity<Self>) -> Div {
        let form = &self.sign_in;
        let palette = self.palette;
        let failed = form.attempt.error.is_some();
        let text = match (failed, form.provider.as_str()) {
            (true, _) => "The login did not finish.".to_owned(),
            (false, "") => format!("Connecting to {}…", form.server.1),
            (false, provider) => format!("Log in with {provider} in your browser. This goes on by itself once you are done."),
        };
        let again = Button::new("sign-in-browser")
            .label(if failed { "Try Again" } else { "Open Browser Again" })
            .small()
            .outline()
            .disabled(!failed && form.page.is_none())
            .on_click(move |_, window, cx| {
                outliner
                    .update(cx, |this, cx| match this.sign_in.page.clone() {
                        Some(page) if this.sign_in.attempt.busy => cx.open_url(&page),
                        _ => this.log_in_with_browser(window, cx),
                    })
                    .ok();
            });
        v_stack()
            .gap_3()
            .child(div().child(text))
            .child(div().text_size(ui(13.)).text_color(palette.muted).child("Your login says who you are. It never opens your graphs."))
            .child(h_stack().child(again))
    }

    fn choice(&self, id: &'static str, title: impl Into<SharedString>, text: impl Into<SharedString>) -> Radio {
        // The Radio's Text Column Is as Wide as the Radio, Beside Its Indicator, So the Text Leaves That Room.
        Radio::new(id).w_full().label(title.into()).child(div().pr_6().text_size(ui(13.)).text_color(self.palette.muted).child(text.into()))
    }

    /// The server's address, then whether the person has an account there.
    fn render_server_step(&self, outliner: WeakEntity<Self>, cx: &App) -> Div {
        let palette = self.palette;
        let form = &self.sign_in;
        let link = form.link(cx);
        let typed = form.url.read(cx).value();
        let hint = match &link {
            Some(link) if link.url.starts_with(TUNNEL) => "A share link to a graph on someone's own device.".to_owned(),
            Some(link) => format!("A share link to a graph on {}.", link.url),
            None => address_hint(&typed),
        };
        let on_a_device = link.as_ref().is_some_and(|link| link.url.starts_with(TUNNEL));
        let known = link.as_ref().is_some_and(|link| self.sessions().iter().any(|session| session.url == link.url));
        let new_here = self.is_new_here(cx);
        let question = {
            let outliner = outliner.clone();
            RadioGroup::vertical("used-before")
                .selected_index(new_here.map(|new| usize::from(!new)))
                .child(self.choice("server-new", "With a Setup Code or Invite", "For your first device on this server."))
                .child(self.choice(
                    "server-returning",
                    "With Another Device or My Recovery Phrase",
                    "For an account you already have there. Your graphs on the server can then come to this device.",
                ))
                .on_click(move |index, window, cx| {
                    let returning = *index == 1;
                    outliner
                        .update(cx, |this, cx| {
                            this.sign_in.returning = Some(returning);
                            if !returning {
                                this.sign_in.code.update(cx, |input, cx| input.focus(window, cx));
                            }
                            cx.notify();
                        })
                        .ok();
                })
        };
        v_stack()
            .gap_1()
            .children(self.render_presets(outliner, cx))
            .child(label("Server Address or Share Link", &palette))
            .child(Input::new(&form.url).small())
            .child(div().text_size(ui(12.)).text_color(palette.faint).child(hint))
            .when(form.upgraded.contains(&server_url(&typed)), |body| {
                body.child(div().pt_2().child(label("This Server Was Upgraded", &palette))).child(div().text_size(ui(13.)).child(UPGRADED))
            })
            .when(!on_a_device && !known, |body| {
                body.child(div().pt_2().child(label("How Do You Want to Connect?", &palette))).child(question)
            })
            .when(new_here == Some(true) && link.is_none(), |body| {
                body.child(div().pt_2().child(label("Code", &palette))).child(Input::new(&form.code).small()).child(
                    div()
                        .text_size(ui(12.))
                        .text_color(palette.faint)
                        .child("A new server prints its setup code in its log. After that, its admins make invites."),
                )
            })
    }

    /// The servers the organization pack suggests.
    fn render_presets(&self, outliner: WeakEntity<Self>, cx: &App) -> Option<Div> {
        let palette = self.palette;
        let pack = crate::pack::Pack::get(cx);
        let (presets, radius) = (pack.servers().to_vec(), px(pack.radii().lg));
        let typed = server_url(&self.sign_in.url.read(cx).value());
        (!presets.is_empty()).then(|| {
            v_stack().gap_1().pb_2().child(label("Suggested Servers", &palette)).children(presets.into_iter().enumerate().map(
                |(row, preset)| {
                    let chosen = !typed.is_empty() && server_url(&preset.url) == typed;
                    let (outliner, url) = (outliner.clone(), preset.url.clone());
                    v_stack()
                        .id(("server-preset", row))
                        .px_2()
                        .py_1()
                        .rounded(radius)
                        .border_1()
                        .border_color(if chosen { palette.accent } else { palette.rule })
                        .hover(|row| row.bg(palette.plate.opacity(0.6)))
                        .child(
                            h_stack().gap_2().child(div().child(preset.name.clone())).child(
                                div().font_family(mono_family()).text_size(ui(12.)).text_color(palette.faint).child(preset.url.clone()),
                            ),
                        )
                        .when_some(preset.description.clone(), |row, description| {
                            row.child(div().text_size(ui(12.)).text_color(palette.muted).child(description))
                        })
                        .on_click(move |_, window, cx| {
                            outliner.update(cx, |this, cx| this.use_server_preset(&url, window, cx)).ok();
                        })
                },
            ))
        })
    }

    /// The code to type on a device that is signed in, or the way without one.
    fn render_unlock(&self, outliner: WeakEntity<Self>) -> Div {
        let form = &self.sign_in;
        let palette = self.palette;
        let again = {
            let outliner = outliner.clone();
            Button::new("sign-in-new-code").label("New Code").small().outline().disabled(form.attempt.busy).on_click(
                move |_, window, cx| {
                    outliner.update(cx, |this, cx| this.show_sign_in_code(window, cx)).ok();
                },
            )
        };
        let to_phrase = outliner.clone();
        let phrase = Button::new("sign-in-phrase").label("Use Recovery Phrase").small().outline().on_click(move |_, window, cx| {
            to_phrase
                .update(cx, |this, cx| {
                    // The Code on Screen Is Given Up.
                    this.sign_in.attempt.give_up();
                    (this.sign_in.step, this.sign_in.shown) = (Step::Phrase, None);
                    this.sign_in.words.update(cx, |input, cx| input.focus(window, cx));
                    cx.notify();
                })
                .ok();
        });
        let code = match &form.shown {
            Some((code, _)) => div().py_3().flex().justify_center().font_family(mono_family()).text_size(ui(30.)).child(code.clone()),
            None if form.attempt.error.is_some() => div().flex().justify_center().child(again),
            None => div().py_3().flex().justify_center().text_color(palette.muted).child("Getting a code…"),
        };
        let steps = match form.login {
            Some(_) => {
                "They are encrypted, so a device that already has them must unlock them. Type this code there. If it does not ask by itself, open Settings > Server > Add a Device."
            }
            None => {
                "They are encrypted, so a device that already has them must unlock them. There, open Settings > Server > Add a Device and type this code."
            }
        };
        // Only a Login Can Get Another Account by Itself; Without One, It Takes a New Invite.
        let start_again = form.login.is_some().then(|| {
            let start = Button::new("sign-in-start-again").label("Start Again…").small().ghost().on_click(move |_, _, cx| {
                outliner
                    .update(cx, |this, cx| {
                        this.sign_in.attempt.give_up();
                        (this.sign_in.step, this.sign_in.shown) = (Step::StartAgain, None);
                        cx.notify();
                    })
                    .ok();
            });
            h_stack()
                .gap_2()
                .child(div().flex_1().text_size(ui(13.)).text_color(palette.muted).child("Neither a device nor the phrase?"))
                .child(start)
        });
        v_stack()
            .gap_3()
            .child(div().child(steps))
            .child(code)
            .child(
                h_stack()
                    .gap_2()
                    .child(div().flex_1().text_size(ui(13.)).text_color(palette.muted).child("No other device at hand?"))
                    .child(phrase),
            )
            .children(start_again)
    }

    /// Fills in the address of a server the organization pack suggests or this device knows. One it was
    /// connected to has the person's account already, unless the server was upgraded since.
    pub(crate) fn use_server_preset(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.sign_in.attempt.error = None;
        let url = url.to_owned();
        if self.registry.servers.iter().any(|server| server.url == url) {
            self.sign_in.returning = Some(!self.sign_in.upgraded.contains(&url));
        }
        self.sign_in.url.update(cx, |input, cx| input.set_value(url, window, cx));
        cx.notify();
    }

    fn continue_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sign_in.attempt.error = None;
        self.server.error = None;
        match self.sign_in.step {
            Step::Welcome if self.sign_in.home == Home::Local => {
                self.leave_sign_in();
                window.close_dialog(cx);
            }
            Step::Welcome if self.sign_in.home == Home::Hosted => {
                let hosted = crate::pack::Pack::get(cx).hosted_server().map(|preset| (server_url(&preset.url), preset.name.clone()));
                if let Some(server) = hosted {
                    self.sign_in.server = server;
                    self.log_in_with_browser(window, cx);
                }
            }
            Step::Welcome => {
                self.sign_in.step = Step::Server;
                self.sign_in.url.update(cx, |input, cx| input.focus(window, cx));
            }
            Step::Server => self.connect_server(window, cx),
            Step::Browser | Step::Unlock => {}
            Step::StartAgain => {
                self.sign_in.start_again = true;
                self.keep_phrase(window, cx);
            }
            Step::Phrase => self.sign_in_with_phrase(window, cx),
            Step::Replaced => self.take_account_back(window, cx),
            Step::Keep => self.create_account(window, cx),
        }
        cx.notify();
    }

    fn sign_in_fail(&mut self, error: impl Into<String>, cx: &mut Context<Self>) {
        self.sign_in.attempt.error = Some(error.into());
        cx.notify();
    }

    /// Reads the address and what the person said about it, and goes on to the step that fits.
    fn connect_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let link = self.sign_in.link(cx);
        let url = link.as_ref().map_or_else(|| server_url(&self.sign_in.url.read(cx).value()), |link| link.url.clone());
        if url.is_empty() {
            return self.sign_in_fail("Enter the server's address.", cx);
        }
        if let Err(error) = crate::policy::get().server(&url) {
            return self.sign_in_fail(error, cx);
        }
        // Signed In There Already: the Link's Graph Joins That Account.
        if let Some(link) = &link
            && let Some(session) = self.sessions().into_iter().find(|session| session.url == url)
        {
            return self.accept_link(session, link.clone(), window, cx);
        }
        let new_here = self.is_new_here(cx);
        self.sign_in.server = (url.clone(), url.clone());
        if new_here == Some(false) {
            // It Logged Out Here and Kept Its Keys, So It Needs No Code.
            let kept =
                self.registry.servers.iter().find(|server| server.url == url && server.logged_out).map(|server| server.account.clone());
            if let Some(account) = kept
                && self.log_in_again(&url, &account, window, cx)
            {
                self.leave_sign_in();
                window.close_dialog(cx);
                return;
            }
        }
        // An Earlier Answer to the Question May Have Left a Code Behind.
        let code = if new_here == Some(true) { self.sign_in.code.read(cx).value().trim().to_owned() } else { String::new() };
        let address = self.sign_in.address();
        let asking = async move {
            let info = account::server_info(&address).await?;
            let invitation = match link {
                Some(link) => Some(Arc::new(Invitation::read(&address, link.secret).await?)),
                None if code.is_empty() => None,
                None => {
                    if account::check_code(&address, &code).await? == CodeKind::Share {
                        return Err(kastalia_engine::Error::Invalid("This code is part of a share link. Paste the whole link.".into()));
                    }
                    None
                }
            };
            Ok((info, invitation, !code.is_empty()))
        };
        self.sign_in_call(asking, window, cx, move |this, (info, invitation, has_code), window, cx| {
            this.sign_in.server.1 = if info.label.is_empty() { url.clone() } else { info.label };
            this.sign_in.invitation = invitation;
            // The Login Tells Whether the Person Is New. A Code Is From an Admin, and Goes First.
            if !info.provider.is_empty() && !has_code {
                return this.log_in_with_browser(window, cx);
            }
            match new_here {
                Some(false) => return this.show_sign_in_code(window, cx),
                Some(true) if has_code || this.sign_in.invitation.is_some() => {}
                Some(true) => return this.sign_in_fail("Enter the setup code or invite you were given.", cx),
                None => return this.sign_in_fail("Choose how you want to connect.", cx),
            }
            // Someone's Own Device Keeps No Locked Keys, So There Is No Phrase to Keep.
            if info.device {
                return this.create_account(window, cx);
            }
            this.keep_phrase(window, cx);
        });
    }

    /// Shows the Recovery Phrase of the account about to be made.
    fn keep_phrase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match Keep::new(&self.sign_in.server.0, true, window, cx) {
            Ok(keep) => (self.keep, self.sign_in.step) = (Some(keep), Step::Keep),
            Err(error) => self.sign_in_fail(error, cx),
        }
    }

    /// Opens the browser at the login service of the server at hand, and goes on once the person
    /// logged in there: with a new Recovery Phrase, or with the account they have.
    fn log_in_with_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.sign_in.step, self.sign_in.page, self.sign_in.login) = (Step::Browser, None, None);
        let address = self.sign_in.address();
        let beginning = async move {
            let info = account::server_info(&address).await?;
            if info.provider.is_empty() {
                return Err(kastalia_engine::Error::Sync("This server has no login service. Use a setup code or an invite.".into()));
            }
            Ok((info, login::begin(&address).await?))
        };
        self.sign_in_call(beginning, window, cx, |this, (info, begun), window, cx| {
            if !info.label.is_empty() {
                this.sign_in.server.1 = info.label;
            }
            this.sign_in.provider = info.provider;
            this.sign_in.page = Some(begun.url().to_owned());
            cx.open_url(begun.url());
            this.sign_in_call(async move { begun.wait().await }, window, cx, |this, LoggedIn { login, known }, window, cx| {
                // The Browser Has the Screen Now.
                window.activate_window();
                (this.sign_in.login, this.sign_in.page) = (Some(login), None);
                match known {
                    true => this.show_sign_in_code(window, cx),
                    false => this.keep_phrase(window, cx),
                }
            });
        });
    }

    /// Makes the account with the code or share link, and the phrase the person kept.
    fn create_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let phrase = self.keep.as_ref().and_then(|keep| keep.phrase(cx));
        if self.keep.is_some() && phrase.is_none() {
            return;
        }
        let (address, invitation) = (self.sign_in.address(), self.sign_in.invitation.clone());
        let code = self.sign_in.code.read(cx).value().trim().to_owned();
        let (login, start_again) = (self.sign_in.login.clone(), self.sign_in.start_again);
        let (name, device) = (self.display_name(), self.device_name());
        let graph = invitation.as_ref().map(|invitation| (invitation.graph.clone(), invitation.name.clone()));
        // From Here On the Code May Be Used Up, So the Account Is Kept Even if the Dialog Closes.
        self.sign_in.step = Step::Keep;
        let creating = async move {
            if invitation.is_none() && phrase.is_none() {
                return Err(kastalia_engine::Error::Invalid("Ask them for a share link.".into()));
            }
            let account = NewAccount {
                // A Code Typed Before the Login Opened the Browser Was Not Meant for It.
                code: if login.is_some() { "" } else { &code },
                invitation: invitation.as_deref(),
                login: login.as_deref(),
                start_again,
                phrase: phrase.as_deref(),
                name: &name,
                device: &device,
            };
            account::create_with(&address, account).await
        };
        self.sign_in_call(creating, window, cx, move |this, signed_in, window, cx| {
            this.keep = None;
            this.finish_sign_in(&signed_in, Way::New(graph), window, cx);
        });
    }

    /// Shows a code to type on a device that is signed in, and waits for it. A code that is used up
    /// makes room for a new one.
    fn show_sign_in_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sign_in.step = Step::Unlock;
        (self.sign_in.shown, self.sign_in.attempt.error) = (None, None);
        let (address, login) = (self.sign_in.address(), self.sign_in.login.clone().unwrap_or_default());
        let beginning = async move { Ok((account::server_info(&address).await?, account::show_code_for(&address, &login).await?)) };
        self.sign_in_call(beginning, window, cx, |this, (info, code), window, cx| {
            if !info.label.is_empty() {
                this.sign_in.server.1 = info.label;
            }
            let (shown, gone) = oneshot::channel();
            this.sign_in.shown = Some((code.text(), shown));
            let device = this.device_name();
            let waiting = async move {
                tokio::select! {
                    signed_in = code.wait(&device) => signed_in,
                    _ = gone => Ok(None),
                }
            };
            this.sign_in_call(waiting, window, cx, |this, signed_in, window, cx| {
                this.sign_in.shown = None;
                match signed_in {
                    Some(signed_in) => this.finish_sign_in(&signed_in, Way::Code, window, cx),
                    None => this.show_sign_in_code(window, cx),
                }
            });
        });
    }

    /// Opens the account with the typed Recovery Phrase.
    fn sign_in_with_phrase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(phrase) = RecoveryPhrase::parse(&self.sign_in.words.read(cx).value()) else {
            return self.sign_in_fail("These are not the 12 words of a Recovery Phrase. Check them for a typo.", cx);
        };
        let (address, device) = (self.sign_in.address(), self.device_name());
        let proving = async move {
            let proven = account::with_phrase(&address, &phrase).await?;
            match proven.replaced() {
                true => Ok((None, Some(proven))),
                false => Ok((Some(proven.finish(&device).await?), None)),
            }
        };
        self.sign_in_call(proving, window, cx, |this, (signed_in, replaced), window, cx| match signed_in {
            Some(signed_in) => this.finish_sign_in(&signed_in, Way::Phrase, window, cx),
            None => (this.sign_in.proven, this.sign_in.step) = (replaced, Step::Replaced),
        });
    }

    fn take_account_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(proven) = self.sign_in.proven.take() else {
            self.sign_in.step = Step::Phrase;
            return;
        };
        let device = self.device_name();
        self.sign_in_call(async move { proven.take_back(&device).await }, window, cx, |this, signed_in, window, cx| {
            this.finish_sign_in(&signed_in, Way::Phrase, window, cx);
        });
    }

    /// Keeps the new sign-in and shows what comes next: the shared graph, the graphs that can come
    /// here, or the devices to look over.
    fn finish_sign_in(&mut self, signed_in: &SignedIn, way: Way, window: &mut Window, cx: &mut Context<Self>) {
        let (url, label) = self.sign_in.server.clone();
        let session = match self.server_signed_in(url, label, signed_in, window, cx) {
            Ok(session) => session,
            Err(error) => return self.sign_in_fail(error, cx),
        };
        for field in [&self.sign_in.code, &self.sign_in.words] {
            field.update(cx, |input, cx| input.set_value("", window, cx));
        }
        let (open, link) = (self.sign_in.open, self.sign_in.link(cx));
        self.inform(match self.server.unpublished {
            0 => format!("Connected to {} as {}.", session.server, session.name),
            graphs => format!(
                "Connected to {} as {}. Publish {} again on the Graphs page: open its … menu and choose Publish to Server.",
                session.server,
                session.name,
                crate::graphs::count(graphs, "graph", "graphs")
            ),
        });
        if !open {
            return;
        }
        // The Dialog Stays Until the Shared Graph Is Here, So It Can Say What Went Wrong.
        if let Way::New(Some((graph, name))) = way {
            return self.server_open_graph(graph, name, window, cx);
        }
        if let Some(link) = link {
            return self.accept_link(session, link, window, cx);
        }
        self.leave_sign_in();
        window.close_dialog(cx);
        self.after_sign_in(&session, &way, window, cx);
    }

    fn after_sign_in(&mut self, session: &ServerSession, way: &Way, window: &mut Window, cx: &mut Context<Self>) {
        let (url, account) = session.key();
        match way {
            Way::New(_) => {}
            Way::Code => self.open_add_graph(AddMode::Connect, window, cx),
            // Someone Who Needed the Words May Have Lost a Device.
            Way::Phrase => self.open_devices(&url, &account, window, cx),
        }
    }

    /// Runs one step of the sign-in, unless the person goes elsewhere meanwhile.
    fn sign_in_call<T: Send + 'static>(
        &mut self, call: impl Future<Output = kastalia_engine::Result<T>> + Send + 'static, window: &mut Window, cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.attempt(|this| &mut this.sign_in.attempt, call, window, cx, done);
    }
}

/* === Private Functions === */

/// Says what a typed server address connects to, so nobody has to guess whether to type the
/// protocol: it is optional, and HTTPS is the default.
fn address_hint(typed: &str) -> String {
    let url = server_url(typed);
    if url.is_empty() {
        "A host name, with a port if it needs one. HTTPS unless you type http://; this machine uses HTTP.".to_owned()
    } else {
        format!("Connects to {url}")
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    // Named One by One: a Glob Would Bring In `gpui_kit::test` in Place of the Standard `#[test]`.
    use super::{Home, Step, address_hint};
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext};

    #[test]
    fn the_hint_names_the_resolved_address() {
        assert_eq!(address_hint("sync.example.com"), "Connects to https://sync.example.com");
        assert!(address_hint("").contains("HTTPS"));
    }

    #[gpui_kit::test]
    fn reconnecting_picks_the_way_that_fits_the_account(cx: &mut TestAppContext) {
        let (window, outliner) = crate::app::tests::open(cx);
        let data = tempfile::tempdir().unwrap();
        outliner.update(cx, |this, _| {
            this.data_dir = data.path().to_owned();
            this.secrets.set(&kastalia_registry::identity_key("https://upgraded.example", "me"), "keys nobody can read").unwrap();
            for url in ["https://upgraded.example", "https://lost.example"] {
                this.registry.sign_in(kastalia_registry::Server {
                    url: url.into(),
                    account: "me".into(),
                    logged_out: true,
                    ..kastalia_registry::Server::default()
                });
            }
        });
        for (url, new_here) in
            [("https://upgraded.example", Some(true)), ("https://lost.example", Some(false)), ("https://other.example", None)]
        {
            crate::app::tests::act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| {
                    this.open_add_server(window, cx);
                    this.use_server_preset(url, window, cx);
                })
            });
            outliner.read_with(cx, |this, cx| {
                assert_eq!(this.is_new_here(cx), new_here, "{url}");
                assert_eq!(this.sign_in.upgraded, ["https://upgraded.example"]);
            });
            crate::app::tests::act(window, cx, |window, cx| window.close_dialog(cx));
        }
    }

    #[gpui_kit::test]
    fn the_first_screen_leads_to_a_server_or_leaves_everything_local(cx: &mut TestAppContext) {
        let (window, outliner) = crate::app::tests::open(cx);
        crate::app::tests::act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open_first_screen(window, cx)));
        crate::app::tests::act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.continue_sign_in(window, cx)));
        cx.update_window(window.into(), |_, window, cx| assert!(!window.has_active_dialog(cx), "staying local ends it")).unwrap();

        crate::app::tests::act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                this.open_first_screen(window, cx);
                this.sign_in.home = Home::OwnServer;
                this.continue_sign_in(window, cx);
            })
        });
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.sign_in.step, Step::Server);
            assert_eq!(this.is_new_here(cx), None, "the person or the login service says whether they have an account");
            assert!(this.sign_in_confirm(cx).is_some_and(|confirm| !confirm.enabled));
        });
        crate::app::tests::act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| this.sign_in.url.update(cx, |input, cx| input.set_value("notes.example.com", window, cx)))
        });
        outliner.read_with(cx, |this, cx| assert!(this.sign_in_confirm(cx).is_some_and(|confirm| confirm.enabled)));
    }
}
