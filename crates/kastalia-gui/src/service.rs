/* ***
 *
 * kastalia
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
use std::time::Instant;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, WindowExt as _};
use gpui_kit::*;

// Local Imports
use crate::agents::{Admit, Agents, FLASH, Identity, PRESENCE};
use crate::app::Outliner;
use crate::components::{h_stack, v_stack};
use crate::theme::{SLAB, ui};
use kastalia_engine::{Access, DEFAULT_PRINCIPAL, Graph, Host, Job, Server, ServerOptions};

/* === Constants === */

/// Set to any value to keep the app from serving its graph.
const DISABLE: &str = "KASTALIA_NO_SERVICE";

/* === Structs === */

/// The running service for the open graph; dropping it stops the server and its queue.
pub(crate) struct Hosted {
    _server: Server,
    _jobs: Task<()>,
}

/* === Implementations === */

impl Outliner {
    /// Serves the open graph, replacing the service for a previous one. A graph in memory, or a
    /// failure to listen, leaves the app without a service and says why in the log.
    pub(crate) fn serve(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.service = None;
        let approved = self.settings.agents.get(&self.graph_name).cloned().unwrap_or_default();
        self.agents = Agents::new(approved);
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
        let task = cx.spawn_in(window, async move |this, cx| {
            while let Some(job) = jobs.next().await {
                let ran = this.update_in(cx, |this, window, cx| this.admit(job, window, cx));
                if ran.is_err() {
                    break;
                }
            }
        });
        self.service = Some(Hosted { _server: server, _jobs: task });
    }

    /// Runs a call, or holds a write from an agent the person has not allowed and asks them.
    fn admit(&mut self, job: Job, window: &mut Window, cx: &mut Context<Self>) {
        if job.access() == Access::Read {
            return self.run_job(job, cx);
        }
        match self.agents.admit(job.principal()) {
            Admit::Run => self.run_job(job, cx),
            Admit::Decline => job.decline(),
            Admit::Ask { open_dialog } => {
                let principal = job.principal().to_owned();
                self.agents.hold(job);
                if open_dialog {
                    self.ask_approval(principal, window, cx);
                }
            }
        }
    }

    fn run_job(&mut self, job: Job, cx: &mut Context<Self>) {
        let writes = job.access() == Access::Write;
        let before = self.workspace.revision();
        let seen = match writes {
            true => Graph::borrowed(&mut self.workspace, DEFAULT_PRINCIPAL).last_change().ok(),
            false => None,
        };
        job.run(&mut Graph::borrowed(&mut self.workspace, DEFAULT_PRINCIPAL));
        if self.workspace.revision() == before {
            return;
        }
        if let Some(seen) = seen {
            self.record_agent_changes(seen, cx);
        }
        self.after_outside_edit();
        cx.notify();
    }

    /// Notes what an agent's call changed, so its cursor and flashes show, and draws again once
    /// they have faded.
    fn record_agent_changes(&mut self, seen: i64, cx: &mut Context<Self>) {
        let Ok(changes) = Graph::borrowed(&mut self.workspace, DEFAULT_PRINCIPAL).changes_since(seen) else { return };
        let workspace = &self.workspace;
        let describe = |node| {
            workspace.read(|graph| {
                let found = graph.node(node)?;
                let text = if found.title.is_empty() { found.content.clone() } else { found.title.clone() };
                Some((graph.page_of(node), text))
            })
        };
        let first = self.agents.is_empty();
        self.agents.record(&changes, describe, Instant::now());
        if first && !self.agents.is_empty() && !(self.settings.right_sidebar && self.settings.panel == crate::settings::Panel::AgentEdits) {
            self.notice = Some("An agent is editing this graph. View > Panels > Agent Edits shows its changes.".into());
        }
        for delay in [FLASH, PRESENCE] {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            })
            .detach();
        }
    }

    /// Asks whether `principal` may edit this graph; its writes wait until the person answers.
    fn ask_approval(&mut self, principal: String, window: &mut Window, cx: &mut Context<Self>) {
        self.agents.asking = Some(principal.clone());
        let identity = Identity::of(&principal);
        let graph = self.graph_name.clone();
        let palette = self.palette;
        let outliner = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let answer = |allow: bool| {
                let (outliner, principal) = (outliner.clone(), principal.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    outliner.update(cx, |this, cx| this.answer_approval(&principal, allow, window, cx)).ok();
                    window.close_dialog(cx);
                }
            };
            let on_close = {
                let (outliner, principal) = (outliner.clone(), principal.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    // Closing Without an Answer Declines for Now, So No Call Waits Forever.
                    outliner
                        .update(cx, |this, cx| {
                            if this.agents.asking.as_deref() == Some(principal.as_str()) {
                                this.answer_approval(&principal, false, window, cx);
                            }
                        })
                        .ok();
                }
            };
            dialog
                .title(div().font_family(SLAB).text_size(ui(20.)).font_weight(FontWeight::SEMIBOLD).child("Allow Agent Edits?"))
                .w(px(440.))
                .overlay(true)
                .overlay_closable(true)
                .keyboard(true)
                .on_close(on_close)
                .child(
                    v_stack()
                        .gap_3()
                        .text_size(ui(14.))
                        .child(
                            h_stack()
                                .gap_2()
                                .child(crate::page::agent_badge(&identity))
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(identity.name.clone()))
                                .child(div().text_color(palette.muted).text_size(ui(12.)).child(identity.principal.clone())),
                        )
                        .child(div().child(format!(
                            "{} wants to change the graph \"{graph}\". Its edits show here as it makes them, and you can undo them from the Agent Edits panel.",
                            identity.name
                        )))
                        .child(div().text_color(palette.muted).text_size(ui(13.)).child("Your answer is remembered for this graph.")),
                )
                .footer(
                    h_stack()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(Button::new("agent-deny").label("Don't Allow").small().outline().on_click(answer(false)))
                        .child(Button::new("agent-allow").label("Allow").small().primary().on_click(answer(true))),
                )
        });
    }

    /// Runs or declines the held calls of `principal`, remembers an approval, and asks about the
    /// next waiting agent.
    pub(crate) fn answer_approval(&mut self, principal: &str, allow: bool, window: &mut Window, cx: &mut Context<Self>) {
        match allow {
            true => {
                for job in self.agents.allow(principal) {
                    self.run_job(job, cx);
                }
                self.remember_approvals();
            }
            false => self.agents.decline(principal),
        }
        if let Some(next) = self.agents.next_waiting() {
            // The Dialog Closes After This Handler; Ask Again Once It Has.
            cx.spawn_in(window, async move |this, cx| {
                this.update_in(cx, |this, window, cx| this.ask_approval(next, window, cx)).ok();
            })
            .detach();
        }
        cx.notify();
    }

    /// Forgets that `principal` may edit this graph.
    pub(crate) fn revoke_agent(&mut self, principal: &str, cx: &mut Context<Self>) {
        self.agents.revoke(principal);
        self.remember_approvals();
        cx.notify();
    }

    fn remember_approvals(&mut self) {
        let approved = self.agents.approved().clone();
        match approved.is_empty() {
            true => self.settings.agents.remove(&self.graph_name),
            false => self.settings.agents.insert(self.graph_name.clone(), approved),
        };
        self.save_settings();
    }

    /// Takes back `principal`'s latest edit, as the person asked from the Agent Edits panel.
    pub(crate) fn undo_agent(&mut self, principal: &str, cx: &mut Context<Self>) {
        let seen = Graph::borrowed(&mut self.workspace, DEFAULT_PRINCIPAL).last_change().ok();
        match self.workspace.undo_as(principal) {
            Ok(true) => {
                if let Some(seen) = seen {
                    self.record_agent_changes(seen, cx);
                }
                self.after_outside_edit();
                self.notice = Some(format!("Undid {}'s last edit.", Identity::of(principal).name).into());
            }
            Ok(false) => self.notice = Some(format!("{} has nothing left to undo.", Identity::of(principal).name).into()),
            Err(error) => self.status = Some(error.to_string().into()),
        }
        cx.notify();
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
