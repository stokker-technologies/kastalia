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
use crate::settings::TypstEditor;
use kastalia_runtime::project::Report;
use kastalia_typst::{Editor, Project, Watch};

/* === Constants === */

/// How long after an outside edit the folder is reconciled, so a burst of them is one pass.
const SETTLE: Duration = Duration::from_millis(400);

/// How soon files whose bytes have not arrived yet are tried again.
const RETRY: Duration = Duration::from_secs(5);

/* === Macros === */

gpui_kit::actions!(kastalia, [OpenTypstFolder, OpenUserTypstFolder]);

/* === Type Aliases === */

/* === Structs === */

/// What the open graph's blocks and exports are typeset with, and what keeps it current.
#[derive(Default)]
pub struct TypstFolder {
    pub project: Arc<Project>,

    /// Why the folders could not be read or reconciled, said once until it changes.
    problem: Option<String>,
    _watches: Vec<Watch>,
    _events: Option<Task<()>>,
    scheduled: Option<Task<()>>,

    /// The pass under way, and whether something changed since it began.
    pass: Option<Task<()>>,
    again: bool,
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
        self.snippets.set_project(Arc::default());
        let (Some(graph), Some(user)) = (self.graph_typst_folder(), self.user_typst_folder()) else { return };
        self.migrate_export_template(&user);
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
        if self.typst.pass.is_some() {
            self.typst.again = true;
            return;
        }
        let task = match self.workspace.prepare_project(&user, self.read_only()) {
            Ok(task) => task,
            Err(error) => return self.typst_problem(Some(format!("Cannot sync the Typst folder: {error}")), cx),
        };
        let working = cx.background_spawn(async move { task.run() });
        // Switching Graphs Replaces This State, Which Drops the Pass Before It Can Reach the Next Graph.
        self.typst.pass = Some(cx.spawn(async move |this, cx| {
            let prepared = working.await;
            this.update(cx, |this, cx| {
                let done = prepared.and_then(|prepared| this.workspace.commit_project(prepared));
                this.finish_typst_pass(done, cx);
            })
            .ok();
        }));
    }

    fn finish_typst_pass(&mut self, done: kastalia_runtime::Result<Option<(Report, Project)>>, cx: &mut Context<Self>) {
        self.typst.pass = None;
        let again = std::mem::take(&mut self.typst.again);
        match done {
            Ok(Some((report, project))) => {
                if project.fingerprint() != self.typst.project.fingerprint() {
                    self.typst.project = Arc::new(project);
                    self.snippets.set_project(self.typst.project.clone());
                }
                if !report.pending.is_empty() {
                    self.schedule_typst(RETRY, cx);
                }
                if let Some(news) = news(&report) {
                    self.inform(news);
                }
                self.typst_problem(problem(&report), cx);
            }
            // The Graph or the Files Moved During the Pass, So It Starts Over.
            Ok(None) => self.schedule_typst(SETTLE, cx),
            // The Last Project That Loaded Stays, So a Half-Written Folder Does Not Blank the Page.
            Err(error) => {
                self.typst_problem(Some(format!("Cannot sync the Typst folder: {error}")), cx);
                self.schedule_typst(RETRY, cx);
            }
        }
        if again {
            self.schedule_typst(SETTLE, cx);
        }
        cx.notify();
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

    /// Opens the open graph's folder in the chosen editor, with its starter files.
    pub(crate) fn open_typst_folder(&mut self, cx: &mut Context<Self>) {
        match self.graph_typst_folder() {
            Some(folder) => {
                // The Person's Own Files Must Never Sit Where a Shared Graph Syncs From.
                if let Some(Err(error)) = self.user_typst_folder().map(|user| kastalia_typst::check_roots(&user, &folder)) {
                    self.status = Some(format!("Cannot open {}: {error}", folder.display()).into());
                    return cx.notify();
                }
                self.open_in_editor(&folder, !self.read_only(), cx);
            }
            None => {
                self.status = Some("This graph is not saved to a folder, so it has no Typst files.".into());
                cx.notify();
            }
        }
    }

    /// Opens the person's own folder, whose files apply to every graph.
    pub(crate) fn open_user_typst_folder(&mut self, cx: &mut Context<Self>) {
        if let Some(folder) = self.user_typst_folder() {
            self.open_in_editor(&folder, true, cx);
        }
    }

    fn open_in_editor(&mut self, folder: &Path, starters: bool, cx: &mut Context<Self>) {
        let made = match starters {
            true => kastalia_typst::scaffold(folder),
            false => Ok(()),
        };
        if let Err(error) = made.and_then(|()| kastalia_typst::open(folder, self.settings.typst_editor.into())) {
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

    /// Copies the PDF templates kept beside the settings to the `typst` folder, once, with the chosen
    /// one as its `template.typ`. The old folder stays as it is. A failed copy is tried again next time.
    fn migrate_export_template(&mut self, user: &Path) {
        if self.settings.templates_moved {
            return;
        }
        let Some(old) = self.config_dir.as_ref().map(|dir| dir.join("templates")).filter(|old| old.is_dir()) else { return };
        let chosen = self.settings.export_template.clone();
        match kastalia_export::template::migrate(&old, chosen.as_deref(), user) {
            Ok(moved) => {
                self.settings.templates_moved = true;
                self.settings.export_template = None;
                self.save_settings();
                if !moved.skipped.is_empty() {
                    self.status =
                        Some(format!("Cannot copy these PDF templates to your Typst folder: {}", moved.skipped.join(", ")).into());
                } else if !moved.copied.is_empty() || moved.default_copied {
                    self.inform("Your PDF templates are now in your Typst folder.");
                }
            }
            Err(error) => self.status = Some(format!("Cannot copy your PDF templates to your Typst folder: {error}").into()),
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
    if !report.conflicts.is_empty() {
        return Some(format!(
            "Typst files changed here and on another device. Your versions were kept beside them: {}.",
            report.conflicts.join(", ")
        ));
    }
    (!report.superseded.is_empty())
        .then(|| format!("Another device's version of these Typst files replaced yours: {}.", report.superseded.join(", ")))
}

/// What keeps files from syncing.
fn problem(report: &Report) -> Option<String> {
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
        assert!(folder.join("config/templates/Report.typ").exists(), "the old template stays");
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
        drop(outliner);
        std::fs::remove_dir_all(&folder).ok();
    }
}
