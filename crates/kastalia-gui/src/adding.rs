/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Adding files to a block without holding up the window: a worker copies them into the graph's file
// store while the person goes on writing, and only the edit that names them runs on the UI thread. A
// file goes in where the caret was when it was dropped, wherever that place has moved to since. It shows
// once it is copied, and the disk confirms it afterwards. One that a power cut damaged before that is taken
// out of the store when the graph opens next, and its card turns red.

/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

// Third Party Imports
use gpui_kit::*;
use kastalia_domain::{File, NodeId, file_block};
use kastalia_runtime::BlobStore;

// Local Imports
use crate::app::{Caret, Outliner};
use crate::components::{ToolButton, icon};
use crate::files::size_text;
use crate::theme::ui;

/* === Constants === */

/// How long files take before their card shows, so small ones just appear.
const SHOWN_AFTER: Duration = Duration::from_millis(250);

/// How often the card is redrawn.
const REDRAWN: Duration = Duration::from_millis(100);

/* === Structs === */

/// Files on their way into a block.
pub(crate) struct Adding {
    id: u64,
    block: NodeId,
    label: SharedString,

    /// The bytes to copy.
    total: u64,
    copying: Arc<Copying>,

    /// Set once they take long enough to say so.
    shown: bool,

    /// Set once leaving the graph warned that they are not in yet.
    warned: bool,
    _redraw: Task<()>,
}

/// What the worker and the window tell each other.
#[derive(Default)]
pub(crate) struct Copying {
    done: AtomicU64,
    stopped: AtomicBool,
}

/// Where files go in a block's text: a byte of the text as it was then.
struct Anchor {
    text: String,
    at: usize,
}

/* === Implementations === */

impl Copying {
    fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }

    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }
}

impl Anchor {
    /// The same place in the text as it is `now`.
    fn find(&self, now: &str) -> usize {
        let same = |(old, new): &(char, char)| old == new;
        let before: usize = self.text.chars().zip(now.chars()).take_while(same).map(|(c, _)| c.len_utf8()).sum();
        let most = self.text.len().min(now.len()) - before;
        let mut after = 0;
        for (c, _) in self.text.chars().rev().zip(now.chars().rev()).take_while(same) {
            if after + c.len_utf8() > most {
                break;
            }
            after += c.len_utf8();
        }
        let at = match self.at {
            at if at <= before => at,
            at if at >= self.text.len() - after => now.len() - (self.text.len() - at),
            _ => now.len() - after,
        };
        // A Place Inside a File Is the Place After It.
        file_block::spans(now).into_iter().find(|(range, _)| range.start < at && at < range.end).map_or(at, |(range, _)| range.end)
    }
}

impl Outliner {
    /// Adds the files at `paths` to `block` and then says `message`.
    pub(crate) fn add_paths(&mut self, block: NodeId, paths: Vec<PathBuf>, message: String, window: &mut Window, cx: &mut Context<Self>) {
        let total = paths.iter().filter_map(|path| path.metadata().ok()).map(|meta| meta.len()).sum();
        let name = |path: &PathBuf| path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let label = match paths.as_slice() {
            [path] => name(path),
            paths => format!("{} files", paths.len()),
        };
        let store = move |blobs: &dyn BlobStore, copying: &Copying| {
            let mut before = 0;
            let mut files = Vec::with_capacity(paths.len());
            for path in &paths {
                let copied = kastalia_runtime::store_path_unconfirmed(blobs, path, |read| {
                    copying.done.store(before + read, Ordering::Relaxed);
                    !copying.stopped()
                });
                let file = copied.map_err(|error| format!("Cannot add {}: {error}", name(path)))?;
                before += file.size;
                files.push(file);
            }
            Ok(files)
        };
        self.add_with(block, label, total, message, store, window, cx);
    }

    /// Runs `store` on a worker, which puts files in the graph's file store, then puts them in `block`'s
    /// text as one undoable edit and says `message`. While the block is edited they go where the caret
    /// is, in place of the selection; else at its end.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add_with(
        &mut self, block: NodeId, label: impl Into<SharedString>, total: u64, message: String,
        store: impl FnOnce(&dyn BlobStore, &Copying) -> Result<Vec<File>, String> + Send + 'static, window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editing = self.editing == Some(block) && self.coding.is_none();
        if editing && !self.editor.read(cx).selected_range().is_empty() {
            self.editor.update(cx, |editor, cx| editor.replace("", window, cx));
        }
        self.commit_text(window, cx);
        let anchor = editing.then(|| {
            let editor = self.editor.read(cx);
            Anchor {
                text: editor.value().to_string(),
                at: editor.cursor(),
            }
        });
        let label = label.into();
        let id = self.adding.iter().map(|adding| adding.id + 1).max().unwrap_or_default();
        let copying = Arc::new(Copying::default());
        let redraw = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SHOWN_AFTER).await;
            loop {
                let drawn = this.update(cx, |this, cx| {
                    this.adding.iter_mut().filter(|adding| adding.id == id).for_each(|adding| adding.shown = true);
                    cx.notify();
                });
                if drawn.is_err() {
                    return;
                }
                cx.background_executor().timer(REDRAWN).await;
            }
        });
        self.adding.push(Adding {
            id,
            block,
            label: label.clone(),
            total,
            copying: Arc::clone(&copying),
            shown: false,
            warned: false,
            _redraw: redraw,
        });
        let (session, blobs) = (self.workspace.session(), self.workspace.blob_store());
        let unconfirmed = Arc::clone(&blobs);
        let stored = cx.background_spawn(async move { store(blobs.as_ref(), &copying) });
        cx.spawn_in(window, async move |this, cx| {
            let stored = stored.await;
            let hashes: Vec<String> = stored.iter().flatten().map(|file| file.hash.clone()).collect();
            this.update_in(cx, |this, window, cx| {
                let Some(at) = this.adding.iter().position(|adding| adding.id == id) else { return };
                let Adding { label, copying, .. } = this.adding.remove(at);
                cx.notify();
                if copying.stopped() {
                    return this.inform(format!("Stopped adding {label}."));
                }
                match stored {
                    Err(error) => this.status = Some(error.into()),
                    Ok(_) if !session.belongs_to(&this.workspace) => {
                        this.status = Some(format!("{label} was not added, because another graph was opened.").into());
                    }
                    Ok(_) if this.workspace.read(|graph| graph.node(block).is_none()) => {
                        this.status = Some(format!("{label} was not added, because its block was deleted.").into());
                    }
                    Ok(files) => {
                        files.iter().for_each(|file| this.forget_contents(&file.hash, cx));
                        if this.place_added(block, anchor.as_ref(), files, window, cx) {
                            this.inform(message);
                        }
                    }
                }
            })
            .ok();
            // The Edit Comes First, So It Never Waits for the Disk to Take in a Large File.
            let confirmed = cx.background_spawn(async move { hashes.iter().try_for_each(|hash| unconfirmed.confirm(hash)) }).await;
            if let Err(error) = confirmed {
                this.update(cx, |this, cx| {
                    this.status = Some(format!("Cannot save {label} to the disk: {error}").into());
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }

    /// Puts stored `files` in `block`'s text at `anchor`, or at its end, and keeps the caret where the
    /// person is writing: after the files when it still stands where they went in. Returns whether they
    /// came in.
    fn place_added(
        &mut self, block: NodeId, anchor: Option<&Anchor>, files: Vec<File>, window: &mut Window, cx: &mut Context<Self>,
    ) -> bool {
        self.commit_text(window, cx);
        let content = |this: &Self| this.workspace.read(|graph| graph.node(block).map(|node| node.content.clone())).unwrap_or_default();
        let before = content(self);
        let at = anchor.map(|anchor| anchor.find(&before));
        let caret = (self.editing == Some(block) && self.coding.is_none()).then(|| self.editor.read(cx).cursor());
        let placed = self.workspace.place_stored(block, at, files);
        let Some(end) = self.report(placed) else { return false };
        let Some(end) = end else {
            self.collapse_open(block);
            return true;
        };
        if let Some(caret) = caret {
            let caret = match caret.cmp(&at.unwrap_or(before.len())) {
                std::cmp::Ordering::Less => caret,
                std::cmp::Ordering::Equal => end,
                std::cmp::Ordering::Greater => (caret + content(self).len()).saturating_sub(before.len()),
            };
            self.edit(block, Caret::At(caret), window, cx);
        }
        true
    }

    /// Reads the files through that the disk had not confirmed when the app last ended. One a power cut
    /// damaged leaves the store, so its card turns red.
    pub(crate) fn settle_files(&self, cx: &mut Context<Self>) {
        match self.workspace.blobs().unconfirmed() {
            Ok(hashes) if hashes.is_empty() => {}
            Ok(hashes) => self.settle(hashes, cx),
            Err(error) => tracing::warn!(%error, "cannot tell which files the disk has not confirmed"),
        }
    }

    /// Reads the files stored under `hashes` through on a worker, and shows those that are damaged as such.
    pub(crate) fn settle(&self, hashes: Vec<String>, cx: &mut Context<Self>) {
        let blobs = self.workspace.blob_store();
        let settled = cx.background_spawn(async move {
            let whole = |hash: &String| {
                blobs.settle(hash).unwrap_or_else(|error| {
                    tracing::warn!(%error, "cannot check a file");
                    true
                })
            };
            hashes.into_iter().filter(|hash| !whole(hash)).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let damaged = settled.await;
            this.update(cx, |this, cx| {
                damaged.iter().for_each(|hash| this.forget_contents(hash, cx));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Stops the files being added. The first attempt to leave while some are is refused with a warning;
    /// a second one goes ahead without them.
    pub(crate) fn leave_adding(&mut self) -> bool {
        let unwarned = self.adding.iter().find(|adding| !adding.warned).map(|adding| adding.label.clone());
        self.adding.iter_mut().for_each(|adding| adding.warned = true);
        if let Some(label) = unwarned {
            self.status = Some(format!("{label} is still being added. Wait for it, or try again to leave without it.").into());
            return false;
        }
        self.adding.iter().for_each(|adding| adding.copying.stop());
        true
    }

    /// The files on their way into `block`, each with how far it is and a way to stop it.
    pub(crate) fn render_adding(&self, block: NodeId, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let palette = self.palette;
        let shown = self.adding.iter().filter(|adding| adding.block == block && adding.shown);
        shown
            .map(|adding| {
                let id = adding.id;
                let done = adding.copying.done.load(Ordering::Relaxed);
                let share = (done as f64 / adding.total.max(1) as f64).min(1.) as f32;
                div()
                    .id(("adding", id))
                    .test_support()
                    .relative()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .max_w(ui(420.))
                    .gap_1p5()
                    .my_1()
                    .px_2()
                    .py_0p5()
                    .rounded(px(5.))
                    .border_1()
                    .border_color(palette.rule)
                    .bg(palette.plate)
                    .text_size(ui(13.))
                    .child(div().absolute().left_0().bottom_0().h(px(2.)).w(relative(share)).bg(palette.accent))
                    .child(icon("paperclip", palette.muted, 14.))
                    .child(div().flex_1().min_w_0().truncate().text_color(palette.muted).child(adding.label.clone()))
                    .child(div().flex_none().text_size(ui(11.)).text_color(palette.faint).child(progress_text(done, adding.total)))
                    .child(ToolButton::new(("stop-adding", id), "x").tooltip("Stop Adding").on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.adding.iter().filter(|adding| adding.id == id).for_each(|adding| adding.copying.stop());
                        cx.notify();
                    })))
                    .into_any_element()
            })
            .collect()
    }
}

/* === Public Functions === */

/// "312 MB of 700 MB".
pub(crate) fn progress_text(done: u64, total: u64) -> String {
    format!("{} of {}", size_text(done.min(total)), size_text(total))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    // Named One by One: a Glob Would Bring In `gpui_kit::test` in Place of the Standard `#[test]`.
    use super::{Anchor, Copying, Ordering};
    use crate::app::tests::{act, open};
    use crate::app::{Caret, Outliner};
    use gpui_kit::{AppContext as _, Entity, TestAppContext};
    use kastalia_domain::{EditBlock, File, NodeId, file_block};
    use kastalia_runtime::{BlobStore, Workspace};
    use std::path::PathBuf;

    /// Lets the worker of a test go on or fail.
    type Gate = std::sync::mpsc::Sender<()>;
    type Stored = Result<Vec<File>, String>;

    fn held(label: &str) -> (Gate, impl FnOnce(&dyn BlobStore, &Copying) -> Stored + Send + 'static) {
        let (gate, opened) = std::sync::mpsc::channel();
        let name = label.to_owned();
        let store = move |blobs: &dyn BlobStore, copying: &Copying| {
            // Nothing in the Test Waits for the Disk, So the Worker Runs Once the Test Lets It.
            opened.recv().map_err(|_| "stopped".to_owned())?;
            copying.done.store(3, Ordering::Relaxed);
            kastalia_runtime::store_bytes(blobs, &name, b"abc").map(|file| vec![file]).map_err(|error| error.to_string())
        };
        (gate, store)
    }

    fn first_block(outliner: &Entity<Outliner>, cx: &mut TestAppContext) -> NodeId {
        outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        })
    }

    #[test]
    fn a_place_in_text_follows_what_is_typed_around_it() {
        let find = |text: &str, at: usize, now: &str| Anchor { text: text.into(), at }.find(now);
        assert_eq!(find("one two", 4, "one two"), 4);
        assert_eq!(find("one two", 4, "zero one two"), 9, "typed before it");
        assert_eq!(find("one two", 4, "one two three"), 4, "typed after it");
        assert_eq!(find("one", 3, "one more"), 3, "typed on from it");
        assert_eq!(find("one two six", 5, "one six"), 4, "the text around it went");
        assert_eq!(find("aa", 1, "aaa"), 1);
        assert_eq!(find("é à", 2, "ü à"), 2, "letters stay whole");
        assert_eq!(find("gone", 2, ""), 0);
    }

    #[gpui_kit::test]
    fn typing_goes_on_while_a_file_comes_in(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let block = first_block(&outliner, cx);
        outliner.update(cx, |this, _| this.workspace.apply(EditBlock { block, content: "ab".into() }).unwrap());
        let (gate, store) = held("plan.pdf");
        cx.update_window(window.into(), |_, window, cx| {
            outliner.update(cx, |this, cx| {
                this.edit(block, Caret::At(1), window, cx);
                this.add_with(block, "plan.pdf", 3, "Added 1 file.".into(), store, window, cx);
                assert_eq!(this.adding.len(), 1);
                // The Window Is Free: What Is Typed Now Lands Before the File Does.
                this.editor.update(cx, |editor, cx| editor.replace("typed", window, cx));
            });
        })
        .unwrap();
        gate.send(()).unwrap();
        cx.run_until_parked();
        outliner.read_with(cx, |this, cx| {
            assert!(this.adding.is_empty());
            assert_eq!(this.notice.as_deref(), Some("Added 1 file."));
            let text = this.editor.read(cx).value().to_string();
            assert_eq!(this.workspace.read(|graph| graph.node(block).unwrap().content.clone()), text);
            let (range, _) = file_block::spans(&text).remove(0);
            assert_eq!(text[..range.start].trim_end(), "a", "it stands where the caret was: {text}");
            assert_eq!(text[range.end..].trim_start(), "typedb", "{text}");
            assert_eq!(&text[this.editor.read(cx).cursor()..], "b", "and the caret stays where the person types");
        });
    }

    #[gpui_kit::test]
    fn files_that_were_stopped_or_lost_their_block_change_nothing(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let block = first_block(&outliner, cx);
        let start = |outliner: &Entity<Outliner>, cx: &mut TestAppContext| {
            let (gate, store) = held("film.mp4");
            cx.update_window(window.into(), |_, window, cx| {
                outliner.update(cx, |this, cx| this.add_with(block, "film.mp4", 3, "Added.".into(), store, window, cx));
            })
            .unwrap();
            gate
        };
        let gate = start(&outliner, cx);
        outliner.update(cx, |this, _| {
            assert!(!this.leave_adding(), "leaving warns first");
            assert!(this.status.as_deref().unwrap().starts_with("film.mp4 is still being added."));
            assert!(this.leave_adding(), "then goes ahead");
        });
        gate.send(()).unwrap();
        cx.run_until_parked();
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.notice.as_deref(), Some("Stopped adding film.mp4."));
            assert!(this.workspace.read(|graph| graph.node(block).unwrap().content.is_empty()));
        });
        let gate = start(&outliner, cx);
        outliner.update(cx, |this, _| this.workspace.apply(kastalia_domain::DeleteBlock { block }).unwrap());
        gate.send(()).unwrap();
        cx.run_until_parked();
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.status.as_deref(), Some("film.mp4 was not added, because its block was deleted."));
            assert!(this.adding.is_empty());
        });
    }

    #[gpui_kit::test]
    fn a_damaged_file_shows_red_until_it_is_added_again(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("plan.txt");
        std::fs::write(&path, b"abc").unwrap();
        let (window, outliner) = open(cx);
        outliner.update(cx, |this, _| this.workspace = Workspace::open(folder.path().join("notes.db")).unwrap());
        let block = first_block(&outliner, cx);
        let add = |cx: &mut TestAppContext| {
            act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| this.add_paths(block, vec![path.clone()], "Added 1 file.".into(), window, cx));
            });
            cx.run_until_parked();
            outliner.read_with(cx, |this, _| this.workspace.read(|graph| file_block::files(graph.node(block).unwrap()).remove(0)))
        };
        let file = add(cx);
        outliner.update(cx, |this, _| {
            let blobs = this.workspace.blobs();
            assert!(blobs.unconfirmed().unwrap().is_empty(), "the disk confirmed it");
            assert!(!this.file_missing(&file));
            // As If the Power Went Before the Disk Had It.
            blobs.remove(&file.hash).unwrap();
            blobs.purge(std::time::Duration::ZERO).unwrap();
            blobs.put_unconfirmed(&mut b"abc".as_slice()).unwrap();
            std::fs::write(blobs.local_path(&file.hash).unwrap(), b"").unwrap();
        });
        outliner.update(cx, |this, cx| this.settle_files(cx));
        cx.run_until_parked();
        outliner.read_with(cx, |this, _| assert!(this.file_missing(&file)));
        add(cx);
        outliner.read_with(cx, |this, _| {
            assert!(!this.file_missing(&file));
            assert_eq!(this.workspace.blobs().get(&file.hash).unwrap(), b"abc");
        });
    }

    #[gpui_kit::test]
    fn a_folder_or_a_missing_file_is_reported(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let block = first_block(&outliner, cx);
        let gone = PathBuf::from("/nowhere/gone.txt");
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| this.add_paths(block, vec![gone], "Added 1 file.".into(), window, cx));
        });
        outliner.read_with(cx, |this, _| assert!(this.status.as_deref().unwrap().starts_with("Cannot add gone.txt: ")));
    }
}
