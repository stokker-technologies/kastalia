/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Typst files of the open graph and of the person, edited in their own editor and not here.
//
// The app watches both `typst/` folders. A save there, or an edit from another device, first
// reconciles the graph's folder with what the graph syncs, then loads both folders as one
// `Project` that snippets and exports typeset with. A project that did not change keeps every
// picture already typeset; a changed one typesets the snippets on screen again.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::plugins::PluginLibrary;
use crate::settings::TypstEditor;
use kastalia_export::template::Migration;
use kastalia_runtime::project::Report;
use kastalia_typst::{Editor, Project, Watch};

/* === Constants === */

/// How long after an outside edit the folder is reconciled, so a burst of them is one pass.
const SETTLE: Duration = Duration::from_millis(400);

/// How soon files whose bytes have not arrived yet are tried again.
const RETRY: Duration = Duration::from_secs(5);

/// The longest wait between two tries.
const RETRY_AT_MOST: Duration = Duration::from_secs(60);

/// After how many tries in a row the person is told why files are missing.
const PATIENCE: u32 = 3;

/* === Macros === */

gpui_kit::actions!(kastalia, [OpenTypstFolder, OpenUserTypstFolder]);

/* === Type Aliases === */

/* === Structs === */

/// What the open graph's blocks and exports are typeset with, and what keeps it current.
#[derive(Default)]
pub struct TypstFolder {
    pub project: Arc<Project>,

    /// Whether `project` holds the files as they are, rather than nothing yet or an older state.
    loaded: bool,

    /// Why the folders could not be read or reconciled, said once until it changes.
    problem: Option<String>,
    _watches: Vec<Watch>,
    _events: Option<Task<()>>,
    scheduled: Option<Task<()>>,

    /// The pass under way, and whether something changed since it began.
    pass: Option<Task<()>>,
    setup: Option<Task<()>>,
    again: bool,

    /// Whether the person asked for the folder, which opens once a pass made it ready.
    opening: bool,

    /// Passes in a row that left files waiting.
    waits: u32,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    /// The open graph's `typst` folder; `None` for a graph held in memory.
    pub(crate) fn graph_typst_folder(&self) -> Option<PathBuf> {
        self.workspace.path().map(kastalia_typst::folder_for)
    }

    /// The person's own `typst` folder, beside the settings.
    pub(crate) fn user_typst_folder(&self) -> Option<PathBuf> {
        self.config_dir.as_ref().map(|dir| kastalia_typst::user_folder(&dir.join("settings.toml")))
    }

    /// Starts following the open graph's folder and the person's, replacing the previous graph's.
    pub(crate) fn follow_typst_folders(&mut self, cx: &mut Context<Self>) {
        self.typst = TypstFolder::default();
        self.snippets.reset_project();
        let (Some(graph), Some(user)) = (self.graph_typst_folder(), self.user_typst_folder()) else {
            self.snippets.set_project(self.typst.project.clone(), true);
            return;
        };
        // Watching Wakes the App From Another Thread, Which GPUI's Test Scheduler Refuses.
        if !cfg!(test) {
            self.watch_typst_folders(&graph, &user, cx);
        }
        self.refresh_typst(cx);
    }

    fn watch_typst_folders(&mut self, graph: &Path, user: &Path, cx: &mut Context<Self>) {
        let (sender, mut changes) = tokio::sync::mpsc::channel::<()>(1);
        for folder in [graph, user] {
            let sender = sender.clone();
            // One Waiting Change Is Enough: the Pass It Starts Reads Everything.
            match kastalia_typst::watch(folder, move || {
                sender.try_send(()).ok();
            }) {
                Ok(watch) => self.typst._watches.push(watch),
                Err(error) => tracing::warn!(%error, folder = %folder.display(), "cannot watch the Typst folder"),
            }
        }
        self.typst._events = Some(cx.spawn(async move |this, cx| {
            while changes.recv().await.is_some() {
                if this.update(cx, |this, cx| this.refresh_typst(cx)).is_err() {
                    break;
                }
            }
        }));
    }

    /// Reconciles the folder soon, after an edit that came from outside the window.
    pub(crate) fn schedule_typst(&mut self, delay: Duration, cx: &mut Context<Self>) {
        if self.graph_typst_folder().is_none() || self.config_dir.is_none() {
            return;
        }
        self.snippets.project_pending();
        self.typst.scheduled = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |this, cx| this.refresh_typst(cx)).ok();
        }));
    }

    /// [`Self::schedule_typst`] with the usual wait.
    pub(crate) fn typst_changed_outside(&mut self, cx: &mut Context<Self>) {
        self.schedule_typst(SETTLE, cx);
    }

    /// Reconciles the graph's folder with the graph and loads both folders again. The files are read,
    /// hashed and written off the UI thread; only what the graph holds is read and committed here.
    /// A change that arrives during a pass starts another once it ends.
    fn refresh_typst(&mut self, cx: &mut Context<Self>) {
        let Some(user) = self.user_typst_folder().filter(|_| self.graph_typst_folder().is_some()) else { return };
        self.snippets.project_pending();
        self.typst.scheduled = None;
        if self.typst.pass.is_some() {
            self.typst.again = true;
            return;
        }
        let task = match self.workspace.prepare_project(&user, self.read_only()) {
            Ok(task) => task,
            Err(error) => {
                self.typst.loaded = false;
                if std::mem::take(&mut self.typst.opening) {
                    self.status = Some(format!("Cannot open the Typst folder: {error}").into());
                }
                return self.typst_problem(Some(format!("Cannot sync the Typst folder: {error}")), cx);
            }
        };
        let (opening, migration) = (self.typst.opening, self.old_templates());
        let settling = self.workspace.settling();
        let working = cx.background_spawn(async move {
            // The Pass Reads the Change Log From the Disk.
            settling.wait().await;
            // Before the Pass, Which Loads the Person's Folder Along With the Graph's.
            let moved = migration
                .map(|(old, chosen)| kastalia_export::template::migrate(&old, chosen.as_deref(), &user).map_err(|error| error.to_string()));
            (moved, if opening { task.run_for_open() } else { task.run() })
        });
        // Switching Graphs Replaces This State, Which Drops the Pass Before It Can Reach the Next Graph.
        self.typst.pass = Some(cx.spawn(async move |this, cx| {
            let (moved, prepared) = working.await;
            this.update(cx, |this, cx| {
                let done = prepared.and_then(|prepared| this.workspace.commit_project(prepared));
                this.finish_typst_pass(done, opening, cx);
                if let Some(moved) = moved {
                    this.finish_migration(moved);
                }
            })
            .ok();
        }));
    }

    fn finish_typst_pass(&mut self, done: kastalia_runtime::Result<Option<(Report, Project)>>, opening: bool, cx: &mut Context<Self>) {
        self.typst.pass = None;
        let again = std::mem::take(&mut self.typst.again);
        match done {
            Ok(Some((report, project))) => {
                // A File Still on Its Way May Be the Template, So a PDF Waits for It.
                self.typst.loaded = report.pending.is_empty();
                if project.fingerprint() != self.typst.project.fingerprint() {
                    self.typst.project = Arc::new(project);
                }
                self.snippets.set_project(self.typst.project.clone(), self.typst.loaded && !again && self.typst.scheduled.is_none());
                self.typst.waits = if report.pending.is_empty() { 0 } else { self.typst.waits + 1 };
                if self.typst.waits > 0 {
                    let wait = RETRY * 2u32.pow((self.typst.waits - 1).min(4));
                    self.schedule_typst(wait.min(RETRY_AT_MOST), cx);
                }
                if let Some(news) = news(&report) {
                    self.inform(news);
                }
                self.typst_problem(problem(&report, self.typst.waits >= PATIENCE), cx);
                if opening && let Some(folder) = self.graph_typst_folder() {
                    self.typst.opening = false;
                    self.open_in_editor(&folder, cx);
                }
            }
            // The Graph or the Files Moved During the Pass, So It Starts Over.
            Ok(None) => self.schedule_typst(SETTLE, cx),
            // The Last Project That Loaded Stays, So a Half-Written Folder Does Not Blank the Page.
            Err(error) => {
                self.typst.loaded = false;
                self.typst_problem(Some(format!("Cannot sync the Typst folder: {error}")), cx);
                if std::mem::take(&mut self.typst.opening) {
                    self.status = Some(format!("Cannot open the Typst folder: {error}").into());
                }
                self.schedule_typst(RETRY, cx);
            }
        }
        if again {
            self.schedule_typst(SETTLE, cx);
        }
        cx.notify();
    }

    /// The files as they are now, or why they are not known: the folder may still be read, or cannot be.
    pub(crate) fn typst_project(&self) -> Result<Arc<Project>, String> {
        let followed = self.graph_typst_folder().is_some() && self.user_typst_folder().is_some();
        match (&self.typst.problem, self.typst.loaded || !followed) {
            (_, true) => Ok(self.typst.project.clone()),
            (Some(problem), false) => Err(problem.clone()),
            (None, false) => Err("Some Typst files are still loading. Try again in a moment.".into()),
        }
    }

    /// Shows `problem` in the status line when it is a new one.
    fn typst_problem(&mut self, problem: Option<String>, cx: &mut Context<Self>) {
        if problem != self.typst.problem {
            if let Some(problem) = &problem {
                tracing::warn!(%problem, "the Typst folder");
                self.status = Some(problem.clone().into());
            }
            self.typst.problem = problem;
            cx.notify();
        }
    }

    /// Opens the open graph's folder in the chosen editor, with its starter files. A pass comes
    /// first, so the graph's own files are there before any starter file could take their place.
    pub(crate) fn open_typst_folder(&mut self, cx: &mut Context<Self>) {
        match self.graph_typst_folder() {
            Some(folder) => {
                // The Person's Own Files Must Never Sit Where a Shared Graph Syncs From.
                if let Some(Err(error)) = self.user_typst_folder().map(|user| kastalia_typst::check_roots(&user, &folder)) {
                    self.status = Some(format!("Cannot open {}: {error}", folder.display()).into());
                    return cx.notify();
                }
                if self.config_dir.is_none() {
                    return self.open_in_editor(&folder, cx);
                }
                self.typst.opening = true;
                self.refresh_typst(cx);
            }
            None => {
                self.status = Some("This graph is not saved to a folder, so it has no Typst files.".into());
                cx.notify();
            }
        }
    }

    /// Opens the graph's folder to edit its slash snippets, writing a starter `snippets.json` first
    /// when it has none.
    pub(crate) fn open_snippets(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.graph_typst_folder() else {
            return self.open_typst_folder(cx);
        };
        if let Some(Err(error)) = self.user_typst_folder().map(|user| kastalia_typst::check_roots(&user, &folder)) {
            self.status = Some(format!("Cannot open {}: {error}", folder.display()).into());
            return cx.notify();
        }
        if let Err(error) = kastalia_typst::start_snippets(&folder) {
            self.status = Some(format!("Cannot write {}: {error}", kastalia_typst::SNIPPETS).into());
            return cx.notify();
        }
        self.open_typst_folder(cx);
    }

    /// Writes a plugin's Typst library to the graph's folder and imports it in `lib.typ`, keeping what
    /// is there.
    pub(crate) fn set_up_library(&mut self, library: PluginLibrary, cx: &mut Context<Self>) {
        if self.read_only() {
            self.inform("You can only read this graph, so its Typst files stay as they are.");
            return cx.notify();
        }
        let Some(user) = self.user_typst_folder().filter(|_| self.graph_typst_folder().is_some()) else {
            self.status = Some("This graph has no configured Typst folder.".into());
            return cx.notify();
        };
        if self.typst.setup.is_some() {
            return;
        }
        let task = match self.workspace.prepare_project(&user, self.read_only()) {
            Ok(task) => task,
            Err(error) => {
                self.status = Some(format!("Cannot set up {}: {error}", library.title).into());
                return cx.notify();
            }
        };
        let PluginLibrary { title, file, source, .. } = library;
        let name = file.clone();
        let working = cx.background_spawn(async move { task.add_library(&name, &source) });
        self.typst.setup = Some(cx.spawn(async move |this, cx| {
            let result = working.await;
            this.update(cx, |this, cx| {
                this.typst.setup = None;
                match result {
                    Ok(added) => {
                        this.refresh_typst(cx);
                        this.inform(match (added.created, added.imported) {
                            (true, true) => format!("Added {title} in {file} and imported it in lib.typ. Type / and a name from it."),
                            (true, false) => format!("Added {title} in {file}. Type / and a name from it."),
                            (false, true) => format!("Imported {file} in lib.typ, so blocks can use it."),
                            (false, false) => format!("{title} is set up. Edit {file} in the Typst folder to add your own."),
                        });
                    }
                    Err(error) => this.status = Some(format!("Cannot set up {title}: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Opens the person's own folder, whose files apply to every graph.
    pub(crate) fn open_user_typst_folder(&mut self, cx: &mut Context<Self>) {
        if let Some(folder) = self.user_typst_folder() {
            if let Err(error) = kastalia_typst::scaffold(&folder) {
                self.status = Some(format!("Cannot open {}: {error}", folder.display()).into());
                return cx.notify();
            }
            self.open_in_editor(&folder, cx);
        }
    }

    fn open_in_editor(&mut self, folder: &Path, cx: &mut Context<Self>) {
        if let Err(error) = kastalia_typst::open(folder, self.settings.typst_editor.into()) {
            self.status = Some(format!("Cannot open {}: {error}. Choose another editor in Settings > Typst.", folder.display()).into());
        }
        cx.notify();
    }

    /// Chooses the editor Typst folders open in.
    pub(crate) fn set_typst_editor(&mut self, editor: TypstEditor, cx: &mut Context<Self>) {
        self.settings.typst_editor = editor;
        self.save_settings();
        cx.notify();
    }

    /// The folder of PDF templates kept beside the settings and the one chosen from it, until they
    /// are copied to the person's `typst` folder.
    fn old_templates(&self) -> Option<(PathBuf, Option<String>)> {
        let old = self.config_dir.as_ref().filter(|_| !self.settings.templates_moved)?.join("templates");
        old.is_dir().then(|| (old, self.settings.export_template.clone()))
    }

    /// Takes note of copied templates. Copies that failed are tried again with the next pass; a
    /// template the folder cannot hold, or a chosen one that is gone, is said once.
    fn finish_migration(&mut self, moved: Result<Migration, String>) {
        let moved = match moved {
            Ok(moved) if moved.failed.is_empty() => moved,
            Ok(moved) => {
                let names: Vec<_> = moved.failed.iter().map(|(name, why)| format!("{name} ({why})")).collect();
                self.status = Some(format!("Cannot copy these PDF templates to your Typst folder yet: {}", names.join(", ")).into());
                return;
            }
            Err(error) => {
                self.status = Some(format!("Cannot copy your PDF templates to your Typst folder yet: {error}").into());
                return;
            }
        };
        self.settings.templates_moved = true;
        self.settings.export_template = None;
        self.save_settings();
        if let Some(name) = moved.missing_selected {
            self.status = Some(format!("Your PDF template {name} is gone. Exports now use template.typ, or the built-in layout.").into());
        } else if !moved.skipped.is_empty() {
            self.status = Some(format!("Your Typst folder cannot hold these PDF templates: {}", moved.skipped.join(", ")).into());
        } else if !moved.copied.is_empty() || moved.default_copied {
            self.inform("Your PDF templates are now in your Typst folder.");
        }
    }
}

impl From<TypstEditor> for Editor {
    fn from(editor: TypstEditor) -> Self {
        match editor {
            TypstEditor::System => Self::System,
            TypstEditor::Zed => Self::Zed,
            TypstEditor::VsCode => Self::VsCode,
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// What a pass changed that the person should look at.
fn news(report: &Report) -> Option<String> {
    (!report.conflicts.is_empty()).then(|| {
        format!(
            "Typst files changed here and on another device. The newest versions are in place, and the older ones were kept beside them: {}.",
            report.conflicts.join(", ")
        )
    })
}

/// What keeps files from syncing. Files still on their way are only worth a word when `overdue`.
fn problem(report: &Report, overdue: bool) -> Option<String> {
    if overdue && !report.pending.is_empty() {
        let waiting: Vec<_> = report.pending.iter().map(|(path, why)| format!("{path} ({why})")).collect();
        return Some(format!("These Typst files are not here yet: {}", waiting.join(", ")));
    }
    if !report.limited.is_empty() {
        return Some(format!("The Typst folder is full, so these files do not sync: {}", report.limited.join(", ")));
    }
    if !report.local_only.is_empty() {
        return Some(format!(
            "You can only read this graph, so your changes to its Typst files stay on this device: {}",
            report.local_only.join(", ")
        ));
    }
    (!report.skipped.is_empty()).then(|| format!("These Typst files do not sync: {}", report.skipped.join(", ")))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use crate::app::Outliner;
    use crate::plugins::PluginLibrary;
    use gpui_kit::TestAppContext;
    use kastalia_runtime::Workspace;

    #[gpui_kit::test]
    fn the_folder_is_made_on_request_and_a_save_is_loaded_and_synced(cx: &mut TestAppContext) {
        let folder = std::env::temp_dir().join(format!("kastalia-typst-ui-{}", kastalia_domain::NodeId::generate()));
        std::fs::create_dir_all(folder.join("config/templates")).unwrap();
        std::fs::write(folder.join("config/templates/Report.typ"), "#let template(body, ..) = body").unwrap();
        cx.update(gpui_kit::init);
        let workspace = Workspace::open(folder.join("graph.db")).unwrap();
        let (outliner, cx) = cx.add_window_view(|window, cx| {
            let mut this = Outliner::construct(workspace, "test".into(), Some(folder.join("config")), None, window, cx);
            this.settings.export_template = Some("Report".into());
            this.follow_typst_folders(cx);
            this
        });
        cx.run_until_parked();
        let before = outliner.update(cx, |this, cx| {
            assert!(!folder.join("typst").exists(), "nothing is written before the folder is asked for");
            assert_eq!(this.settings.export_template, None, "the old template moved");
            assert!(this.typst.project.files().contains_key("template.typ"));
            assert_eq!(kastalia_export::template::names(&this.typst.project), ["Report"], "pages can still choose it by name");
            let before = this.typst.project.fingerprint();
            kastalia_typst::scaffold(&this.graph_typst_folder().unwrap()).unwrap();
            std::fs::write(folder.join("typst/lib.typ"), "#let callout(body) = box(body)").unwrap();
            this.refresh_typst(cx);
            before
        });
        cx.run_until_parked();
        outliner.update(cx, |this, _| {
            assert_ne!(this.typst.project.fingerprint(), before);
            assert_eq!(this.status, None);
            let user = this.user_typst_folder().unwrap();
            assert!(this.workspace.sync_project(&user, false).unwrap().published.is_empty(), "the refresh already synced it");
        });
        let library = PluginLibrary {
            package: "com.example.cards".into(),
            title: "Word Cards".into(),
            file: "cards.typ".into(),
            source: "#let word(front, back) = [#front #back]\n".into(),
        };
        outliner.update(cx, |this, cx| this.set_up_library(library, cx));
        cx.run_until_parked();
        outliner.update(cx, |this, _| {
            assert_eq!(this.status, None);
            assert_eq!(this.typst.project.functions("cards.typ").list.len(), 1);
            let library = std::fs::read_to_string(folder.join("typst/lib.typ")).unwrap();
            assert!(library.starts_with("#let callout(body) = box(body)"));
            assert!(library.ends_with("#import \"cards.typ\": *\n"));
            assert!(this.workspace.sync_project(&this.user_typst_folder().unwrap(), false).unwrap().published.is_empty());
        });
        assert!(folder.join("config/templates/Report.typ").exists(), "the old template stays");
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
        drop(outliner);
        std::fs::remove_dir_all(&folder).ok();
    }
}
