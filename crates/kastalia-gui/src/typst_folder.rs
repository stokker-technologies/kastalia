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
use kastalia_typst::{Editor, Project, Watch};

// Local Imports
use crate::app::Outliner;
use crate::settings::TypstEditor;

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

    /// Reconciles the graph's folder with the graph, then loads both folders again.
    fn refresh_typst(&mut self, cx: &mut Context<Self>) {
        let (Some(graph), Some(user)) = (self.graph_typst_folder(), self.user_typst_folder()) else { return };
        let mut problem = None;
        match self.workspace.sync_project(self.read_only()) {
            Ok(report) => {
                if !report.conflicts.is_empty() {
                    self.inform(format!(
                        "Typst files changed here and on another device. Your versions were kept beside them: {}.",
                        report.conflicts.join(", ")
                    ));
                }
                if !report.skipped.is_empty() {
                    problem = Some(format!("These Typst files do not sync: {}", report.skipped.join(", ")));
                }
                if !report.pending.is_empty() {
                    self.schedule_typst(RETRY, cx);
                }
            }
            Err(error) => problem = Some(format!("Cannot sync the Typst folder: {error}")),
        }
        match Project::load(&user, &graph) {
            Ok(project) => {
                if project.fingerprint() != self.typst.project.fingerprint() {
                    self.typst.project = Arc::new(project);
                    self.snippets.set_project(self.typst.project.clone());
                }
            }
            // The Last Project That Loaded Stays, So a Half-Written Folder Does Not Blank the Page.
            Err(error) => problem = Some(format!("Cannot read the Typst files: {error}")),
        }
        if problem != self.typst.problem {
            if let Some(problem) = &problem {
                tracing::warn!(%problem, "the Typst folder");
                self.status = Some(problem.clone().into());
            }
            self.typst.problem = problem;
        }
        cx.notify();
    }

    /// Opens the open graph's folder in the chosen editor, with its starter files.
    pub(crate) fn open_typst_folder(&mut self, cx: &mut Context<Self>) {
        match self.graph_typst_folder() {
            Some(folder) => self.open_in_editor(&folder, !self.read_only(), cx),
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

    /// Copies the PDF template chosen before templates moved to the `typst` folder there, once. The
    /// old folder stays as it is. A template that cannot be copied stays chosen, to be tried again.
    fn migrate_export_template(&mut self, user: &Path) {
        let Some(name) = self.settings.export_template.clone() else { return };
        let Some(old) = self.config_dir.as_ref().map(|dir| dir.join("templates")) else { return };
        let found = kastalia_export::template::discover(&old).into_iter().find(|(found, _)| *found == name);
        let Some((_, path)) = found else {
            tracing::warn!(%name, "the chosen PDF template is gone, so the built-in one is used");
            self.settings.export_template = None;
            return self.save_settings();
        };
        match kastalia_export::template::migrate(&path, user) {
            Ok(copied) => {
                self.settings.export_template = None;
                self.save_settings();
                if copied {
                    self.inform(format!("Your PDF template {name} is now template.typ in your Typst folder."));
                }
            }
            Err(error) => self.status = Some(format!("Cannot move the PDF template {name}: {error}").into()),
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
        outliner.update(cx, |this, cx| {
            assert!(!folder.join("typst").exists(), "nothing is written before the folder is asked for");
            assert_eq!(this.settings.export_template, None, "the old template moved");
            assert!(this.typst.project.files().contains_key("template.typ"));
            let before = this.typst.project.fingerprint();
            kastalia_typst::scaffold(&this.graph_typst_folder().unwrap()).unwrap();
            std::fs::write(folder.join("typst/lib.typ"), "#let callout(body) = box(body)").unwrap();
            this.refresh_typst(cx);
            assert_ne!(this.typst.project.fingerprint(), before);
            assert_eq!(this.status, None);
            assert!(this.workspace.sync_project(false).unwrap().published.is_empty(), "the refresh already synced it");
        });
        assert!(folder.join("config/templates/Report.typ").exists(), "the old template stays");
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
        drop(outliner);
        std::fs::remove_dir_all(&folder).ok();
    }
}
