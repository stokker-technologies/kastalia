/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Opening another graph while the window stays in use: the graph is read on a worker, the window
// changes over once it is ready, and the graph left behind is closed on a worker too.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, Route};
use crate::derived::Derived;
use kastalia_registry::Graph;
use kastalia_runtime::Workspace;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The graphs a worker has in hand, which nothing else opens, renames or removes meanwhile.
#[derive(Default)]
pub(crate) struct Busy(Vec<(String, Doing)>);

/* === Enums === */

/// What a worker is doing to a graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Doing {
    Opening,
    Closing,
    Deleting,
}

/* === Traits === */

/* === Implementations === */

impl Busy {
    pub(crate) fn begin(&mut self, name: &str, doing: Doing) {
        self.0.push((name.to_owned(), doing));
    }

    pub(crate) fn end(&mut self, name: &str, doing: Doing) {
        self.0.retain(|held| (held.0.as_str(), held.1) != (name, doing));
    }

    /// Why the graph `name` cannot be touched now, as a sentence.
    fn reason(&self, name: &str) -> Option<String> {
        let (name, doing) = self.0.iter().find(|held| held.0.eq_ignore_ascii_case(name))?;
        let doing = match doing {
            Doing::Opening => "opened",
            Doing::Closing => "closed",
            Doing::Deleting => "deleted",
        };
        Some(format!("{name} is being {doing}."))
    }

    fn opening(&self) -> Option<&str> {
        self.0.iter().find(|held| held.1 == Doing::Opening).map(|held| held.0.as_str())
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Outliner {
    /// Whether a worker has the graph `name` in hand, which the status line then says.
    pub(crate) fn refuse_busy(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        let Some(reason) = self.busy.reason(name) else { return false };
        self.status = Some(reason.into());
        cx.notify();
        true
    }

    /// Opens the registered graph named `name`, or registers a new one in its own folder.
    pub(crate) fn switch_graph(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.switch_then(name, window, cx, |_, _, _, _| {});
    }

    /// Opens the graph `name` like [`Self::switch_graph`], then calls `then` with whether it is open.
    /// The graph left behind is closed by then, so its files can go. The window stays in use, on the
    /// open graph, until the other one is ready.
    pub(crate) fn switch_then(
        &mut self, name: &str, window: &mut Window, cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(graph) = self.graph_to_open(name, cx) else { return then(self, false, window, cx) };
        // The Open Graph Is Already Ours; Opening It Again Would Meet Its Own Writer Lock.
        if self.workspace.path() == Some(graph.path.as_path()) {
            self.navigate(Route::Journals, window, cx);
            return then(self, true, window, cx);
        }
        let name = graph.name.clone();
        let told: SharedString = format!("Opening {name}…").into();
        self.busy.begin(&name, Doing::Opening);
        self.inform(told.clone());
        cx.notify();
        let opening = cx.background_spawn(async move { open(graph) });
        cx.spawn_in(window, async move |this, cx| {
            let opened = opening.await;
            // The Text Being Typed Reaches the Disk First, So Leaving Has Nothing to Wait For.
            let settling = this.update_in(cx, |this, window, cx| {
                this.commit_text(window, cx);
                this.workspace.settling()
            });
            if let Ok(settling) = settling {
                settling.wait().await;
            }
            let left = this.update_in(cx, |this, window, cx| {
                this.busy.end(&name, Doing::Opening);
                this.status = None;
                if this.notice.as_ref() == Some(&told) {
                    this.notice = None;
                }
                cx.notify();
                let workspace = opened.map_err(|error| this.status = Some(error.into())).ok()?;
                if !this.ready_to_leave(window, cx) {
                    return Some((false, name.clone(), workspace));
                }
                let left = this.graph_name.clone();
                Some((true, left, this.enter(&name, workspace, window, cx)))
            });
            let Ok(left) = left else { return };
            let mut entered = false;
            if let Some((opened, left, workspace)) = left {
                entered = opened;
                this.update(cx, |this, _| this.busy.begin(&left, Doing::Closing)).ok();
                cx.background_spawn(async move { close(workspace) }).await;
                this.update(cx, |this, _| this.busy.end(&left, Doing::Closing)).ok();
            }
            this.update_in(cx, |this, window, cx| then(this, entered, window, cx)).ok();
        })
        .detach();
    }

    /// The graph `name` from the registry, registered in its own folder when it is new; `None`, with
    /// the reason in the status line, when it cannot be opened now.
    fn graph_to_open(&mut self, name: &str, cx: &mut Context<Self>) -> Option<Graph> {
        if self.refuse_busy(name, cx) {
            return None;
        }
        if let Some(opening) = self.busy.opening() {
            self.status = Some(format!("{opening} is being opened. Try again in a moment.").into());
            cx.notify();
            return None;
        }
        let registered = match self.registry.get(name) {
            Some(graph) => Ok(graph.clone()),
            None => self.registry.create_in(name, &self.library()).cloned(),
        };
        match registered {
            Ok(graph) => {
                self.save_registry();
                Some(graph)
            }
            Err(error) => {
                self.status = Some(format!("Cannot add the graph {name}: {error}").into());
                cx.notify();
                None
            }
        }
    }

    /// Changes the window over to `workspace`, the graph `name`, and returns the graph left behind.
    fn enter(&mut self, name: &str, workspace: Workspace, window: &mut Window, cx: &mut Context<Self>) -> Workspace {
        // The Service and the Sync Run Calls on the Open Workspace, So They Stop Before the Graph Changes.
        self.service = None;
        self.peers.stop();
        self.media.update(cx, |player, cx| player.close(cx));
        // The Viewer's PDF and Highlights Belong to the Previous Graph.
        self.reading = Default::default();
        let previous = std::mem::replace(&mut self.workspace, workspace);
        // The Name Comes First: the Service Reads the Graph's Agent Approvals by It.
        self.graph_name = name.to_owned();
        self.settings.graph = Some(name.to_owned());
        self.save_settings();
        self.follow_typst_folders(cx);
        self.serve(window, cx);
        self.connect_peers(window, cx);
        self.settle_files(cx);
        self.right.clear();
        self.derived = Derived::default();
        self.graph_board.refit();
        self.stop_editing();
        self.adopt_all_tags();
        self.prune_journals();
        // Pages of the Previous Graph Mean Nothing Here.
        self.back.clear();
        self.forward.clear();
        self.show(Route::Journals, window, cx);
        previous
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// Opens `graph` with today's journal in it.
fn open(graph: Graph) -> Result<Workspace, String> {
    let mut workspace = crate::open(graph.path, Some(&graph.remotes)).map_err(|error| error.to_string())?;
    if let Err(error) = workspace.today() {
        tracing::warn!(%error, "cannot open today's journal");
    }
    Ok(workspace)
}

fn close(workspace: Workspace) {
    if let Err(error) = workspace.close() {
        tracing::warn!(%error, "closing a graph");
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    // Named One by One: a Glob Would Bring In `gpui_kit::test` in Place of the Standard `#[test]`.
    use crate::app::tests::{act, open};
    use gpui_kit::TestAppContext;
    use std::cell::Cell;
    use std::rc::Rc;

    #[gpui_kit::test]
    fn the_open_graph_stays_in_use_until_the_other_is_ready(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let data = tempfile::tempdir().unwrap();
        outliner.update(cx, |this, _| this.data_dir = data.path().to_owned());
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.switch_graph("Home", window, cx)));
        let home = data.path().join("graphs").join("Home").join("graph.db");
        let entered = Rc::new(Cell::new(None));
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                let (seen, path) = (entered.clone(), home.clone());
                this.switch_then("Work", window, cx, move |this, opened, _, _| {
                    assert_eq!((opened, this.graph_name.as_str()), (true, "Work"));
                    // Its Writer Lock Is Free, So Its Files Can Be Moved or Deleted.
                    seen.set(Some(kastalia_runtime::Workspace::open(&path).is_ok()));
                });
                assert_eq!(this.graph_name, "Home", "opening waits for no one");
                this.workspace.today().unwrap();
                this.switch_graph("Third", window, cx);
                assert_eq!(this.status.as_deref(), Some("Work is being opened. Try again in a moment."));
                assert!(!this.rename_graph("Work", "Job", cx), "a graph on its way in keeps its folder");
            })
        });
        assert_eq!(entered.get(), Some(true), "the graph left behind is closed before what follows runs");
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.graph_name, "Work");
            assert!(this.busy.is_empty() && this.notice.is_none());
        });
    }

    #[gpui_kit::test]
    fn a_graph_that_cannot_be_opened_leaves_the_open_one(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let data = tempfile::tempdir().unwrap();
        outliner.update(cx, |this, _| this.data_dir = data.path().to_owned());
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.switch_graph("Home", window, cx)));
        let broken = data.path().join("graphs").join("Broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join("graph.db"), "not a database, only text that is long enough to be read as one").unwrap();
        outliner.update(cx, |this, _| {
            this.registry.add("Broken", &broken.join("graph.db")).unwrap();
        });
        let opened = Rc::new(Cell::new(None));
        act(window, cx, |window, cx| {
            let seen = opened.clone();
            outliner.update(cx, |this, cx| this.switch_then("Broken", window, cx, move |_, opened, _, _| seen.set(Some(opened))));
        });
        assert_eq!(opened.get(), Some(false));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.graph_name, "Home");
            assert!(this.status.is_some() && this.busy.is_empty());
        });
    }
}
