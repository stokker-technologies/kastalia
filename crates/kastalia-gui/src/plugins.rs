/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! The open graph's plugins on this device: the manager that runs them, the Plugins settings
//! page, the review that grants a plugin its permissions, and the commands plugins add to the
//! slash menu, the command palette and the page menu.

/* === Modules === */

/* === Re-Exports === */

pub(crate) use kastalia_plugins::Surface;

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, WindowExt as _};
use gpui_kit::*;
use kastalia_engine::Host;
use kastalia_plugins::runtime::{Diagnostic, Manager, Notice, Plugin, Release};
use kastalia_plugins::{Attachments, GraphAccess, Kind, Manifest, Properties, Scheme, TypstAccess, Value};
use kastalia_protocol::plugin::v1::{BadgeState, InvokeCommandRequest, SetBadgeRequest, Severity};

// Local Imports
use crate::app::Outliner;
use crate::components::{h_stack, v_stack};
use crate::dialog::{Confirm, Form};
use crate::settings_dialog::{Page, Row, page};
use crate::theme::{Palette, mono_family, ui};
use kastalia_domain::NodeId;

/* === Constants === */

/// How long a graph switch waits for cancelled plugin work to let go of the manager.
const RELEASE_WAIT: Duration = Duration::from_secs(5);
const RELEASE_POLL: Duration = Duration::from_millis(10);

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Runs one plugin command from the command palette.
#[derive(Action, Clone, Debug, PartialEq, serde::Deserialize)]
#[action(namespace = kastalia, no_json)]
pub(crate) struct RunPluginCommand {
    pub package: String,
    pub command: String,
}

/// A command an enabled, allowed plugin adds.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PluginCommand {
    pub package: String,

    /// The plugin's name, shown beside the command.
    pub plugin: String,
    pub command: String,
    pub title: String,

    /// The kebab-case name typed after a slash, when the command is in the slash menu.
    pub slash: Option<String>,
    pub surfaces: Vec<Surface>,
}

/// A Typst library an enabled, allowed plugin brings, which the slash menu adds to the graph's folder.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PluginLibrary {
    pub package: String,
    pub title: String,

    /// The file it is kept as in the graph's Typst folder.
    pub file: String,
    pub source: String,
}

/// The open graph's plugins: the manager while it runs and what the Plugins page shows of it.
/// The page draws from this snapshot, which every change reads again from the manager.
#[derive(Default)]
pub(crate) struct Plugins {
    /// Counts graph switches, so work started for an earlier graph leaves this one alone.
    generation: u64,
    manager: Option<Rc<Manager>>,
    pub(crate) state: State,
    pub(crate) installed: Vec<Plugin>,

    /// The plugins whose guest runs now.
    pub(crate) running: BTreeSet<String>,

    /// The latest problem with each plugin, such as one that could not start, by package id.
    pub(crate) problems: BTreeMap<String, SharedString>,

    /// Why the last change the person asked for failed.
    pub(crate) error: Option<SharedString>,

    /// Commands of the plugins that run.
    pub(crate) commands: Vec<PluginCommand>,

    /// Typst libraries of the plugins that run.
    pub(crate) libraries: Vec<PluginLibrary>,

    /// How many changes are on their way to the manager.
    pending: usize,

    /// Whether an install is on its way.
    installing: bool,

    /// Work that holds the manager; dropping it cancels the work, so a graph switch can stop it.
    runs: BTreeMap<u64, Task<()>>,
    next_run: u64,
    notices: Option<Task<()>>,

    /// Opening the manager, which the next opening waits for, so one registry is never held twice.
    opening: Option<Task<()>>,

    /// The text and number fields of plugin settings, by package and field id.
    inputs: BTreeMap<(String, String), (Entity<InputState>, Subscription)>,

    /// Why a plugin setting was not saved, shown under its field.
    field_errors: BTreeMap<(String, String), SharedString>,

    /// The badges plugins set on blocks, by block, then package and badge id.
    badges: BTreeMap<NodeId, BTreeMap<(String, String), Badge>>,

    /// The activation whose badges show, by package; a newer one replaces them all.
    badge_generations: BTreeMap<String, u64>,
}

/// What the manager knows at one moment.
struct Snapshot {
    installed: Vec<Plugin>,
    running: BTreeSet<String>,
    libraries: Vec<PluginLibrary>,
    diagnostics: Vec<Diagnostic>,
}

/// One badge a plugin set on a block.
#[derive(Clone, Debug, PartialEq)]
struct Badge {
    state: BadgeState,
    hover: String,
}

/* === Enums === */

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum State {
    /// Plugins do not run for this graph, and why.
    #[default]
    Off,
    Unavailable(SharedString),
    Starting,
    Ready,
    Failed(SharedString),
}

/* === Traits === */

/* === Implementations === */

impl Snapshot {
    async fn read(manager: &Manager) -> Self {
        let (installed, running) = (manager.list().await, manager.running().await);
        let mut libraries = Vec::new();
        for plugin in installed.iter().filter(|plugin| running.contains(&plugin.current.manifest.id)) {
            let manifest = &plugin.current.manifest;
            let Some(library) = &manifest.contributes.typst else { continue };
            if let Some(source) = manager.library(&manifest.id).await {
                libraries.push(PluginLibrary {
                    package: manifest.id.clone(),
                    title: library.title.clone(),
                    file: library.file.clone(),
                    source,
                });
            }
        }
        Self {
            installed,
            running,
            libraries,
            diagnostics: manager.take_diagnostics().await,
        }
    }
}

impl Plugins {
    /// The page menu's commands.
    pub(crate) fn page_commands(&self) -> Vec<PluginCommand> {
        self.commands.iter().filter(|command| command.surfaces.contains(&Surface::Page)).cloned().collect()
    }

    /// The plugins allowed to edit the open graph, by package id.
    pub(crate) fn editors(&self) -> impl Iterator<Item = &str> {
        self.installed
            .iter()
            .filter(|plugin| plugin.approved() && plugin.current.manifest.permissions.graph == Some(GraphAccess::Write))
            .map(|plugin| plugin.current.manifest.id.as_str())
    }

    pub(crate) fn name(&self, package: &str) -> String {
        self.installed
            .iter()
            .find(|plugin| plugin.current.manifest.id == package)
            .map_or_else(|| package.to_owned(), |plugin| plugin.current.manifest.name.clone())
    }

    /// Stops all work for the graph that was open and hands back its manager to close.
    fn reset(&mut self) -> (Option<Rc<Manager>>, Option<Task<()>>) {
        self.generation += 1;
        self.runs.clear();
        self.notices = None;
        self.pending = 0;
        self.installing = false;
        self.installed.clear();
        self.running.clear();
        self.problems.clear();
        self.commands.clear();
        self.error = None;
        self.inputs.clear();
        self.field_errors.clear();
        self.badges.clear();
        self.badge_generations.clear();
        (self.manager.take(), self.opening.take())
    }

    fn take_snapshot(&mut self, snapshot: Snapshot) {
        let Snapshot {
            installed,
            running,
            libraries,
            diagnostics,
        } = snapshot;
        let mut warnings = Vec::new();
        for diagnostic in diagnostics {
            let (package, text) = match diagnostic {
                Diagnostic::Incompatible { package, reason, .. } => {
                    (package, format!("Does not work with this version of the app: {reason}"))
                }
                // A Plugin Installed by an Earlier Version Has No Row Until It Is Installed Again.
                Diagnostic::Unreadable { package, reason } => {
                    warnings
                        .push(format!("{package} was installed by an earlier version of the app. Install it again to use it: {reason}"));
                    continue;
                }
                Diagnostic::Startup { package, error } => (package, format!("Could not start: {error}")),
                Diagnostic::Shutdown { package, error } => (package, format!("Did not stop cleanly: {error}")),
                // An Uninstalled Plugin Has No Row, So What Its Removal Left Behind Shows Above the List.
                Diagnostic::Credential { package, error } => {
                    warnings.push(format!("Could not remove the saved credential of {package}: {error}"));
                    continue;
                }
                Diagnostic::Files { package, error } => {
                    warnings.push(format!("Could not remove the files of {package}: {error}"));
                    continue;
                }
            };
            self.problems.insert(package, text.into());
        }
        if !warnings.is_empty() {
            self.error = Some(warnings.join(" ").into());
        }
        self.problems.retain(|package, _| installed.iter().any(|plugin| plugin.current.manifest.id == *package));
        // A Started Plugin Clears Any Earlier Failure to Start.
        self.problems.retain(|package, text| !(running.contains(package) && text.starts_with("Could not start")));
        self.commands = installed
            .iter()
            .filter(|plugin| running.contains(&plugin.current.manifest.id))
            .flat_map(|plugin| {
                let manifest = &plugin.current.manifest;
                manifest.contributes.commands.iter().map(|command| PluginCommand {
                    package: manifest.id.clone(),
                    plugin: manifest.name.clone(),
                    command: command.id.clone(),
                    title: command.title.clone(),
                    slash: command.slash.clone().filter(|_| command.surfaces.contains(&Surface::Slash)),
                    surfaces: command.surfaces.clone(),
                })
            })
            .collect();
        self.installed = installed;
        self.libraries = libraries;
        // A Plugin That Stopped Takes Its Badges With It.
        self.badges.retain(|_, set| {
            set.retain(|(package, _), _| running.contains(package));
            !set.is_empty()
        });
        self.badge_generations.retain(|package, _| running.contains(package));
        self.running = running;
    }

    fn forget_badges(&mut self, package: &str) {
        self.badges.retain(|_, set| {
            set.retain(|(owner, _), _| owner != package);
            !set.is_empty()
        });
        self.badge_generations.remove(package);
    }

    /// Applies a badge change from the activation that sent it; one from an older activation is
    /// dropped, and the first from a newer one replaces that plugin's badges.
    fn apply_badge(&mut self, package: &str, generation: u64, request: &SetBadgeRequest) {
        let Some(block) = NodeId::parse(&request.block) else { return };
        match self.badge_generations.get(package) {
            Some(shown) if *shown > generation => return,
            Some(shown) if *shown == generation => {}
            _ => {
                self.forget_badges(package);
                self.badge_generations.insert(package.to_owned(), generation);
            }
        }
        let key = (package.to_owned(), request.badge.clone());
        match request.state() {
            BadgeState::Clear | BadgeState::Unspecified => {
                if let Some(set) = self.badges.get_mut(&block) {
                    set.remove(&key);
                    if set.is_empty() {
                        self.badges.remove(&block);
                    }
                }
            }
            state => {
                self.badges.entry(block).or_default().insert(key, Badge { state, hover: request.hover.clone() });
            }
        }
    }
}

impl Outliner {
    /// Opens the plugins of the graph just served, once the previous graph's have stopped.
    pub(crate) fn start_plugins(&mut self, host: &Host, window: &mut Window, cx: &mut Context<Self>) {
        let (previous, opening) = self.plugins.reset();
        let generation = self.plugins.generation;
        let unavailable = if cfg!(test) {
            Some(State::Off)
        } else if self.workspace.path().is_none() {
            Some(State::Unavailable("Plugins run only in a graph saved on this device.".into()))
        } else {
            None
        };
        if let Some(state) = unavailable {
            self.plugins.state = state;
            if previous.is_some() || opening.is_some() {
                // The Next Opening Waits for This Shutdown, Like for Any Other.
                self.plugins.opening = Some(cx.spawn(async move |_, cx| {
                    if let Some(opening) = opening {
                        opening.await;
                    }
                    close(previous, cx).await;
                }));
            }
            return;
        }
        let path = self.workspace.path().map(PathBuf::from).unwrap_or_default();
        // The Database Path Names This Device's Registration of the Graph.
        let registration = std::fs::canonicalize(&path).unwrap_or(path).display().to_string();
        let (data, settings, host) = (self.data_dir.clone(), self.workspace.plugin_settings(), host.clone());
        let policy = crate::policy::get().plugins(self.settings.plugin_developer_mode);
        let bundled = crate::pack::Pack::get(cx).bundled().to_vec();
        let evaluator = self.snippets.evaluator();
        self.plugins.state = State::Starting;
        let task = cx.spawn_in(window, async move |this, cx| {
            if let Some(opening) = opening {
                opening.await;
            }
            close(previous, cx).await;
            let developer = policy.developer_mode;
            let opened = Manager::open_with_evaluator(data, registration, settings, host, policy, evaluator).await;
            if developer && let Ok((manager, _)) = &opened {
                for path in bundled {
                    if let Err(error) = manager.install_bundled(path.clone()).await {
                        tracing::warn!(%error, path = %path.display(), "cannot install bundled plugin");
                    }
                }
            }
            let stale = this.update_in(cx, |this, window, cx| this.plugins_opened(generation, opened, window, cx));
            if let Ok(Some(stale)) = stale {
                close(Some(Rc::new(stale)), cx).await;
            }
        });
        self.plugins.opening = Some(task);
        cx.notify();
    }

    /// Keeps the opened manager, or hands it back when another graph opened meanwhile.
    fn plugins_opened(
        &mut self, generation: u64, opened: kastalia_plugins::runtime::Result<(Manager, tokio::sync::mpsc::Receiver<Notice>)>,
        window: &mut Window, cx: &mut Context<Self>,
    ) -> Option<Manager> {
        if self.plugins.generation != generation {
            return opened.ok().map(|(manager, _)| manager);
        }
        match opened {
            Ok((manager, notices)) => {
                self.plugins.manager = Some(Rc::new(manager));
                self.plugins.state = State::Ready;
                self.plugins.notices = Some(self.follow_notices(notices, window, cx));
                self.refresh_plugins(window, cx);
            }
            Err(error) => {
                tracing::warn!(%error, "cannot start this graph's plugins");
                self.plugins.state = State::Failed(error.to_string().into());
            }
        }
        cx.notify();
        None
    }

    /// Shows the messages plugins send while they are still current.
    fn follow_notices(&self, mut notices: tokio::sync::mpsc::Receiver<Notice>, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            while let Some(notice) = notices.recv().await {
                let Ok(Some(manager)) = this.read_with(cx, |this, _| this.plugins.manager.clone()) else { break };
                let current = manager.is_current(&notice).await;
                drop(manager);
                if current && this.update_in(cx, |this, window, cx| this.show_plugin_notice(notice, window, cx)).is_err() {
                    break;
                }
            }
        })
    }

    fn show_plugin_notice(&mut self, notice: Notice, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(badge) = &notice.badge {
            self.plugins.apply_badge(&notice.package, notice.generation, badge);
            return cx.notify();
        }
        // Nothing Shows Over the Lock Screen.
        if self.lock.locked {
            return;
        }
        let text = notice.message.text.clone();
        let note = match notice.message.severity() {
            Severity::Error => Notification::error(text),
            Severity::Warning => Notification::warning(text),
            Severity::Info | Severity::Unspecified => Notification::info(text),
        };
        window.push_notification(note.title(self.plugins.name(&notice.package)), cx);
    }

    /// Runs `work` with the manager and `done` with its result, unless the graph changed meanwhile.
    fn plugin_work<F, R>(
        &mut self, window: &mut Window, cx: &mut Context<Self>, work: impl FnOnce(Rc<Manager>) -> F,
        done: impl FnOnce(&mut Self, R, &mut Window, &mut Context<Self>) + 'static,
    ) where
        F: Future<Output = R> + 'static,
        R: 'static,
    {
        let Some(manager) = self.plugins.manager.clone() else { return };
        let (id, generation) = (self.plugins.next_run, self.plugins.generation);
        self.plugins.next_run += 1;
        let future = work(manager);
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = future.await;
            this.update_in(cx, |this, window, cx| {
                if this.plugins.generation != generation {
                    return;
                }
                // The Task Is Running This Very Code, So It Is Let Go Rather Than Cancelled.
                if let Some(task) = this.plugins.runs.remove(&id) {
                    task.detach();
                }
                done(this, result, window, cx);
                cx.notify();
            })
            .ok();
        });
        self.plugins.runs.insert(id, task);
    }

    /// Reads the plugins and their problems from the manager again.
    pub(crate) fn refresh_plugins(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.plugin_work(
            window,
            cx,
            |manager| async move { Snapshot::read(&manager).await },
            |this, snapshot, _, _| this.plugins.take_snapshot(snapshot),
        );
    }

    /// Makes a change the person asked for, then reads the plugins again. A failure shows on the page.
    fn change_plugin<F>(&mut self, package: String, window: &mut Window, cx: &mut Context<Self>, work: impl FnOnce(Rc<Manager>) -> F)
    where
        F: Future<Output = kastalia_plugins::runtime::Result<()>> + 'static,
    {
        self.plugins.error = None;
        self.plugins.pending += 1;
        self.plugin_work(window, cx, work, move |this, result, window, cx| {
            this.plugins.pending = this.plugins.pending.saturating_sub(1);
            match result {
                // A Change Replaces or Stops the Plugin's Activation, and With It Its Badges.
                Ok(()) => this.plugins.forget_badges(&package),
                Err(error) => this.plugins.error = Some(describe(&error)),
            }
            this.refresh_plugins(window, cx);
        });
        cx.notify();
    }

    /// Turns a plugin on or off; turning on one whose release this device has not allowed opens its
    /// review first.
    pub(crate) fn set_plugin_enabled(&mut self, id: String, enabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !enabled {
            return self.change_plugin(id.clone(), window, cx, move |manager| async move { manager.disable(&id).await });
        }
        let Some(plugin) = self.plugins.installed.iter().find(|plugin| plugin.current.manifest.id == id) else { return };
        match plugin.pending_approval() {
            Some(release) => self.review_plugin(release.clone(), true, window, cx),
            None => self.change_plugin(id.clone(), window, cx, move |manager| async move { manager.enable(&id).await }),
        }
    }

    /// Takes back what the person allowed the plugin, which stops it until they allow it again.
    pub(crate) fn revoke_plugin(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.change_plugin(id.clone(), window, cx, move |manager| async move { manager.revoke(&id).await });
    }

    /// Asks whether this device lets the plugin in `release` have the permissions it lists, for the
    /// open graph. Allowing grants exactly this release, and turns the plugin on when `enable`.
    pub(crate) fn review_plugin(&mut self, release: Release, enable: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.lock.locked {
            return;
        }
        let manifest = release.manifest.clone();
        let title = format!("Allow “{}”?", manifest.name);
        let graph = self.graph_name.clone();
        let outliner = cx.entity().downgrade();
        let (id, digest) = (manifest.id.clone(), release.digest.clone());
        let generation = self.plugins.generation;
        Form::new(title, move |window, cx| {
            let (id, digest) = (id.clone(), digest.clone());
            outliner
                .update(cx, |this, cx| {
                    // An Answer Given After a Graph Switch Belongs to the Graph It Was Asked For.
                    if this.plugins.generation != generation {
                        return;
                    }
                    this.change_plugin(id.clone(), window, cx, move |manager| async move {
                        manager.approve(&id, &digest).await?;
                        if enable { manager.enable(&id).await } else { Ok(()) }
                    })
                })
                .ok();
        })
        .body(move |_, cx| review_body(&manifest, &digest_label(&release.digest), &graph, cx))
        .action(Confirm::primary("Allow"))
        .open(window, cx);
    }

    /// Shows what the running release may do, which this device already allowed.
    pub(crate) fn view_plugin_permissions(&mut self, release: Release, window: &mut Window, cx: &mut Context<Self>) {
        let graph = self.graph_name.clone();
        let manifest = release.manifest.clone();
        let digest = digest_label(&release.digest);
        crate::dialog::open(window, cx, format!("“{}” Permissions", manifest.name), move |_, cx| {
            review_body(&manifest, &digest, &graph, cx)
        });
    }

    /// Asks for a plugin folder or `.kastalia-plugin` file and installs it, then opens its review.
    pub(crate) fn install_plugin(&mut self, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: Some("Install Plugin".into()),
        });
        let generation = self.plugins.generation;
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            this.update_in(cx, |this, window, cx| {
                if this.plugins.generation == generation {
                    this.install_plugin_from(path, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn install_plugin_from(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.plugins.error = None;
        self.plugins.pending += 1;
        self.plugins.installing = true;
        self.plugin_work(
            window,
            cx,
            move |manager| async move { manager.install_local(path).await },
            |this, installed, window, cx| {
                this.plugins.pending = this.plugins.pending.saturating_sub(1);
                this.plugins.installing = false;
                match installed {
                    Ok(plugin) => {
                        if let Some(release) = plugin.pending_approval() {
                            this.review_plugin(release.clone(), !plugin.enabled, window, cx);
                        }
                    }
                    Err(error) => this.plugins.error = Some(error.to_string().into()),
                }
                this.refresh_plugins(window, cx);
            },
        );
        cx.notify();
    }

    /// Asks before removing a plugin from this device.
    pub(crate) fn confirm_uninstall_plugin(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.plugins.name(&id);
        let outliner = cx.entity().downgrade();
        let generation = self.plugins.generation;
        crate::dialog::confirm(
            window,
            cx,
            format!("Uninstall “{name}”?"),
            vec![
                "Removes the plugin, its permissions and its saved credential from this device.".into(),
                "What it stored in the graph stays. Installing it again gives this device a new identity for the plugin.".into(),
            ],
            "Uninstall",
            move |window, cx| {
                let id = id.clone();
                outliner
                    .update(cx, |this, cx| {
                        if this.plugins.generation == generation {
                            this.change_plugin(id.clone(), window, cx, move |manager| async move { manager.uninstall(&id).await });
                        }
                    })
                    .ok();
            },
        );
    }

    /// Turns developer mode on or off for this device and restarts the graph's plugins under it.
    pub(crate) fn set_plugin_developer_mode(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if crate::policy::get().locked("plugin_developer_mode").is_some() {
            return;
        }
        self.settings.plugin_developer_mode = on;
        self.save_settings();
        self.restart_plugins(window, cx);
        cx.notify();
    }

    /// Starts the graph's plugins again, under the settings as they are now.
    pub(crate) fn restart_plugins(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(host) = self.service.as_ref().map(|service| service.host.clone()) {
            self.start_plugins(&host, window, cx);
        }
    }

    /// Runs a plugin command on the focused block, the selection and the page.
    pub(crate) fn run_plugin_command(
        &mut self, command: PluginCommand, surface: Surface, page: Option<NodeId>, window: &mut Window, cx: &mut Context<Self>,
    ) {
        if let Some(request) = self.plugin_request(&command, surface, page, window, cx) {
            self.send_plugin_command(command, request, window, cx);
        }
    }

    /// What a command runs on, read before anything moves focus. A page menu passes its own page;
    /// otherwise the page is the focused block's, the selection's or the one shown. `None` when the
    /// edited text could not be saved, so the command never sees older text.
    pub(crate) fn plugin_request(
        &mut self, command: &PluginCommand, surface: Surface, page: Option<NodeId>, window: &mut Window, cx: &mut Context<Self>,
    ) -> Option<InvokeCommandRequest> {
        if !self.commit_text(window, cx) {
            return None;
        }
        let mut selection = self.selected();
        let mut block = self.editing;
        // A Page Menu Names Its Own Page, So Only Blocks on That Page Go With It.
        if let Some(page) = page {
            let on_page = |id: &NodeId| self.workspace.read(|graph| graph.page_of(*id)) == Some(page);
            selection.retain(on_page);
            block = block.filter(on_page);
        }
        let anchor = block.or_else(|| selection.first().copied());
        let page =
            page.or_else(|| anchor.and_then(|block| self.workspace.read(|graph| graph.page_of(block)))).or_else(|| self.shown_page());
        Some(InvokeCommandRequest {
            command: command.command.clone(),
            block: block.map(|block| block.to_string()),
            selection: selection.iter().map(ToString::to_string).collect(),
            page: page.map(|page| page.to_string()),
            revision: self.workspace.revision(),
            surface: match surface {
                Surface::Slash => kastalia_protocol::plugin::v1::Surface::Slash,
                Surface::Palette => kastalia_protocol::plugin::v1::Surface::Palette,
                Surface::Page => kastalia_protocol::plugin::v1::Surface::Page,
            } as i32,
        })
    }

    pub(crate) fn send_plugin_command(
        &mut self, command: PluginCommand, request: InvokeCommandRequest, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let package = command.package.clone();
        self.plugin_work(
            window,
            cx,
            move |manager| async move { manager.invoke(&package, request).await },
            move |this, result, window, cx| {
                if let Err(error) = result {
                    this.status = Some(format!("{} could not run {}: {error}", command.plugin, command.title).into());
                    // A Failed Command Can Stop Its Plugin, Which Then Loses Its Commands and Badges.
                    this.refresh_plugins(window, cx);
                }
            },
        );
    }

    /// The palette's plugin command, with what it runs on read before the palette closes and
    /// editing stops.
    pub(crate) fn palette_plugin_request(
        &mut self, action: &dyn Action, window: &mut Window, cx: &mut Context<Self>,
    ) -> Option<(PluginCommand, Option<InvokeCommandRequest>)> {
        let action = action.as_any().downcast_ref::<RunPluginCommand>()?;
        let command =
            self.plugins.commands.iter().find(|command| command.package == action.package && command.command == action.command)?.clone();
        let request = self.plugin_request(&command, Surface::Palette, None, window, cx);
        Some((command, request))
    }

    /// The badges plugins set on `block`, at the end of its first line, each named in words so its
    /// state does not rest on color alone.
    pub(crate) fn render_plugin_badges(&self, block: NodeId) -> Option<AnyElement> {
        let set = self.plugins.badges.get(&block)?;
        let palette = self.palette;
        let pills = set.iter().map(|((package, badge), shown)| {
            let label = match shown.state {
                BadgeState::New => "New",
                BadgeState::Sent => "Sent",
                BadgeState::Changed => "Changed",
                BadgeState::Waiting => "Waiting",
                _ => "Error",
            };
            let error = shown.state == BadgeState::Error;
            let plugin = self.plugins.name(package);
            let tip = if shown.hover.is_empty() { plugin } else { format!("{plugin}: {}", shown.hover) };
            div()
                .id(ElementId::NamedInteger(format!("plugin-badge-{package}-{badge}").into(), crate::app::key(block)))
                .flex_none()
                .px_1p5()
                .rounded(px(8.))
                .bg(if error { palette.danger.opacity(0.14) } else { palette.plate })
                .text_size(ui(11.))
                .text_color(if error { palette.danger } else { palette.muted })
                .child(label)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        });
        Some(h_stack().gap_1().ml_2().mt(px(3.)).children(pills).into_any_element())
    }

    /// Keeps a text field for each text or number setting the Plugins page shows. A field nobody is
    /// typing in follows the graph, so undo, sync and resets show at once and leaving an untouched
    /// field writes nothing. A field saves on Enter and when it loses focus.
    pub(crate) fn plugin_setting_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut shown = BTreeMap::new();
        for plugin in self.plugins.installed.iter().filter(|plugin| !plugin.blocked) {
            let manifest = &plugin.current.manifest;
            let Ok(preferences) = manifest.list_settings(&self.workspace) else { continue };
            for preference in preferences {
                let value = shown_value(&preference.value);
                // A Single-Line Field Would Drop Line Breaks and Tabs, So Such a Value Is Only Shown.
                if preference.field.kind != Kind::Flag && !value.contains(['\n', '\t']) {
                    shown.insert((manifest.id.clone(), preference.field.id.clone()), value);
                }
            }
        }
        self.plugins.inputs.retain(|key, _| shown.contains_key(key));
        for (key, value) in shown {
            if let Some((input, _)) = self.plugins.inputs.get(&key) {
                let input = input.clone();
                let typing = input.read(cx).focus_handle(cx).is_focused(window);
                if !typing && input.read(cx).value() != value.as_str() {
                    input.update(cx, |input, cx| input.set_value(value, window, cx));
                }
                continue;
            }
            let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
            let (owner, id) = key.clone();
            let subscription = cx.subscribe_in(&input, window, move |this, input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    let text = input.read(cx).value().to_string();
                    this.save_plugin_setting(&owner, &id, Some(text), window, cx);
                }
            });
            self.plugins.inputs.insert(key, (input, subscription));
        }
    }

    /// Writes a plugin setting for the whole graph, or resets it to the plugin's default with `None`.
    /// Text is read as the field's kind. A value that does not fit, or a write the graph refuses,
    /// shows under the field, and the field shows the graph's value again once it loses focus.
    pub(crate) fn save_plugin_setting(&mut self, package: &str, field: &str, text: Option<String>, _: &mut Window, cx: &mut Context<Self>) {
        let key = (package.to_owned(), field.to_owned());
        let Some(manifest) = self
            .plugins
            .installed
            .iter()
            .find(|plugin| plugin.current.manifest.id == package)
            .map(|plugin| plugin.current.manifest.clone())
        else {
            return;
        };
        let Some(setting) =
            manifest.contributes.settings.as_ref().and_then(|settings| settings.fields.iter().find(|setting| setting.id == field))
        else {
            return;
        };
        self.plugins.field_errors.remove(&key);
        let result = match text {
            None => manifest.reset_setting(&mut self.workspace, field),
            Some(text) => {
                let value = match setting.kind {
                    Kind::Text => Some(Value::Text(text)),
                    Kind::Integer => text.trim().parse().ok().map(Value::Integer),
                    Kind::Flag => text.parse().ok().map(Value::Flag),
                };
                let Some(value) = value else {
                    self.plugins.field_errors.insert(key, "Enter a whole number.".into());
                    return cx.notify();
                };
                let current = manifest.list_settings(&self.workspace).ok().and_then(|preferences| {
                    preferences.into_iter().find(|preference| preference.field.id == field).map(|preference| preference.value)
                });
                if current.as_ref() == Some(&value) {
                    return cx.notify();
                }
                manifest.set_setting(&mut self.workspace, field, value)
            }
        };
        if let Err(error) = result {
            self.plugins.field_errors.insert(key, format!("Not saved: {error}").into());
        }
        cx.notify();
    }
}

/* === Public Functions === */

/// The page menu's plugin commands, after a separator, each run on `page`.
pub(crate) fn page_items(menu: PopupMenu, commands: Vec<PluginCommand>, page: NodeId, outliner: WeakEntity<Outliner>) -> PopupMenu {
    if commands.is_empty() {
        return menu;
    }
    commands.into_iter().fold(menu.separator(), |menu, command| {
        let outliner = outliner.clone();
        menu.item(PopupMenuItem::new(command.title.clone()).on_click(move |_, window, cx| {
            let command = command.clone();
            outliner.update(cx, |this, cx| this.run_plugin_command(command, Surface::Page, Some(page), window, cx)).ok();
        }))
    })
}

/// The Plugins page of Settings: developer mode, installing, and each installed plugin.
pub(crate) fn settings_page(entity: &Entity<Outliner>, window: &mut Window, cx: &mut App) -> SettingPage {
    entity.update(cx, |this, cx| this.plugin_setting_inputs(window, cx));
    let this = entity.read(cx);
    let developer = {
        let outliner = entity.downgrade();
        Row::new("Developer Mode", move |_, cx| {
            let on = outliner.upgrade().is_some_and(|entity| entity.read(cx).settings.plugin_developer_mode);
            let outliner = outliner.clone();
            Switch::new("plugin-developer-mode").checked(on).on_click(move |checked, window, cx| {
                outliner.update(cx, |this, cx| this.set_plugin_developer_mode(*checked, window, cx)).ok();
            })
        })
        .description("Install and run plugins no source has signed. Use only plugins you trust.")
        .keywords(["plugins", "unsigned", "developer"])
    };
    let page = page(Page::Plugins.title()).group(SettingGroup::new().item(developer.managed("plugin_developer_mode").item()));
    let installed = SettingGroup::new().title("Installed").description(format!("Plugins for {} on this device.", this.graph_name));
    let installed = match &this.plugins.state {
        State::Off => installed.item(Row::text("Plugins Are Off").description("This copy of the app runs no plugins.").item()),
        State::Unavailable(reason) => installed.item(Row::text("Plugins Are Off").description(reason.clone()).item()),
        State::Starting => installed.item(Row::text("Starting Plugins…").item()),
        State::Failed(error) => installed.item(Row::text("Plugins Could Not Start").description(error.clone()).item()),
        State::Ready => {
            let installed = installed.item(install_row(entity, this));
            let installed = match &this.plugins.error {
                Some(error) => installed.item(error_item(error.clone())),
                None => installed,
            };
            if this.plugins.installed.is_empty() {
                installed.item(Row::text("No Plugins").description("Installed plugins appear here.").item())
            } else {
                this.plugins.installed.iter().fold(installed, |group, plugin| group.item(plugin_row(entity, this, plugin)))
            }
        }
    };
    let page = page.group(installed);
    this.plugins.installed.iter().fold(page, |page, plugin| match settings_group(entity, this, plugin) {
        Some(group) => page.group(group),
        None => page,
    })
}

/* === Private Functions === */

/// Closes a manager once the cancelled work that held it has let go, which GPUI does soon after
/// the work is dropped rather than at once.
async fn close(manager: Option<Rc<Manager>>, cx: &AsyncApp) {
    let Some(mut manager) = manager else { return };
    let mut waited = Duration::ZERO;
    let manager = loop {
        match Rc::try_unwrap(manager) {
            Ok(manager) => break manager,
            Err(held) if waited < RELEASE_WAIT => {
                manager = held;
                cx.background_executor().timer(RELEASE_POLL).await;
                waited += RELEASE_POLL;
            }
            Err(_) => {
                // Dropping the Last Holder Still Stops the Guests and Frees the Registry.
                tracing::warn!("plugin work still held the manager; it stops when that work ends");
                return;
            }
        }
    };
    if let Err(error) = manager.close().await {
        tracing::warn!(%error, "plugins did not stop cleanly");
    }
}

/// Why a change failed. One that stopped the plugin without saving says so, since trying again
/// is the way to make it stick.
fn describe(error: &kastalia_plugins::runtime::Error) -> SharedString {
    match error {
        kastalia_plugins::runtime::Error::Persistence(cause) => {
            format!("The plugin stopped, but the change was not saved ({cause}). Try again.").into()
        }
        error => error.to_string().into(),
    }
}

/// A setting's value as its field shows it.
fn shown_value(value: &Value) -> String {
    match value {
        Value::Text(text) => text.clone(),
        Value::Integer(number) => number.to_string(),
        Value::Flag(flag) => flag.to_string(),
    }
}

/// The start of a release's digest, enough to tell two releases apart.
fn digest_label(digest: &str) -> String {
    digest.trim_start_matches("sha256:").chars().take(12).collect()
}

/// Everything the release may do, each on its own line, with the network destinations exact.
fn review_body(manifest: &Manifest, digest: &str, graph: &str, cx: &App) -> AnyElement {
    let palette = Palette::get(cx);
    let permissions = &manifest.permissions;
    let mut lines: Vec<(String, Option<String>)> = Vec::new();
    match permissions.graph {
        Some(GraphAccess::Read) => lines.push(("Read the pages and blocks of this graph".into(), None)),
        Some(GraphAccess::Write) => lines.push(("Read, edit and delete the pages and blocks of this graph".into(), None)),
        None => {}
    }
    if permissions.properties == Some(Properties::Own) {
        lines.push(("Keep its own hidden data on blocks, synced with the graph".into(), None));
    }
    if permissions.attachments == Some(Attachments::Read) {
        lines.push(("Read attached files".into(), None));
    }
    if permissions.typst == Some(TypstAccess::Read) {
        lines.push(("Read values that Typst works out from blocks".into(), None));
    }
    for network in &permissions.network {
        let scheme = match network.scheme {
            Scheme::Http => "http",
            Scheme::Https => "https",
        };
        let place = if network.loopback { " on this device" } else { "" };
        let detail = network.restriction().map(|(field, values)| format!("Only with “{field}” set to: {}", values.join(", ")));
        lines.push((format!("Send POST requests to {scheme}://{}:{}{place}", network.host, network.port), detail));
    }
    if lines.is_empty() {
        lines.push(("Nothing beyond running its own commands".into(), None));
    }
    v_stack()
        .gap_3()
        .text_size(ui(14.))
        .child(
            div()
                .text_size(ui(13.))
                .text_color(palette.muted)
                .child(format!("Version {} · Not signed · ", manifest.version))
                .child(div().font_family(mono_family()).child(digest.to_owned())),
        )
        .child(div().child("It will be able to:"))
        .child(v_stack().gap_2().children(lines.into_iter().map(|(line, detail)| {
            v_stack()
                .gap(ui(2.))
                .pl_3()
                .child(div().child(line))
                .children(detail.map(|detail| div().text_size(ui(13.)).text_color(palette.muted).font_family(mono_family()).child(detail)))
        })))
        .child(
            div()
                .text_size(ui(13.))
                .text_color(palette.muted)
                .child(format!("Only for {graph} on this device. Turn it off at any time in Settings › Plugins.")),
        )
        .into_any_element()
}

/// The row that installs a plugin from a folder or a file.
fn install_row(entity: &Entity<Outliner>, this: &Outliner) -> SettingItem {
    let developer = this.settings.plugin_developer_mode;
    let busy = this.plugins.pending > 0;
    let installing = this.plugins.installing;
    let outliner = entity.downgrade();
    let row = Row::new("Install Plugin", move |_, _| {
        let outliner = outliner.clone();
        Button::new("plugin-install")
            .label(if installing { "Installing…" } else { "Install…" })
            .small()
            .outline()
            .dropdown_caret(true)
            .disabled(!developer || busy)
            .dropdown_menu(move |menu, _, _| {
                let (folder, file) = (outliner.clone(), outliner.clone());
                menu.item(PopupMenuItem::new("From Folder…").on_click(move |_, window, cx| {
                    folder.update(cx, |this, cx| this.install_plugin(true, window, cx)).ok();
                }))
                .item(PopupMenuItem::new("From File…").on_click(move |_, window, cx| {
                    file.update(cx, |this, cx| this.install_plugin(false, window, cx)).ok();
                }))
            })
    })
    .description(if developer { "A plugin folder, or a .kastalia-plugin file." } else { "Turn on Developer Mode to install plugins." })
    .keywords(["plugins", "install", "add plugin"]);
    if crate::policy::get().install() { row.item() } else { row.locked("plugins.install", &false.into()).item() }
}

/// A plugin's settings, which sync with the graph, one row per field in the plugin's order.
fn settings_group(entity: &Entity<Outliner>, this: &Outliner, plugin: &Plugin) -> Option<SettingGroup> {
    let manifest = &plugin.current.manifest;
    if plugin.blocked {
        return None;
    }
    let preferences = manifest.list_settings(&this.workspace).ok().filter(|preferences| !preferences.is_empty())?;
    // A Copy That May Not Edit the Graph's Settings Shows Them Without Controls That Would Fail.
    let read_only = !this.workspace.store().can_edit_project().unwrap_or(false);
    let group = SettingGroup::new().title(manifest.name.clone()).description(if read_only {
        "These settings sync with the graph. This copy can only read them."
    } else {
        "These settings sync with the graph, for everyone who uses it."
    });
    Some(preferences.into_iter().fold(group, |group, preference| {
        let (package, field) = (manifest.id.clone(), preference.field.id.clone());
        let outliner = entity.downgrade();
        let row = match preference.field.kind {
            Kind::Flag => {
                let (package, field, outliner) = (package.clone(), field.clone(), outliner.clone());
                let on = preference.value == Value::Flag(true);
                let id = SharedString::from(format!("plugin-setting-{package}-{field}"));
                Row::new(preference.field.title.clone(), move |_, _| {
                    let (package, field, outliner) = (package.clone(), field.clone(), outliner.clone());
                    Switch::new(id.clone())
                        .checked(on)
                        .disabled(read_only)
                        .on_click(move |checked, window, cx| {
                            let text = checked.to_string();
                            outliner.update(cx, |this, cx| this.save_plugin_setting(&package, &field, Some(text), window, cx)).ok();
                        })
                        .into_any_element()
                })
            }
            Kind::Text | Kind::Integer => {
                let input = this.plugins.inputs.get(&(package.clone(), field.clone())).map(|(input, _)| input.clone());
                let value = shown_value(&preference.value);
                Row::new(preference.field.title.clone(), move |_, cx| match &input {
                    Some(input) => div().w(ui(220.)).child(Input::new(input).small().disabled(read_only)).into_any_element(),
                    None => div()
                        .max_w(ui(220.))
                        .truncate()
                        .text_size(ui(13.))
                        .text_color(Palette::get(cx).muted)
                        .child(value.replace(['\n', '\t'], " "))
                        .into_any_element(),
                })
            }
        };
        let multiline = preference.field.kind == Kind::Text && shown_value(&preference.value).contains(['\n', '\t']);
        let error = this.plugins.field_errors.get(&(package.clone(), field.clone())).cloned();
        let description = error
            .or_else(|| preference.diagnostic.map(SharedString::from))
            .or_else(|| multiline.then(|| SharedString::from("Has line breaks or tabs, which this field cannot edit.")));
        let row = match description {
            Some(description) => row.description(description),
            None => row,
        };
        if read_only {
            return group.item(row.keywords(["plugin"]).item());
        }
        let (reset_package, reset_field) = (package.clone(), field.clone());
        let (read, reset) = (outliner.clone(), outliner);
        let row = row.keywords(["plugin"]).resets(
            move |cx| {
                read.upgrade().is_some_and(|entity| {
                    let this = entity.read(cx);
                    this.plugins
                        .installed
                        .iter()
                        .find(|plugin| plugin.current.manifest.id == package)
                        .and_then(|plugin| plugin.current.manifest.list_settings(&this.workspace).ok())
                        .is_some_and(|preferences| {
                            preferences.iter().any(|preference| preference.field.id == field && preference.overridden)
                        })
                })
            },
            move |window, cx| {
                reset.update(cx, |this, cx| this.save_plugin_setting(&reset_package, &reset_field, None, window, cx)).ok();
            },
        );
        group.item(row.item())
    }))
}

/// Why the last change failed, under the control that made it.
fn error_item(error: SharedString) -> SettingItem {
    SettingItem::render(move |_, _, cx| div().text_size(ui(13.)).text_color(Palette::get(cx).danger).child(error.clone()))
}

/// One installed plugin: its version and state, a switch, and a menu for the rest.
fn plugin_row(entity: &Entity<Outliner>, this: &Outliner, plugin: &Plugin) -> SettingItem {
    let manifest = &plugin.current.manifest;
    let id = manifest.id.clone();
    let developer = this.settings.plugin_developer_mode;
    let busy = this.plugins.pending > 0;
    let pending = plugin.pending_approval().cloned();
    let granted = plugin.current.clone();
    let state: Option<String> = this
        .plugins
        .problems
        .get(&id)
        .map(ToString::to_string)
        .or_else(|| plugin.current.incompatible.as_ref().map(|reason| format!("Does not work with this version of the app: {reason}")))
        .or_else(|| plugin.pending.as_ref().map(|release| format!("Version {} waits for your review", release.manifest.version)))
        .or_else(|| (!plugin.approved()).then(|| "Not allowed on this device yet".to_owned()))
        .or_else(|| {
            (plugin.enabled && !this.plugins.running.contains(&id))
                .then(|| if developer { "Not running" } else { "Paused until Developer Mode is on" }.to_owned())
        });
    let state = if plugin.blocked { Some("Blocked by your organization".into()) } else { state };
    let description = match state {
        Some(state) => format!("{} · {state}", manifest.version),
        None => format!("{} · Not signed", manifest.version),
    };
    let blocked = plugin.blocked;
    let enabled = plugin.enabled && !blocked;
    let can_enable = enabled || (developer && plugin.current.incompatible.is_none());
    let outliner = entity.downgrade();
    let switch_id = SharedString::from(format!("plugin-enabled-{id}"));
    let menu_id = SharedString::from(format!("plugin-more-{id}"));
    Row::new(manifest.name.clone(), move |_, _| {
        let (toggle, menu_outliner, id) = (outliner.clone(), outliner.clone(), id.clone());
        let switch = {
            let id = id.clone();
            Switch::new(switch_id.clone()).checked(enabled).disabled(blocked || busy || !can_enable).on_click(move |checked, window, cx| {
                let id = id.clone();
                toggle.update(cx, |this, cx| this.set_plugin_enabled(id, *checked, window, cx)).ok();
            })
        };
        let (pending, granted) = (pending.clone(), granted.clone());
        let more = Button::new(menu_id.clone())
            .icon(Icon::empty().path("icons/ellipsis.svg"))
            .ghost()
            .small()
            .disabled(busy)
            .tooltip("More")
            .dropdown_menu(move |menu, _, _| {
                let (review, reload, revoke, remove) =
                    (menu_outliner.clone(), menu_outliner.clone(), menu_outliner.clone(), menu_outliner.clone());
                let (reload_id, revoke_id, remove_id) = (id.clone(), id.clone(), id.clone());
                let (pending, granted) = (pending.clone(), granted.clone());
                let label = if pending.is_some() { "Review Permissions…" } else { "View Permissions…" };
                menu.item(PopupMenuItem::new(label).disabled(pending.is_some() && (!developer || blocked)).on_click(
                    move |_, window, cx| match pending.clone() {
                        Some(release) => {
                            review.update(cx, |this, cx| this.review_plugin(release, false, window, cx)).ok();
                        }
                        None => {
                            review.update(cx, |this, cx| this.view_plugin_permissions(granted.clone(), window, cx)).ok();
                        }
                    },
                ))
                .item(PopupMenuItem::new("Reload").disabled(!enabled || !developer).on_click(move |_, window, cx| {
                    let id = reload_id.clone();
                    reload
                        .update(cx, |this, cx| {
                            this.change_plugin(id.clone(), window, cx, move |manager| async move { manager.reload(&id).await })
                        })
                        .ok();
                }))
                .item(PopupMenuItem::new("Revoke Permissions").on_click(move |_, window, cx| {
                    let id = revoke_id.clone();
                    revoke.update(cx, |this, cx| this.revoke_plugin(id, window, cx)).ok();
                }))
                .separator()
                .item(PopupMenuItem::new("Uninstall…").icon(Icon::empty().path("icons/trash.svg")).on_click(
                    move |_, window, cx| {
                        let id = remove_id.clone();
                        remove.update(cx, |this, cx| this.confirm_uninstall_plugin(id, window, cx)).ok();
                    },
                ))
            });
        h_stack().gap_1().child(switch).child(more)
    })
    .description(description)
    .keywords(["plugin"])
    .item()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::digest_label;

    #[test]
    fn digest_label_keeps_the_start_of_the_hash() {
        assert_eq!(digest_label("sha256:0123456789abcdef"), "0123456789ab");
        assert_eq!(digest_label("abc"), "abc");
    }
}
