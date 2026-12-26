/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Rolling backups of the open graph: one when it opens and then hourly while it changes; one of every
// graph before an update goes in; and File > Backups, which saves the open graph with its files as one
// file, restores either kind as a graph of its own and shows the folder. All of it runs off the UI
// thread, except what is left to do when the app quits into an update.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::system::{self, Opening};
use kastalia_registry::Registry;
use kastalia_runtime::{archive, backup};

/* === Constants === */

/// How often the open graph is checked for a backup that is due.
const CHECK: Duration = Duration::from_secs(10 * 60);

/// How long a backup or restore runs before the status bar says how far it is, and how often it does.
const SHOWN: Duration = Duration::from_millis(300);

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The window's side of backups.
#[derive(Default)]
pub(crate) struct Backups {
    /// The loop that backs up the open graph, and the graph and revision it last checked.
    rolling: Option<Task<()>>,
    seen: Option<(PathBuf, u64)>,

    /// The backup or restore the person asked for, while it runs.
    asked: Option<Asked>,
}

/// A backup or restore under way.
struct Asked {
    /// What it does, such as "Backing up Work".
    doing: String,

    /// Set once leaving warned that it is not done.
    warned: bool,
    _shown: Task<()>,
}

/// How far a backup or restore is: the bytes done and the bytes in all.
#[derive(Default)]
struct Progress(AtomicU64, AtomicU64);

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    /// Starts the backup loop: whenever the open graph changed since the last check (or was just
    /// opened), a backup is taken if the newest is an hour old, and old ones are thinned out.
    pub(crate) fn schedule_backups(&mut self, cx: &mut Context<Self>) {
        self.backups.rolling = Some(cx.spawn(async move |this, cx| {
            loop {
                let job = this
                    .update(cx, |this, _| {
                        let path = this.workspace.path()?.to_owned();
                        let seen = (path.clone(), this.workspace.revision());
                        if this.backups.seen.as_ref() == Some(&seen) {
                            return None;
                        }
                        this.backups.seen = Some(seen);
                        Some(path)
                    })
                    .ok()
                    .flatten();
                if let Some(path) = job {
                    cx.background_executor().spawn(async move { back_up(&path) }).await;
                }
                cx.background_executor().timer(CHECK).await;
            }
        }));
    }

    /// Asks where to save the open graph as one file, and saves it there with all its files.
    pub(crate) fn save_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = format!("{} {}.{}", crate::export::file_stem(&self.graph_name), crate::tasks::today_text(), archive::EXTENSION);
        let chosen = cx.prompt_for_new_path(&system::downloads(), Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(target))) = chosen.await else { return };
            this.update_in(cx, |this, window, cx| this.save_backup_to(target, window, cx)).ok();
        })
        .detach();
    }

    fn save_backup_to(&mut self, target: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy_with_backup(cx) {
            return;
        }
        if !self.commit_text(window, cx) {
            return cx.notify();
        }
        let Some(database) = self.workspace.path().map(Path::to_owned) else { return };
        let (graph, blobs) = (self.graph_name.clone(), self.workspace.blob_store());
        let progress = self.start_backup(format!("Backing up {graph}"), cx);
        let (path, settling) = (target.clone(), self.workspace.settling());
        let saved = cx.background_spawn(async move {
            // The Backup Is Read From the Disk, So It Waits for the Edits Still on Their Way There.
            if !settling.wait().await {
                return Err("recent edits could not be saved".to_owned());
            }
            archive::save(&database, blobs.as_ref(), &path, progress.hear()).map_err(|error| error.to_string())
        });
        cx.spawn(async move |this, cx| {
            let saved = saved.await;
            this.update(cx, |this, cx| {
                this.end_backup();
                match saved {
                    Ok(missing) => {
                        let left_out = missing_text(missing, "not on this device or damaged, so the backup does not have");
                        this.inform(format!("Backed up {graph} to {}.{left_out}", target.display()));
                    }
                    Err(error) => this.status = Some(format!("Cannot back up {graph}: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Opens the open graph's backups folder in the system's file manager.
    pub(crate) fn show_backups(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.workspace.path().map(backup::folder_for) else { return };
        if let Err(error) = std::fs::create_dir_all(&folder) {
            self.status = Some(format!("Cannot open {}: {error}", folder.display()).into());
            return cx.notify();
        }
        Self::open_path(folder.clone(), system::open, cx, move |this, opened, cx| {
            if !matches!(opened, Opening::Done) {
                this.status = Some(format!("Backups are in {}.", folder.display()).into());
                cx.notify();
            }
        });
    }

    /// Asks for a backup file and restores it as a new graph beside the others, then opens it. The
    /// open graph and the backup are left as they are.
    pub(crate) fn restore_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Restore From Backup".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = paths.await else { return };
            let Some(path) = paths.pop() else { return };
            this.update_in(cx, |this, window, cx| this.restore_from(path, window, cx)).ok();
        })
        .detach();
    }

    /// Reads the backup on a worker and then opens it as a new graph in the library. A rolling backup is
    /// named after the graph it was taken of, a saved file after itself.
    fn restore_from(&mut self, source: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy_with_backup(cx) {
            return;
        }
        let stem = source.file_stem().map_or_else(|| "Backup".to_owned(), |stem| stem.to_string_lossy().into_owned());
        let origin = backup::database_of(&source).and_then(|database| Some(self.registry.find_path(&database)?.name.clone()));
        let name = origin.map_or_else(|| stem.clone(), |name| format!("{name} (Restored)"));
        let progress = self.start_backup(format!("Restoring {stem}"), cx);
        let library = self.library();
        let restored = cx.background_spawn(async move { archive::restore(&source, &library, progress.hear()) });
        cx.spawn_in(window, async move |this, cx| {
            let restored = restored.await;
            this.update_in(cx, |this, window, cx| {
                this.end_backup();
                let opened = restored.map_err(|error| error.to_string()).and_then(|restored| {
                    let missing = restored.missing;
                    this.place_restored(&name, restored).map(|name| (name, missing))
                });
                match opened {
                    Ok((name, missing)) => {
                        this.save_registry();
                        let missing = missing_text(missing, "not in the backup, so the graph does not have");
                        let told = format!("Restored the backup as the graph {name}.{missing}");
                        this.switch_then(&name, window, cx, move |this, opened, _, cx| {
                            // A Graph That Could Not Be Opened Has Said Why.
                            if opened {
                                this.inform(told);
                                cx.notify();
                            }
                        });
                    }
                    Err(error) => this.status = Some(format!("Cannot restore {stem}: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Gives a restored graph a folder of its own in the library, under a free name like `name`.
    fn place_restored(&mut self, name: &str, restored: archive::Restored) -> Result<String, String> {
        let library = self.library();
        let name = self.registry.free_name_in(name, &library).map_err(|error| error.to_string())?;
        let database = self.registry.create_in(&name, &library).map_err(|error| error.to_string())?.path.clone();
        restored.place(&database).map_err(|error| {
            let _ = self.registry.cancel_create(&name);
            error.to_string()
        })?;
        Ok(name)
    }

    /// Whether a backup or restore is under way, saying so when it is.
    fn busy_with_backup(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(asked) = &self.backups.asked else { return false };
        self.status = Some(format!("{} is not done yet.", asked.doing).into());
        cx.notify();
        true
    }

    /// Notes that a backup or restore began; the status bar says how far it is once it takes a while.
    fn start_backup(&mut self, doing: String, cx: &mut Context<Self>) -> Arc<Progress> {
        let progress = Arc::new(Progress::default());
        let (said, heard) = (doing.clone(), Arc::clone(&progress));
        let shown = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SHOWN).await;
                let (done, total) = (heard.0.load(Ordering::Relaxed), heard.1.load(Ordering::Relaxed));
                let far = if total == 0 { String::new() } else { format!(" {}", crate::adding::progress_text(done, total)) };
                let shown = this.update(cx, |this, cx| {
                    this.notice = Some(format!("{said}…{far}").into());
                    cx.notify();
                });
                if shown.is_err() {
                    return;
                }
            }
        });
        self.backups.asked = Some(Asked { doing, warned: false, _shown: shown });
        progress
    }

    fn end_backup(&mut self) {
        self.backups.asked = None;
        self.notice = None;
    }

    /// Whether the window can be left while a backup or restore runs: the first attempt is refused with a
    /// warning, a second one goes ahead without it.
    pub(crate) fn leave_backup(&mut self) -> bool {
        let Some(asked) = self.backups.asked.as_mut().filter(|asked| !asked.warned) else { return true };
        asked.warned = true;
        self.status = Some(format!("{} is not done yet. Wait for it, or try again to leave without it.", asked.doing).into());
        false
    }

    /// Every graph on this device by name with its database: the listed ones, and the open one when it is
    /// not listed.
    pub(crate) fn graphs_to_back_up(&self) -> Vec<(String, PathBuf)> {
        let mut graphs = listed(&self.registry);
        if let Some(path) = self.workspace.path()
            && self.registry.find_path(path).is_none()
        {
            graphs.push((self.graph_name.to_string(), path.to_owned()));
        }
        graphs
    }
}

impl Progress {
    /// What the worker tells how far it is.
    fn hear(self: Arc<Self>) -> impl FnMut(u64, u64) {
        move |done, total| {
            self.0.store(done, Ordering::Relaxed);
            self.1.store(total, Ordering::Relaxed);
        }
    }
}

/* === Public Functions === */

/// Takes a backup of the graph at `database` now, whether or not one is due.
pub(crate) fn take_now(database: &Path) -> Result<(), String> {
    backup::take(database, &backup::folder_for(database)).map(|_| ()).map_err(|error| error.to_string())
}

/// The graphs in `registry` by name, each with its database.
pub(crate) fn listed(registry: &Registry) -> Vec<(String, PathBuf)> {
    registry.graphs.iter().map(|graph| (graph.name.clone(), graph.path.clone())).collect()
}

/// Backs up each of `graphs` before the app is updated, except those unchanged since the last update's
/// backup and those whose database is not there. Returns what went wrong, if anything did; an update
/// then waits for the person to decide.
pub(crate) fn before_update(graphs: &[(String, PathBuf)]) -> Option<String> {
    let mut failed = Vec::new();
    for (name, database) in graphs.iter().filter(|(_, database)| database.is_file()) {
        match backup::take_before_update(database, &backup::folder_for(database)) {
            Ok(Some(taken)) => {
                tracing::info!(path = %taken.path.display(), "backed up a graph before an update");
                thin_out(database);
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(%error, graph = %name, "cannot back up a graph before an update");
                failed.push(format!("{name} could not be backed up: {error}."));
            }
        }
    }
    (!failed.is_empty()).then(|| failed.join(" "))
}

/* === Private Functions === */

/// " 2 files are <why> them.", or nothing when none are missing.
fn missing_text(missing: usize, why: &str) -> String {
    match missing {
        0 => String::new(),
        1 => format!(" 1 attached file is {why} it."),
        missing => format!(" {missing} attached files are {why} them."),
    }
}

/// Takes the graph's backup when one is due and thins out the old ones, logging what happened.
fn back_up(database: &Path) {
    let folder = backup::folder_for(database);
    match backup::take_if_due(database, &folder) {
        Ok(Some(taken)) => tracing::info!(path = %taken.path.display(), "backed up the graph"),
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "cannot back up the graph"),
    }
    thin_out(database);
}

/// Removes the graph's backups that are no longer kept.
fn thin_out(database: &Path) {
    match backup::prune(&backup::folder_for(database), backup::KEEP_RECENT, backup::KEEP_DAILY) {
        Ok(0) => {}
        Ok(removed) => tracing::info!(removed, "removed old backups"),
        Err(error) => tracing::warn!(%error, "cannot remove old backups"),
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    // Named One by One: a Glob Would Bring In `gpui_kit::test` in Place of the Standard `#[test]`.
    use super::before_update;
    use crate::app::Outliner;
    use crate::app::tests::{act, open};
    use gpui_kit::base::Root;
    use gpui_kit::{AppContext as _, Entity, TestAppContext, WindowHandle};
    use kastalia_runtime::backup;

    /// The app with the graph Work open in a library under `data`, a file in its first block.
    fn open_work(data: &std::path::Path, cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<Outliner>) {
        let (window, outliner) = open(cx);
        outliner.update(cx, |this, _| this.data_dir = data.to_owned());
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.switch_graph("Work", window, cx)));
        outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            let block = this.workspace.read(|graph| graph.node(today).unwrap().children[0]);
            let file = kastalia_runtime::store_bytes(this.workspace.blobs(), "plan.pdf", b"the plan").unwrap();
            this.workspace.place_stored(block, None, vec![file]).unwrap();
            this.workspace.save_pending().unwrap();
        });
        (window, outliner)
    }

    #[gpui_kit::test]
    fn a_saved_graph_restores_as_one_named_after_its_file(cx: &mut TestAppContext) {
        let data = tempfile::tempdir().unwrap();
        let (window, outliner) = open_work(data.path(), cx);
        let target = data.path().join("Work 2026-12-25.kastalia-backup");
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.save_backup_to(target.clone(), window, cx)));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.status, None);
            assert_eq!(this.notice.as_deref(), Some(format!("Backed up Work to {}.", target.display()).as_str()));
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.restore_from(target.clone(), window, cx)));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.graph_name, "Work 2026-12-25", "{:?}", this.status);
            let hash = this.workspace.blobs().list().unwrap().remove(0);
            assert_eq!(this.workspace.blobs().get(&hash).unwrap(), b"the plan");
            assert!(this.registry.get("Work").is_some(), "the graph it was saved from stays");
        });
        // A Rolling Backup Is Named After Its Graph.
        let work = outliner.read_with(cx, |this, _| this.registry.get("Work").unwrap().path.clone());
        let taken = backup::take(&work, &backup::folder_for(&work)).unwrap();
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.restore_from(taken.path, window, cx)));
        outliner.read_with(cx, |this, _| assert_eq!(this.graph_name, "Work (Restored)", "{:?}", this.status));

        std::fs::write(&target, b"no backup").unwrap();
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.restore_from(target, window, cx)));
        outliner.read_with(cx, |this, _| {
            assert!(this.status.as_deref().unwrap().starts_with("Cannot restore Work 2026-12-25: "), "{:?}", this.status);
            assert_eq!((this.graph_name.as_str(), this.registry.graphs.len()), ("Work (Restored)", 3), "and nothing changes");
        });
    }

    #[gpui_kit::test]
    fn leaving_while_a_backup_runs_warns_once(cx: &mut TestAppContext) {
        let data = tempfile::tempdir().unwrap();
        let (window, outliner) = open_work(data.path(), cx);
        let target = data.path().join("Work.kastalia-backup");
        cx.update_window(window.into(), |_, window, cx| {
            outliner.update(cx, |this, cx| {
                this.save_backup_to(target.clone(), window, cx);
                assert!(!this.ready_to_leave(window, cx));
                assert!(this.status.as_deref().unwrap().starts_with("Backing up Work is not done yet."));
                assert!(this.ready_to_leave(window, cx));
            });
        })
        .unwrap();
        cx.run_until_parked();
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| assert!(this.ready_to_leave(window, cx))));
    }

    #[gpui_kit::test]
    fn every_graph_is_backed_up_before_an_update_and_a_failure_is_named(cx: &mut TestAppContext) {
        let data = tempfile::tempdir().unwrap();
        let (window, outliner) = open_work(data.path(), cx);
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.switch_graph("Home", window, cx)));
        let mut graphs = outliner.read_with(cx, |this, _| this.graphs_to_back_up());
        assert_eq!(graphs.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["Work", "Home"]);
        graphs.push(("Unplugged".into(), data.path().join("gone").join("graph.db")));
        assert_eq!(before_update(&graphs), None);
        for (_, database) in &graphs[..2] {
            assert_eq!(backup::list(&backup::folder_for(database)).unwrap().iter().filter(|backup| backup.before_update).count(), 1);
        }
        let broken = data.path().join("broken.db");
        std::fs::write(&broken, b"not a database, but long enough to be read as one").unwrap();
        graphs.push(("Broken".into(), broken));
        let failed = before_update(&graphs).unwrap();
        assert!(failed.starts_with("Broken could not be backed up: ") && !failed.contains("Work"), "{failed}");
    }
}
