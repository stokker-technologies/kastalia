/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Serves the open graph to SDKs and agents. The engine's gRPC server runs on its own thread and
// queues each call; the calls run here, on the app's thread, against the open workspace, so an SDK
// edit is an ordinary edit: checked, logged under the caller's principal, undoable by that caller
// alone, and on screen in the next frame.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::{Context, Task};

// Local Imports
use crate::app::Outliner;
use syllogos_engine::{DEFAULT_PRINCIPAL, Graph, Host, Server, ServerOptions};

/* === Constants === */

/// Set to any value to keep the app from serving its graph.
const DISABLE: &str = "SYLLOGOS_NO_SERVICE";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The running service for the open graph; dropping it stops the server and its queue.
pub(crate) struct Hosted {
    _server: Server,
    _jobs: Task<()>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    /// Serves the open graph, replacing the service for a previous one. A graph in memory, or a
    /// failure to listen, leaves the app without a service and says why in the log.
    pub(crate) fn serve(&mut self, cx: &mut Context<Self>) {
        self.service = None;
        // GPUI's Test Scheduler Refuses Wakes From the Server's Threads, So Tests Run Unserved.
        if cfg!(test) || std::env::var_os(DISABLE).is_some() {
            return;
        }
        let Some(database) = self.workspace.path().map(std::path::Path::to_path_buf) else { return };
        let (host, mut jobs) = Host::channel();
        let server = match Server::start(host, Some(&database), ServerOptions::default()) {
            Ok(server) => server,
            Err(error) => {
                tracing::warn!(%error, "cannot serve the graph to agents");
                return;
            }
        };
        let task = cx.spawn(async move |this, cx| {
            while let Some(job) = jobs.next().await {
                let ran = this.update(cx, |this, cx| {
                    let before = this.workspace.revision();
                    job(&mut Graph::borrowed(&mut this.workspace, DEFAULT_PRINCIPAL));
                    if this.workspace.revision() != before {
                        this.after_outside_edit();
                        cx.notify();
                    }
                });
                if ran.is_err() {
                    break;
                }
            }
        });
        self.service = Some(Hosted { _server: server, _jobs: task });
    }

    /// Drops view state an edit from outside may have made stale.
    fn after_outside_edit(&mut self) {
        self.layout = None;
        if let Some(block) = self.editing
            && self.workspace.read(|graph| graph.node(block).is_none())
        {
            self.editing = None;
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
