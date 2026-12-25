/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Rolling backups of the open graph: one when it opens and then hourly while it changes, taken off
// the UI thread; File > Backups shows the folder and restores a backup as a graph of its own.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};
use std::time::Duration;

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::switching::Doing;
use crate::system::{self, Opening};
use kastalia_runtime::backup;

/* === Constants === */

/// How often the open graph is checked for a backup that is due.
const CHECK: Duration = Duration::from_secs(10 * 60);

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    /// Starts the backup loop: whenever the open graph changed since the last check (or was just
    /// opened), a backup is taken if the newest is an hour old, and old ones are thinned out.
    pub(crate) fn schedule_backups(&mut self, cx: &mut Context<Self>) {
        self.backups = Some(cx.spawn(async move |this, cx| {
            loop {
                let job = this
                    .update(cx, |this, _| {
                        let path = this.workspace.path()?.to_owned();
                        let seen = (path.clone(), this.workspace.revision());
                        if this.backed_up.as_ref() == Some(&seen) {
                            return None;
                        }
                        this.backed_up = Some(seen);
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

    fn restore_from(&mut self, backup_file: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let library = self.library();
        let name = match self.registry.free_name_in(&format!("{} (Restored)", self.graph_name), &library) {
            Ok(name) => name,
            Err(error) => {
                self.status = Some(format!("Cannot restore {}: {error}", backup_file.display()).into());
                return cx.notify();
            }
        };
        let database = match self.registry.create_in(&name, &library) {
            Ok(graph) => graph.path.clone(),
            Err(error) => {
                self.status = Some(format!("Cannot restore {}: {error}", backup_file.display()).into());
                return cx.notify();
            }
        };
        self.busy.begin(&name, Doing::Restoring);
        self.inform("Restoring the backup…");
        cx.notify();
        let source = backup_file.clone();
        let restoring = cx.background_spawn(async move { backup::restore_copy(&source, &database).map_err(|error| error.to_string()) });
        cx.spawn_in(window, async move |this, cx| {
            let restored = restoring.await;
            this.update_in(cx, |this, window, cx| {
                this.busy.end(&name, Doing::Restoring);
                if let Err(error) = restored {
                    let _ = this.registry.cancel_create(&name);
                    this.status = Some(format!("Cannot restore {}: {error}", backup_file.display()).into());
                    return cx.notify();
                }
                this.save_registry();
                let told = format!("Restored the backup as the graph {name}.");
                this.switch_then(&name, window, cx, move |this, opened, _, cx| {
                    if opened {
                        this.inform(told);
                        cx.notify();
                    }
                });
            })
            .ok();
        })
        .detach();
    }
}

/* === Public Functions === */

/// Takes a backup of the graph at `database` now, whether or not one is due.
pub(crate) fn take_now(database: &Path) -> Result<(), String> {
    backup::take(database, &backup::folder_for(database)).map(|_| ()).map_err(|error| error.to_string())
}

/* === Private Functions === */

/// Takes the graph's backup when one is due and thins out the old ones, logging what happened.
fn back_up(database: &Path) {
    let folder = backup::folder_for(database);
    match backup::take_if_due(database, &folder) {
        Ok(Some(taken)) => tracing::info!(path = %taken.path.display(), "backed up the graph"),
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "cannot back up the graph"),
    }
    match backup::prune(&folder, backup::KEEP_RECENT, backup::KEEP_DAILY) {
        Ok(0) => {}
        Ok(removed) => tracing::info!(removed, "removed old backups"),
        Err(error) => tracing::warn!(%error, "cannot remove old backups"),
    }
}

/* === Tests === */
