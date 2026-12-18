/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Updates in the app: a quiet check shortly after launch and once a day, Help > Check for Updates…,
// a toolbar badge while a release waits, and the Update dialog that downloads it, checks its
// signature and restarts into it. Network and disk work runs on a thread of its own that sends each
// new phase to the UI, so nothing here touches typing or scrolling.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

// Third Party Imports
use gpui_kit::component::Sizable as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::setting::{SettingGroup, SettingPage};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::*;
use kastalia_update::{Install, Key, Release, Source, Version};

// Local Imports
use crate::app::Outliner;
use crate::components::{h_stack, v_stack};
use crate::settings;
use crate::theme::{Palette, TEXT_SIZE, text_px, ui};

/* === Constants === */

/// How long after launch the first automatic check waits, so it never competes with opening a graph.
const FIRST_CHECK: Duration = Duration::from_secs(20);

/// How often a running app looks at whether a check is due.
const RECHECK: Duration = Duration::from_secs(60 * 60);

/// How long automatic checks wait between asks, in seconds.
const INTERVAL: u64 = 24 * 60 * 60;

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
}

/* === Enums === */

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Idle,
    Checking,
    Current,
    Available(Release),
    Downloading { release: Release, done: u64, total: Option<u64> },
    Ready { release: Release, path: PathBuf },
    Failed { error: String, release: Option<Release> },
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
        }
    }

    pub(crate) fn phase(&self) -> Phase {
        self.phase.clone()
    }

    fn set(&mut self, phase: Phase) {
        self.phase = phase;
    }

    fn busy(&self) -> bool {
        matches!(self.phase, Phase::Checking | Phase::Downloading { .. })
    }

    /// Whether this copy can install the release itself, or only point to it.
    fn installs(&self, release: &Release) -> bool {
        self.install.applies_itself() && self.key.is_some() && release.asset.is_some()
    }
}

impl Default for Updates {
    fn default() -> Self {
        Self::new()
    }
}

impl Outliner {
    /// Starts automatic checks: the first shortly after launch, then once a day while the app runs.
    /// Development builds, tests and machines with `KASTALIA_UPDATES=off` never check on their own.
    pub(crate) fn schedule_updates(&mut self, cx: &mut Context<Self>) {
        if self.config_dir.is_none() || turned_off() || cfg!(debug_assertions) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIRST_CHECK).await;
            loop {
                let checked = this.update(cx, |this, cx| {
                    let due = now().saturating_sub(this.settings.updates.checked.unwrap_or(0)) >= INTERVAL;
                    if this.settings.updates.automatic && due && matches!(this.updates.phase(), Phase::Idle) {
                        this.check_for_updates(false, cx);
                    }
                });
                if checked.is_err() {
                    return;
                }
                cx.background_executor().timer(RECHECK).await;
            }
        })
        .detach();
    }

    /// Asks the feed for a newer release. A `manual` check reports every answer; an automatic one
    /// only a release the person has not skipped.
    pub(crate) fn check_for_updates(&mut self, manual: bool, cx: &mut Context<Self>) {
        if self.updates.busy() {
            return;
        }
        let Some(source) = self.update_source() else {
            self.updates.set(Phase::Failed {
                error: format!("Updates are turned off by {SWITCH}."),
                release: None,
            });
            cx.notify();
            return;
        };
        self.updates.manual = manual;
        self.updates.set(Phase::Checking);
        let install = self.updates.install.clone();
        self.run_update_worker("update-check", None, cx, move |send| {
            send(match source.check(&current(), &install) {
                Ok(Some(release)) => Phase::Available(release),
                Ok(None) => Phase::Current,
                Err(error) => {
                    tracing::info!(%error, "update check failed");
                    Phase::Failed { error: error.to_string(), release: None }
                }
            });
        });
        if self.config_dir.is_some() {
            self.settings.updates.checked = Some(now());
            self.save_settings();
        }
        cx.notify();
    }

    /// Opens the Update dialog, checking first unless a release is already waiting.
    pub(crate) fn open_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.updates.phase(), Phase::Available(_) | Phase::Downloading { .. } | Phase::Ready { .. }) {
            self.check_for_updates(true, cx);
        }
        let outliner = cx.entity().downgrade();
        crate::dialog::open(window, cx, "Software Update", move |_, cx| {
            outliner.upgrade().map(|entity| render_dialog(&entity, cx)).unwrap_or_else(|| div().into_any_element())
        });
    }

    /// The toolbar badge's label while a release waits, if one does.
    pub(crate) fn update_badge(&self) -> Option<&'static str> {
        match self.updates.phase() {
            Phase::Available(release) if self.updates.manual || !self.skipped(&release) => Some("Update Available"),
            Phase::Downloading { .. } => Some("Downloading Update"),
            Phase::Ready { .. } => Some("Restart to Update"),
            _ => None,
        }
    }

    pub(crate) fn toggle_automatic_updates(&mut self, cx: &mut Context<Self>) {
        self.settings.updates.automatic = !self.settings.updates.automatic;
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

    /// Downloads the waiting release and checks its signature, then offers to restart.
    fn download_update(&mut self, cx: &mut Context<Self>) {
        let (Phase::Available(release) | Phase::Failed { release: Some(release), .. }) = self.updates.phase() else { return };
        let Some(source) = self.update_source() else { return };
        self.updates.manual = true;
        self.updates.set(Phase::Downloading {
            release: release.clone(),
            done: 0,
            total: release.asset.as_ref().and_then(|asset| asset.size),
        });
        let folder = settings::cache_dir().join("updates");
        self.run_update_worker("update-download", Some(release.clone()), cx, move |send| {
            let progress = |done, total| send(Phase::Downloading { release: release.clone(), done, total });
            send(match source.download(&release, &folder, progress) {
                Ok(path) => Phase::Ready { release, path },
                Err(error) => {
                    tracing::warn!(%error, "update download failed");
                    Phase::Failed {
                        error: error.to_string(),
                        release: Some(release),
                    }
                }
            });
        });
        cx.notify();
    }

    /// Puts the downloaded release in place and quits; the installer or a small waiter starts the
    /// new version once this one has exited.
    fn restart_into_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Phase::Ready { release, path } = self.updates.phase() else { return };
        self.commit_text(window, cx);
        match self.updates.install.apply(&path) {
            Ok(()) => {
                tracing::info!(version = %release.version, "restarting into the update");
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

/// Whether this machine turned updates off.
pub(crate) fn turned_off() -> bool {
    std::env::var(SWITCH).is_ok_and(|value| matches!(value.trim().to_ascii_lowercase().as_str(), "off" | "0" | "false" | "no"))
}

/// The feed to ask: `KASTALIA_UPDATE_FEED`, the setting, the feed this build was made for, or the
/// project's own.
pub(crate) fn feed(updates: &settings::Updates) -> String {
    std::env::var(FEED_VARIABLE)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| updates.feed.clone())
        .or_else(|| option_env!("KASTALIA_UPDATE_FEED").map(str::to_owned))
        .unwrap_or_else(|| PROJECT_FEED.to_owned())
}

/// The Settings dialog's Updates page: automatic checks, a manual check and where updates come from.
pub(crate) fn settings_page(entity: &Entity<Outliner>, cx: &App) -> SettingPage {
    use crate::settings_dialog::Row;
    let this = entity.read(cx);
    let page = crate::settings_dialog::page("Updates");
    let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
    if turned_off() {
        let off = Row::text(version).description(format!("Updates are turned off on this computer by {SWITCH}.")).keywords(["updates"]);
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
        Row::new("Check Automatically", move |_, cx| {
            let checked = reader.upgrade().is_some_and(|entity| entity.read(cx).settings.updates.automatic);
            let writer = writer.clone();
            Switch::new("check-automatically").checked(checked).on_click(move |_, _, cx| {
                writer.update(cx, |this, cx| this.toggle_automatic_updates(cx)).ok();
            })
        })
        .description(format!("Look for a new version of {} in the background.", crate::product!()))
        .resets(
            move |cx| modified.upgrade().is_some_and(|entity| !entity.read(cx).settings.updates.automatic),
            move |_, cx| {
                resetter.update(cx, |this, cx| this.toggle_automatic_updates(cx)).ok();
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
    page.group(SettingGroup::new().item(check.item()).item(automatic.item())).group(
        SettingGroup::new()
            .title("Advanced")
            .description(format!("Set feed under [updates] in settings.toml, or {FEED_VARIABLE}, to use another feed."))
            .item(feed.item()),
    )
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
    let action = |id: &'static str, label: &'static str, run: fn(&mut Outliner, &mut Window, &mut Context<Outliner>)| {
        let outliner = entity.downgrade();
        Button::new(id).label(label).small().primary().on_click(move |_, window, cx| {
            outliner.update(cx, |this, cx| run(this, window, cx)).ok();
        })
    };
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
        Phase::Current => body.child(text(format!("{} {current} is the newest version.", crate::product!()))),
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
            body.child(text(format!("{} {} is available. You have {current}.", crate::product!(), release.version)))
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
                Some(fraction) => format!("Downloading {} {}… {:.0}%", crate::product!(), release.version, fraction * 100.),
                None => format!("Downloading {} {}… {:.1} MB", crate::product!(), release.version, done as f32 / 1e6),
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
        Phase::Ready { release, .. } => body
            .child(text(format!("{} {} is downloaded and its signature checks out.", crate::product!(), release.version)))
            .child(muted(format!("{} will close, update and open again.", crate::product!())))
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
