/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Importing a Logseq graph or a folder of Markdown while the window stays in use: a worker reads the
// folder and stores its files, and the pages come into the graph a few at a time between frames.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use kastalia_import::{Import, Outline, logseq, markdown};
use kastalia_runtime::Workspace;
use kastalia_runtime::workspace::WorkspaceSession;

/* === Constants === */

/// How long work holds the window in one go before input and frames get their turn.
pub(crate) const SLICE: Duration = Duration::from_millis(4);

/// How often the status line says how far an import is.
const TOLD: Duration = Duration::from_millis(250);

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    /// Asks for a Logseq DB graph, its folder or `db.sqlite`, imports it and says what came over.
    pub(crate) fn import_logseq(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_import("Import Logseq Graph", logseq::ORIGIN, logseq::database::read, window, cx);
    }

    /// Asks for a folder of Markdown files, a Logseq file graph or an Obsidian vault, or one Markdown
    /// file, imports it and says what came over.
    pub(crate) fn import_markdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_import("Import Markdown", markdown::ORIGIN, markdown::read, window, cx);
    }

    fn ask_import(
        &mut self, prompt: &'static str, origin: &'static str, read: fn(&Path) -> kastalia_import::Result<Outline>, window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_text(window, cx);
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = paths.await else { return };
            let Some(path) = paths.pop() else { return };
            this.update(cx, |this, cx| this.import(path, origin, read, cx)).ok();
        })
        .detach();
    }

    /// Imports what `read` finds at `path`, and says in the status line how far it is and what came over.
    pub(crate) fn import(
        &mut self, path: PathBuf, origin: &'static str, read: fn(&Path) -> kastalia_import::Result<Outline>, cx: &mut Context<Self>,
    ) {
        let session = self.workspace.session();
        self.inform("Reading what to import…");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = run(&this, &session, path, origin, read, cx).await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(told) => this.inform(told),
                    Err(error) => this.status = Some(format!("Import failed: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Runs `change` on the workspace of `session`.
    fn importing<T>(
        &mut self, session: &WorkspaceSession, change: impl FnOnce(&mut Workspace) -> kastalia_import::Result<T>,
    ) -> Result<T, String> {
        if !session.belongs_to(&self.workspace) {
            return Err("another graph was opened. Import again to add the rest.".to_owned());
        }
        change(&mut self.workspace).map_err(|error| error.to_string())
    }
}

/* === Public Functions === */

/* === Private Functions === */

async fn run(
    this: &WeakEntity<Outliner>, session: &WorkspaceSession, path: PathBuf, origin: &'static str,
    read: fn(&Path) -> kastalia_import::Result<Outline>, cx: &mut AsyncApp,
) -> Result<String, String> {
    let (graph, blobs) = this.read_with(cx, |this, _| (this.workspace.store().graph_id(), this.workspace.blob_store())).map_err(closed)?;
    let reading = cx.background_spawn(async move { read(&path).map(|outline| Import::new(graph, origin, outline)) });
    let mut import = reading.await.map_err(|error| error.to_string())?;
    let mut told = Instant::now();
    loop {
        let more = this.update(cx, |this, cx| {
            let started = Instant::now();
            let more = this.importing(session, |workspace| {
                while started.elapsed() < SLICE {
                    if !import.add_page(workspace)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            })?;
            // A Frame After Every Slice Would Work Out the Page Lists Anew Each Time.
            if told.elapsed() >= TOLD {
                told = Instant::now();
                let (done, total) = import.progress();
                this.inform(format!("Importing: {done} of {total} pages."));
                cx.notify();
            }
            Ok::<_, String>(more)
        });
        if !more.map_err(closed)?? {
            break;
        }
        pause(cx).await;
    }
    while let Some((block, path)) =
        this.update(cx, |this, _| this.importing(session, |workspace| Ok(import.next_file(workspace)))).map_err(closed)??
    {
        let (blobs, source) = (blobs.clone(), path.clone());
        let stored = cx.background_spawn(async move { kastalia_runtime::store_path(blobs.as_ref(), &source) }).await;
        this.update(cx, |this, _| this.importing(session, |workspace| import.attach(workspace, block, &path, stored)))
            .map_err(closed)??;
    }
    let report = this.update(cx, |this, _| this.importing(session, |workspace| import.finish(workspace))).map_err(closed)??;
    Ok(report.summary())
}

/// What an import says when the window is gone.
fn closed<E>(_: E) -> String {
    "the window was closed".to_owned()
}

/// Lets the window answer input and draw before the next slice of a longer job.
pub(crate) async fn pause(cx: &AsyncApp) {
    cx.background_executor().timer(Duration::from_millis(1)).await;
}

/* === Tests === */

#[cfg(test)]
mod tests {
    // Named One by One: a Glob Would Bring In `gpui_kit::test` in Place of the Standard `#[test]`.
    use crate::app::tests::open;
    use gpui_kit::TestAppContext;
    use kastalia_import::markdown;
    use std::time::Duration;

    #[gpui_kit::test]
    fn a_folder_comes_in_between_frames_with_its_files(cx: &mut TestAppContext) {
        let (_, outliner) = open(cx);
        let folder = tempfile::tempdir().unwrap();
        for page in 0..50 {
            std::fs::write(folder.path().join(format!("Page {page}.md")), format!("- links [[Page {}]]\n", page + 1)).unwrap();
        }
        std::fs::write(folder.path().join("plan.pdf"), b"plan").unwrap();
        std::fs::write(folder.path().join("Files.md"), "- see ![plan](plan.pdf)\n").unwrap();
        outliner.update(cx, |this, cx| {
            this.import(folder.path().to_owned(), markdown::ORIGIN, markdown::read, cx);
            assert!(this.workspace.index().find_page("Page 0").is_none(), "nothing is read while the window waits");
        });
        for _ in 0..200 {
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_millis(2));
        }
        outliner.read_with(cx, |this, _| {
            assert!((0..50).all(|page| this.workspace.index().find_page(&format!("Page {page}")).is_some()));
            let notice = this.notice.clone().unwrap_or_default();
            assert!(notice.contains("51 blocks into 51 new") && notice.contains("Attached 1 files"), "{notice}");
            assert!(this.status.is_none());
        });
    }
}
