/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Updates in the app, modelled on how editors such as Zed update themselves: a check shortly after
// launch and then every hour; a newer release is downloaded, verified and staged in the background
// without asking; the toolbar then offers "Restart to Update", and the update also goes in when the
// app quits, or at the next launch if the app never quit cleanly. Help > Check for Updates… and the
// Software Update dialog show every step, and installs that cannot replace themselves get the
// download page instead. Every graph is backed up before an update goes in. Network and disk work runs
// on a thread of its own that sends each new phase to the UI, so nothing here touches typing or
// scrolling.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// Third Party Imports
use gpui_kit::component::Sizable as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::setting::{SettingGroup, SettingPage};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::*;
use kastalia_update::{Install, Key, Release, Source, Staged, Version};

// Local Imports
use crate::app::Outliner;
use crate::components::{h_stack, v_stack};
use crate::settings;
use crate::theme::{Palette, TEXT_SIZE, text_px, ui};

/* === Constants === */

/// How long after launch the first automatic check waits, so it never competes with opening a graph.
const FIRST_CHECK: Duration = Duration::from_secs(5);

/// How often a running app checks again.
const POLL: Duration = Duration::from_secs(60 * 60);

/// How long a launch waits for an update helper that is still swapping files.
const HELPER_WAIT: Duration = Duration::from_secs(60);

/// The longest release notes shown.
const NOTES: usize = 4000;

/// The key updates must be signed with. A build can bring its own through `KASTALIA_UPDATE_KEY`;
/// with neither, releases are offered as a download page only.
const PUBLIC_KEY: &str = include_str!("../../../assets/update/public-key.txt");

/// The project's own feed: the newest published release's `latest.json`.
const PROJECT_FEED: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/latest/download/", "latest.json");

/// The variable that turns updates off for a machine, for managed installs.
const SWITCH: &str = "KASTALIA_UPDATES";

/// The variable that names another feed, winning over the setting.
const FEED_VARIABLE: &str = "KASTALIA_UPDATE_FEED";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The updater's state: how this copy was installed, the key, and the phase its worker reports.
pub(crate) struct Updates {
    pub(crate) install: Install,
    key: Option<Key>,
    phase: Phase,
    /// Whether the latest check was asked for, so its answer shows even when there is no release.
    manual: bool,
    /// Installs a staged update when the app quits.
    quit: Option<Subscription>,
}

/* === Enums === */

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Idle,
    Checking,
    Current,
    Available(Release),
    Downloading {
        release: Release,
        done: u64,
        total: Option<u64>,
    },
    /// Unpacking the verified download beside the install.
    Installing(Release),
    /// Staged; it goes in on restart or quit.
    Ready {
        release: Release,
        staged: Staged,
        /// Why a graph could not be backed up first; the update then waits for the person.
        unsafe_because: Option<String>,
    },
    Failed {
        error: String,
        release: Option<Release>,
    },
}

/* === Traits === */

/* === Implementations === */

impl Updates {
    pub(crate) fn new() -> Self {
        Self {
            install: Install::detect(),
            key: key(),
            phase: Phase::Idle,
            manual: false,
            quit: None,
        }
    }

    pub(crate) fn phase(&self) -> Phase {
        self.phase.clone()
    }

    fn set(&mut self, phase: Phase) {
        self.phase = phase;
    }

    fn busy(&self) -> bool {
        matches!(self.phase, Phase::Checking | Phase::Downloading { .. } | Phase::Installing(_))
    }

    /// Whether this copy can install the release itself, or only point to it.
    fn installs(&self, release: &Release) -> bool {
        self.can_install() && release.asset.is_some()
    }

    /// Whether this copy can install releases itself at all.
    fn can_install(&self) -> bool {
        self.install.applies_itself() && self.key.is_some()
    }
}

impl Default for Updates {
    fn default() -> Self {
        Self::new()
    }
}

impl Outliner {
    /// Starts automatic updates: a check shortly after launch, then every hour while the app runs;
    /// each newer release is downloaded and staged in the background. Whatever is staged, by an
    /// automatic or an asked-for update, goes in when the app quits. Development builds, tests and
    /// machines with `KASTALIA_UPDATES=off` never check on their own.
    pub(crate) fn schedule_updates(&mut self, cx: &mut Context<Self>) {
        self.updates.quit = Some(cx.on_app_quit(|this, _| {
            this.install_on_quit();
            async {}
        }));
        if self.config_dir.is_none() || turned_off() || cfg!(debug_assertions) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIRST_CHECK).await;
            loop {
                let checked = this.update(cx, |this, cx| {
                    if this.settings.updates.automatic() && matches!(this.updates.phase(), Phase::Idle) {
                        this.check_for_updates(false, cx);
                    }
                });
                if checked.is_err() {
                    return;
                }
                cx.background_executor().timer(POLL).await;
            }
        })
        .detach();
    }

    /// Puts a staged update in place as the app quits, so the next launch runs it. Without a backup of
    /// every graph it stays staged, and the next launch tries again.
    fn install_on_quit(&mut self) {
        let Phase::Ready { release, staged, .. } = self.updates.phase() else { return };
        self.updates.set(Phase::Idle);
        // Mostly Done When the Update Was Staged; Only Graphs That Changed Since Are Copied Again.
        if self.workspace.save_pending().is_err() || crate::backups::before_update(&self.graphs_to_back_up()).is_some() {
            return tracing::warn!(version = %release.version, "not installing the update on quit without a backup of every graph");
        }
        match self.updates.install.finish(&staged, false, crate::pack::label()) {
            Ok(()) => tracing::info!(version = %release.version, "installing the update on quit"),
            Err(error) => tracing::warn!(%error, "cannot install the update on quit"),
        }
    }

    /// Asks the feed for a newer release. A `manual` check reports every answer; an automatic one
    /// only a release the person has not skipped.
    pub(crate) fn check_for_updates(&mut self, manual: bool, cx: &mut Context<Self>) {
        if self.updates.busy() {
            return;
        }
        let Some(source) = self.update_source() else {
            self.updates.set(Phase::Failed {
                error: "Updates are turned off on this computer.".into(),
                release: None,
            });
            cx.notify();
            return;
        };
        self.updates.manual = manual;
        self.updates.set(Phase::Checking);
        let install = self.updates.install.clone();
        // An Automatic Check Fetches a New Release Straight Away, Unless It Was Skipped.
        let fetch = !manual && self.settings.updates.automatic() && self.updates.can_install();
        let skip = self.settings.updates.skip.clone();
        let graphs = self.graphs_to_back_up();
        self.run_update_worker("update-check", None, cx, move |send| match source.check(&current(), &install) {
            Ok(Some(release)) if fetch && release.asset.is_some() && skip.as_deref() != Some(release.version.to_string().as_str()) => {
                fetch_update(&source, &install, release, &graphs, true, send);
            }
            Ok(Some(release)) => send(Phase::Available(release)),
            Ok(None) => send(Phase::Current),
            Err(error) => {
                tracing::info!(%error, "update check failed");
                send(Phase::Failed { error: error.to_string(), release: None });
            }
        });
        if self.config_dir.is_some() {
            self.settings.updates.checked = Some(now());
            self.save_settings();
        }
        cx.notify();
    }

    /// Opens the Update dialog, checking first unless a release is already waiting.
    pub(crate) fn open_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.updates.phase(), Phase::Available(_) | Phase::Downloading { .. } | Phase::Installing(_) | Phase::Ready { .. }) {
            self.check_for_updates(true, cx);
        }
        let outliner = cx.entity().downgrade();
        crate::dialog::open(window, cx, "Software Update", move |_, cx| {
            outliner.upgrade().map(|entity| render_dialog(&entity, cx)).unwrap_or_else(|| div().into_any_element())
        });
    }

    /// What a click on the toolbar badge does: restart into a staged update, or open the dialog, which
    /// also says why a graph could not be backed up for it.
    pub(crate) fn click_update_badge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.updates.phase(), Phase::Ready { unsafe_because: None, .. }) {
            self.restart_into_update(window, cx);
        } else {
            self.open_updates(window, cx);
        }
    }

    /// The toolbar badge's label while a release waits, if one does.
    pub(crate) fn update_badge(&self) -> Option<&'static str> {
        match self.updates.phase() {
            Phase::Available(release) if self.updates.manual || !self.skipped(&release) => Some("Update Available"),
            Phase::Downloading { .. } => Some("Downloading Update…"),
            Phase::Installing(_) => Some("Installing Update…"),
            Phase::Ready { .. } => Some("Restart to Update"),
            _ => None,
        }
    }

    pub(crate) fn toggle_automatic_updates(&mut self, cx: &mut Context<Self>) {
        if crate::policy::get().locked("updates.automatic").is_some() {
            return;
        }
        self.settings.updates.automatic = Some(!self.settings.updates.automatic());
        self.save_settings();
        cx.notify();
    }

    /// Where updates come from, unless they are turned off.
    fn update_source(&self) -> Option<Source> {
        (!turned_off()).then(|| Source {
            feed: feed(&self.settings.updates),
            key: self.updates.key.clone(),
            agent: concat!(crate::product!(), "/", env!("CARGO_PKG_VERSION")).to_owned(),
        })
    }

    fn skipped(&self, release: &Release) -> bool {
        self.settings.updates.skip.as_deref() == Some(release.version.to_string().as_str())
    }

    /// Runs `work` on a thread of its own and shows each phase it sends, the newest first when
    /// several wait. A worker that cannot start, or stops without settling, fails about `release`.
    fn run_update_worker(
        &mut self, name: &str, release: Option<Release>, cx: &mut Context<Self>, work: impl FnOnce(&dyn Fn(Phase)) + Send + 'static,
    ) {
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let started = std::thread::Builder::new().name(name.to_owned()).spawn(move || {
            work(&|phase| {
                sender.send(phase).ok();
            })
        });
        if let Err(error) = started {
            tracing::warn!(%error, "cannot start the update worker");
            self.updates.set(Phase::Failed {
                error: format!("Cannot start the update worker: {error}"),
                release,
            });
            self.settle_update();
            return;
        }
        cx.spawn(async move |this, cx| {
            while let Some(mut phase) = receiver.recv().await {
                while let Ok(newer) = receiver.try_recv() {
                    phase = newer;
                }
                let shown = this.update(cx, |this, cx| {
                    this.updates.set(phase);
                    this.settle_update();
                    cx.notify();
                });
                if shown.is_err() {
                    return;
                }
            }
            // The Worker Is Gone; One That Panicked Must Not Leave the Dialog Waiting Forever.
            this.update(cx, |this, cx| {
                if this.updates.busy() {
                    this.updates.set(Phase::Failed {
                        error: "The update worker stopped unexpectedly.".into(),
                        release,
                    });
                    this.settle_update();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// An automatic check that found nothing, failed or found a skipped release goes back to idle.
    fn settle_update(&mut self) {
        if self.updates.manual {
            return;
        }
        let quiet = match &self.updates.phase {
            Phase::Current | Phase::Failed { release: None, .. } => true,
            Phase::Available(release) => self.skipped(release),
            _ => false,
        };
        if quiet {
            self.updates.set(Phase::Idle);
        }
    }

    /// Downloads the waiting release, checks its signature and stages it, then offers to restart.
    fn download_update(&mut self, cx: &mut Context<Self>) {
        let (Phase::Available(release) | Phase::Failed { release: Some(release), .. }) = self.updates.phase() else { return };
        let Some(source) = self.update_source() else { return };
        self.updates.manual = true;
        self.updates.set(Phase::Downloading {
            release: release.clone(),
            done: 0,
            total: release.asset.as_ref().and_then(|asset| asset.size),
        });
        let install = self.updates.install.clone();
        let graphs = self.graphs_to_back_up();
        self.run_update_worker("update-download", Some(release.clone()), cx, move |send| {
            fetch_update(&source, &install, release, &graphs, false, send);
        });
        cx.notify();
    }

    /// Backs up every graph on a worker and then goes on to [`Self::install_and_quit`], or opens the
    /// dialog, which says what could not be backed up.
    fn restart_into_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Phase::Ready { release, staged, .. } = self.updates.phase() else { return };
        if !self.ready_to_leave(window, cx) {
            return;
        }
        self.updates.set(Phase::Installing(release.clone()));
        cx.notify();
        let graphs = self.graphs_to_back_up();
        let backed_up = cx.background_spawn(async move { crate::backups::before_update(&graphs) });
        cx.spawn_in(window, async move |this, cx| {
            let unsafe_because = backed_up.await;
            this.update_in(cx, |this, window, cx| {
                let safe = unsafe_because.is_none();
                this.updates.set(Phase::Ready { release, staged, unsafe_because });
                cx.notify();
                match safe {
                    true => this.install_and_quit(window, cx),
                    false if window.has_active_dialog(cx) => {}
                    false => this.open_updates(window, cx),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Puts the staged release in place and quits; the new version starts once this one has exited
    /// (on Windows, the update helper swaps the files first).
    fn install_and_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Phase::Ready { release, staged, .. } = self.updates.phase() else { return };
        if !self.ready_to_leave(window, cx) {
            return;
        }
        match self.updates.install.finish(&staged, true, crate::pack::label()) {
            Ok(()) => {
                tracing::info!(version = %release.version, "restarting into the update");
                // Already Handed Over; Quitting Must Not Install It a Second Time.
                self.updates.set(Phase::Idle);
                cx.quit();
            }
            Err(error) => {
                self.updates.set(Phase::Failed {
                    error: error.to_string(),
                    release: Some(release),
                });
                cx.notify();
            }
        }
    }

    fn skip_update(&mut self, release: &Release, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.updates.skip = Some(release.version.to_string());
        self.save_settings();
        self.updates.set(Phase::Idle);
        window.close_dialog(cx);
        cx.notify();
    }
}

/* === Public Functions === */

/// Installs an update staged by an earlier run that ended before it could, as when the app crashed,
/// was killed or the computer shut down. Runs at launch before any window opens; returns whether
/// the app should exit because the updated version is starting in its place.
pub(crate) fn install_pending() -> bool {
    if turned_off() {
        return false;
    }
    let install = Install::detect();
    if !install.applies_itself() {
        return false;
    }
    let Some(staged) = install.pending(&updates_dir(), &current()) else { return false };
    if install.helper_running(&staged) {
        // The Helper Is Still Swapping Files From the Last Quit: Wait, Then Start the New Version.
        let start = Instant::now();
        while install.helper_running(&staged) && start.elapsed() < HELPER_WAIT {
            std::thread::sleep(Duration::from_millis(200));
        }
        if install.helper_running(&staged) {
            return false;
        }
        let exe = std::env::current_exe();
        return exe.and_then(|exe| std::process::Command::new(exe).args(std::env::args_os().skip(1)).spawn()).is_ok();
    }
    // The App Then Starts As It Is and Says in Its Update Dialog What Could Not Be Backed Up.
    if crate::backups::before_update(&crate::backups::listed(&crate::registry::load(&settings::config_dir()))).is_some() {
        return false;
    }
    match install.finish(&staged, true, crate::pack::label()) {
        Ok(()) => {
            tracing::info!(version = %staged.version, "installing the update staged before");
            true
        }
        Err(error) => {
            tracing::warn!(%error, "cannot install the staged update; dropping it");
            staged.discard();
            false
        }
    }
}

/// Whether this machine turned updates off, or this build has no update feed.
pub(crate) fn turned_off() -> bool {
    crate::policy::get().updates_off() || switched_off() || no_feed()
}

/// Whether `KASTALIA_UPDATES` turned updates off for this machine.
fn switched_off() -> bool {
    std::env::var(SWITCH).is_ok_and(|value| matches!(value.trim().to_ascii_lowercase().as_str(), "off" | "0" | "false" | "no"))
}

/// Whether the organization pack says this build has no feed and none is named where it runs.
fn no_feed() -> bool {
    let named = std::env::var(FEED_VARIABLE).is_ok_and(|value| !value.trim().is_empty());
    crate::policy::get().feed().is_none()
        && !named
        && crate::pack::update_policy().feed.as_deref().is_some_and(|feed| feed.trim() == crate::pack::NO_FEED)
}

/// The feed to ask: machine policy, `KASTALIA_UPDATE_FEED`, the setting, the organization pack's, the feed this
/// build was made for, or the project's own.
pub(crate) fn feed(updates: &settings::Updates) -> String {
    if let Some(feed) = crate::policy::get().feed() {
        return feed.to_owned();
    }
    std::env::var(FEED_VARIABLE)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| updates.feed.clone())
        .or_else(|| crate::pack::update_policy().feed.clone().filter(|feed| !feed.trim().is_empty()))
        .or_else(|| option_env!("KASTALIA_UPDATE_FEED").map(str::to_owned))
        .unwrap_or_else(|| PROJECT_FEED.to_owned())
}

/// The Settings dialog's Updates page: automatic checks, a manual check and where updates come from.
pub(crate) fn settings_page(entity: &Entity<Outliner>, cx: &App) -> SettingPage {
    use crate::settings_dialog::Row;
    let this = entity.read(cx);
    let page = crate::settings_dialog::page(crate::settings_dialog::Page::Updates.title());
    let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
    if turned_off() {
        if crate::policy::get().updates_off() {
            let off = Row::text("Update Automatically").description("Updates are off.").managed("updates.automatic");
            let mut group = SettingGroup::new().item(Row::text(version).item()).item(off.item());
            if crate::policy::get().feed().is_some() {
                group = group.item(Row::text("Update Feed").managed("updates.feed").item());
            }
            return page.group(group);
        }
        let by = match switched_off() {
            true => format!("Updates are turned off on this computer by {SWITCH}."),
            false => "This build has no update feed; whoever installed it delivers new versions.".to_owned(),
        };
        let off = Row::text(version).description(by).keywords(["updates"]);
        return page.group(SettingGroup::new().item(off.item()));
    }
    let checked = match this.settings.updates.checked {
        Some(checked) => {
            format!("Last checked {}.", ago(SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(), checked))
        }
        None => "Not checked yet.".to_owned(),
    };
    let check = {
        let outliner = entity.downgrade();
        Row::new(version, move |_, _| {
            let outliner = outliner.clone();
            Button::new("check-updates").label("Check Now").small().outline().on_click(move |_, window, cx| {
                window.close_dialog(cx);
                outliner.update(cx, |this, cx| this.open_updates(window, cx)).ok();
            })
        })
        .description(checked)
        .keywords(["updates", "check now"])
    };
    let automatic = {
        let (reader, writer, resetter) = (entity.downgrade(), entity.downgrade(), entity.downgrade());
        let modified = entity.downgrade();
        Row::new("Update Automatically", move |_, cx| {
            let checked = reader.upgrade().is_some_and(|entity| entity.read(cx).settings.updates.automatic());
            let writer = writer.clone();
            Switch::new("check-automatically").checked(checked).on_click(move |_, _, cx| {
                writer.update(cx, |this, cx| this.toggle_automatic_updates(cx)).ok();
            })
        })
        .description(format!(
            "Check every hour and download new versions in the background. They install when you restart or quit {}.",
            crate::pack::label()
        ))
        .resets(
            move |cx| {
                let default = settings::Updates::automatic_by_default();
                modified.upgrade().is_some_and(|entity| entity.read(cx).settings.updates.automatic.is_some_and(|chosen| chosen != default))
            },
            move |_, cx| {
                resetter
                    .update(cx, |this, cx| {
                        this.settings.updates.automatic = None;
                        this.save_settings();
                        cx.notify();
                    })
                    .ok();
            },
        )
    };
    let source = feed(&this.settings.updates);
    let copy = source.clone();
    let feed = Row::new("Update Feed", move |_, _| {
        let copy = copy.clone();
        Button::new("copy-feed").label("Copy").small().outline().on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
        })
    })
    .description(source)
    .keywords(["feed", "url", FEED_VARIABLE]);
    let advanced = SettingGroup::new().title("Advanced");
    let advanced = if crate::policy::get().feed().is_some() {
        advanced
    } else {
        advanced.description(format!("Set feed under [updates] in settings.toml, or {FEED_VARIABLE}, to use another feed."))
    };
    page.group(SettingGroup::new().item(check.item()).item(automatic.managed("updates.automatic").item()))
        .group(advanced.item(feed.managed("updates.feed").item()))
}

/* === Private Functions === */

/// How long before `now` the moment `then` was, both in seconds since the Unix epoch.
pub(crate) fn ago(now: u64, then: u64) -> String {
    let plural = |count: u64, unit: &str| format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" });
    match now.saturating_sub(then) {
        seconds if seconds < 60 => "just now".to_owned(),
        seconds if seconds < 60 * 60 => plural(seconds / 60, "minute"),
        seconds if seconds < 24 * 60 * 60 => plural(seconds / (60 * 60), "hour"),
        seconds => plural(seconds / (24 * 60 * 60), "day"),
    }
}

/// The Update dialog's body for the current phase.
fn render_dialog(entity: &Entity<Outliner>, cx: &App) -> AnyElement {
    let this = entity.read(cx);
    let palette = Palette::get(cx);
    let text = |text: String| div().child(text);
    let muted = |text: String| div().text_size(ui(13.)).text_color(palette.muted).child(text);
    let button = |id: &'static str, label: &'static str, run: fn(&mut Outliner, &mut Window, &mut Context<Outliner>)| {
        let outliner = entity.downgrade();
        Button::new(id).label(label).small().on_click(move |_, window, cx| {
            outliner.update(cx, |this, cx| run(this, window, cx)).ok();
        })
    };
    let action = |id, label, run| button(id, label, run).primary();
    let page = |release: Option<&Release>| {
        let url = release
            .and_then(|release| release.page.clone())
            .unwrap_or_else(|| concat!(env!("CARGO_PKG_REPOSITORY"), "/releases").to_owned());
        Button::new("update-page").label("Open Download Page").small().outline().on_click(move |_, _, cx| cx.open_url(&url))
    };
    let body = v_stack().gap_3().text_size(ui(14.));
    let current = env!("CARGO_PKG_VERSION");
    match this.updates.phase() {
        Phase::Idle | Phase::Checking => body.child(text("Checking for updates…".into())),
        Phase::Current => body.child(text(format!("{} {current} is the newest version.", crate::pack::label()))),
        Phase::Available(release) => {
            let mut buttons = h_stack().gap_2();
            if this.updates.installs(&release) {
                buttons = buttons.child(action("update-install", "Download and Install", |this, _, cx| this.download_update(cx)));
            } else {
                buttons = buttons.child(page(Some(&release)));
            }
            let skip = {
                let (outliner, release) = (entity.downgrade(), release.clone());
                Button::new("update-skip").label("Skip This Version").small().ghost().on_click(move |_, window, cx| {
                    outliner.update(cx, |this, cx| this.skip_update(&release, window, cx)).ok();
                })
            };
            body.child(text(format!("{} {} is available. You have {current}.", crate::pack::label(), release.version)))
                .children(
                    (!this.updates.installs(&release))
                        .then(|| muted(manual_reason(&this.updates.install, this.updates.key.is_some()).into())),
                )
                .children(notes(&release, &palette, cx))
                .child(buttons.child(skip))
        }
        Phase::Downloading { release, done, total } => {
            let fraction = total.filter(|total| *total > 0).map(|total| (done as f32 / total as f32).clamp(0., 1.));
            let label = match fraction {
                Some(fraction) => format!("Downloading {} {}… {:.0}%", crate::pack::label(), release.version, fraction * 100.),
                None => format!("Downloading {} {}… {:.1} MB", crate::pack::label(), release.version, done as f32 / 1e6),
            };
            body.child(text(label)).child(
                div()
                    .h(px(6.))
                    .w_full()
                    .rounded_full()
                    .bg(palette.rule)
                    .child(div().h_full().rounded_full().bg(palette.accent).w(relative(fraction.unwrap_or(0.)))),
            )
        }
        Phase::Installing(release) => body
            .child(text(format!("Installing {} {}…", crate::pack::label(), release.version)))
            .child(muted("Every graph is backed up first.".into())),
        Phase::Ready {
            release, unsafe_because: Some(reason), ..
        } => body
            .child(text(format!("{} {} is ready, but was not installed.", crate::pack::label(), release.version)))
            .child(muted(format!("{reason} Updating goes on once every graph has a backup, or without one if you say so.")))
            .child(
                h_stack()
                    .gap_2()
                    .child(action("update-restart", "Try Again", |this, window, cx| this.restart_into_update(window, cx)))
                    .child(
                        button("update-anyway", "Update Without Backup", |this, window, cx| this.install_and_quit(window, cx)).outline(),
                    ),
            ),
        Phase::Ready { release, .. } => body
            .child(text(format!("{} {} is downloaded, verified and ready to install.", crate::pack::label(), release.version)))
            .child(muted(format!(
                "Restart Now backs up every graph, updates {0} and opens it again. Otherwise the same happens when you quit {0}.",
                crate::pack::label()
            )))
            .children(notes(&release, &palette, cx))
            .child(
                h_stack().gap_2().child(action("update-restart", "Restart Now", |this, window, cx| this.restart_into_update(window, cx))),
            ),
        Phase::Failed { error, release } => {
            let retry: AnyElement = match &release {
                Some(_) if this.updates.install.applies_itself() => {
                    action("update-retry", "Try Again", |this, _, cx| this.download_update(cx)).into_any_element()
                }
                Some(_) => div().into_any_element(),
                None => action("update-recheck", "Try Again", |this, _, cx| this.check_for_updates(true, cx)).into_any_element(),
            };
            let what = if release.is_some() { "The update did not finish" } else { "The update check failed" };
            body.child(text(format!("{what}: {error}"))).child(h_stack().gap_2().child(retry).child(page(release.as_ref())))
        }
    }
    .into_any_element()
}

/// The release notes, rendered as Markdown, shortened and scrollable.
fn notes(release: &Release, palette: &Palette, cx: &App) -> Option<Stateful<Div>> {
    let notes = prepare_notes(&release.notes);
    if notes.is_empty() {
        return None;
    }
    // Headings are sized in pixels, so follow the text size setting by hand.
    let scale = text_px(cx) / px(TEXT_SIZE);
    let style = TextViewStyle::default().paragraph_gap(rems(0.5)).heading_font_size(move |level, _| match level {
        1 => px(16.) * scale,
        2 => px(15.) * scale,
        _ => px(14.) * scale,
    });
    Some(
        div()
            .id("update-notes")
            .max_h(px(260.))
            .overflow_y_scroll()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(palette.rule)
            .text_size(ui(13.))
            .child(TextView::markdown("update-notes-text", notes).style(style).selectable(true)),
    )
}

/// The notes as the dialog shows them: the version heading dropped (the dialog already names the
/// version), pull request numbers linked to the repository, and the length capped.
fn prepare_notes(notes: &str) -> String {
    let notes = notes.trim();
    let notes = match notes.split_once('\n') {
        Some((first, rest)) if is_version_heading(first) => rest.trim_start(),
        None if is_version_heading(notes) => "",
        _ => notes,
    };
    let mut shown: String = notes.chars().take(NOTES).collect();
    if shown.len() < notes.len() {
        // Cut at a line end, so no Markdown construct is left half open.
        if let Some(end) = shown.rfind('\n') {
            shown.truncate(end);
        }
        shown.push_str("\n\n…");
    }
    link_pull_requests(&shown, concat!(env!("CARGO_PKG_REPOSITORY"), "/pull/"))
}

/// Whether `line` is a changelog heading naming a release, such as `## [0.1.2] - 2026-12-14`.
fn is_version_heading(line: &str) -> bool {
    let line = line.trim();
    line.starts_with('#')
        && line.trim_start_matches('#').trim_start().starts_with(['[', 'v', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9'])
}

/// Turns `(#20)` into a link to pull request 20.
fn link_pull_requests(text: &str, base: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("(#") {
        let digits = rest[start + 2..].chars().take_while(char::is_ascii_digit).count();
        let end = start + 2 + digits;
        if digits > 0 && rest[end..].starts_with(')') {
            let number = &rest[start + 2..end];
            out.push_str(&rest[..start]);
            out.push_str(&format!("([#{number}]({base}{number}))"));
            rest = &rest[end + 1..];
        } else {
            out.push_str(&rest[..start + 2]);
            rest = &rest[start + 2..];
        }
    }
    out.push_str(rest);
    out
}

/// The folder updates are staged in; downloads go to `download` inside it.
fn updates_dir() -> PathBuf {
    settings::cache_dir().join("updates")
}

/// Downloads `release`, checks its signature and stages it beside the install, sending each phase.
/// A `quiet` (automatic) fetch that fails goes back to offering the release, so the person can see
/// it and try from the dialog, where the reason shows. Once it is staged, `graphs` are backed up here, so
/// little is left to copy when the update goes in.
fn fetch_update(source: &Source, install: &Install, release: Release, graphs: &[(String, PathBuf)], quiet: bool, send: &dyn Fn(Phase)) {
    let folder = updates_dir();
    send(Phase::Downloading {
        release: release.clone(),
        done: 0,
        total: release.asset.as_ref().and_then(|asset| asset.size),
    });
    let progress = |done, total| send(Phase::Downloading { release: release.clone(), done, total });
    let staged = source.download(&release, &folder.join("download"), progress).and_then(|path| {
        send(Phase::Installing(release.clone()));
        install.stage(&path, &release.version, &folder)
    });
    send(match staged {
        Ok(staged) => {
            tracing::info!(version = %release.version, "update staged");
            Phase::Ready {
                release,
                staged,
                unsafe_because: crate::backups::before_update(graphs),
            }
        }
        Err(error) if quiet => {
            tracing::warn!(%error, "background update failed");
            Phase::Available(release)
        }
        Err(error) => {
            tracing::warn!(%error, "update failed");
            Phase::Failed {
                error: error.to_string(),
                release: Some(release),
            }
        }
    });
}

/// Why this copy links to the download instead of installing it.
fn manual_reason(install: &Install, keyed: bool) -> &'static str {
    match install {
        Install::Package => "This copy was installed by a package manager or an MSI, so update it there or download the new installer.",
        Install::Portable => "This copy cannot replace itself, so download the new release.",
        _ if !keyed => "This build has no update key, so download the new release.",
        _ => "This release has no update for this copy, so download it instead.",
    }
}

/// The key this build trusts.
fn key() -> Option<Key> {
    let text = option_env!("KASTALIA_UPDATE_KEY").unwrap_or(PUBLIC_KEY);
    if text.trim().is_empty() {
        return None;
    }
    Key::parse(text).inspect_err(|error| tracing::warn!(%error, "the update key cannot be read")).ok()
}

fn current() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or_else(|_| Version::new(0, 0, 0))
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs()).unwrap_or(0)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn last_checked_reads_as_time_ago() {
        assert_eq!(ago(100, 90), "just now");
        assert_eq!(ago(3_600 + 60, 3_600), "1 minute ago");
        assert_eq!(ago(20_000, 20_000 - 3 * 3_600), "3 hours ago");
        assert_eq!(ago(10 * 86_400, 8 * 86_400), "2 days ago");
        assert_eq!(ago(5, 10), "just now", "a clock that went back reads as now");
    }

    #[::core::prelude::v1::test]
    fn the_project_feed_is_the_latest_release() {
        assert!(PROJECT_FEED.ends_with("/releases/latest/download/latest.json"));
        assert_eq!(
            feed(&settings::Updates {
                feed: Some("https://updates.example.com/latest.json".into()),
                ..Default::default()
            }),
            { std::env::var(FEED_VARIABLE).unwrap_or_else(|_| "https://updates.example.com/latest.json".into()) }
        );
    }

    #[::core::prelude::v1::test]
    fn notes_drop_the_version_heading_and_link_pull_requests() {
        let notes = "## [0.1.2] - 2026-12-14\n\n### Added\n\n- Add tasks (#20)\n- Keep (#x) and #3 as they are\n";
        let shown = prepare_notes(notes);
        assert!(shown.starts_with("### Added"));
        assert!(shown.contains(&format!("([#20]({}/pull/20))", env!("CARGO_PKG_REPOSITORY"))));
        assert!(shown.contains("(#x) and #3"));
        assert_eq!(prepare_notes("## v0.1.2"), "");
        assert_eq!(prepare_notes("Faster."), "Faster.");
    }

    #[::core::prelude::v1::test]
    fn long_notes_end_at_a_line() {
        let notes = "- a line\n".repeat(NOTES);
        let shown = prepare_notes(&notes);
        assert!(shown.ends_with("- a line\n\n…"));
        assert!(shown.chars().count() <= NOTES + 3);
    }

    #[::core::prelude::v1::test]
    fn the_bundled_key_is_empty_or_valid() {
        assert!(PUBLIC_KEY.trim().is_empty() || Key::parse(PUBLIC_KEY).is_ok());
    }
}
