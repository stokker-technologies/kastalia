/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Serves the open graph to SDKs and agents. The app embeds the same kastalia-server a deployment
// runs, on a Tokio runtime of its own and a loopback port, and attaches the open graph to it. Each
// call is queued here and runs on the app's thread against the open workspace, so an SDK edit is an
// ordinary edit: checked, logged under the caller's principal, undoable by that caller alone, and
// on screen in the next frame.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, WindowExt as _};
use gpui_kit::*;

// Local Imports
use crate::agents::{Admit, Agents, FLASH, Identity, PRESENCE};
use crate::app::{Outliner, Route};
use crate::components::{h_stack, v_stack};
use crate::importing::{SLICE, pause};
use crate::theme::{serif_family, ui};
use kastalia_engine::export::Exporter;
use kastalia_engine::sync::Identity as Account;
use kastalia_engine::{Access, DEFAULT_PRINCIPAL, Graph, Host, Job, Jobs};
use kastalia_server::plans::Plans;
use kastalia_server::{Attached, Config, Keys, LOCAL_OWNER, OWN_DEVICE, Server};

/* === Constants === */

/// Set to any value to keep the app from serving its graph.
const DISABLE: &str = "KASTALIA_NO_SERVICE";

/// The loopback port the app's server tries first, so the MCP address agents are given stays the
/// same between runs. When another program holds it, the system picks a free port instead.
const PREFERRED_PORT: u16 = 47_630;

/// How long a device signed in to this device's server may go unused before its token stops working.
const DEVICE_IDLE: Duration = Duration::from_secs(90 * 24 * 60 * 60);

/// The keys that sign who may open the graphs shared from this device, in the data folder beside the
/// tunnel's key, so people keep trusting them after a restart.
const OWNER_KEY: &str = "owner.key";

/// The folder in the data folder with what the app's server keeps of the graphs shared from here: their
/// sealed changes and files, as any server has them.
const SHARED: &str = "shared";

/// The app's one server, started on first use and kept for the life of the process.
static EMBEDDED: OnceLock<Result<Embedded, String>> = OnceLock::new();

/// The app's one Tokio runtime, for its server and for every network call it makes.
static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

/// How the status starts while edits could not be written.
pub(crate) const NOT_SAVED: &str = "Not saved";

/* === Structs === */

/// Every open workspace owns a queue. Only the embedded server attachment is optional.
pub(crate) struct Hosted {
    pub(crate) host: Host,
    pub(crate) attached: Option<Attached>,
    _jobs: Task<()>,
    _saves: Option<Task<()>>,
}

/// The server the app embeds and the loopback address it listens on.
pub(crate) struct Embedded {
    pub(crate) server: Server,
    pub(crate) url: String,

    /// What the app's own calls to the server carry, as a device token does on any other server.
    pub(crate) token: String,

    /// The keys of the person whose device this is, and what the server has them called.
    pub(crate) owner: Arc<Account>,
    called: Mutex<Option<String>>,
}

/* === Implementations === */

impl Embedded {
    /// Makes the person whose device this is, called `name`, the owner of what the app shares.
    pub(crate) fn sign_in_owner(&self, name: &str) -> Result<(), String> {
        let mut called = self.called.lock().map_err(|_| "the app's server stopped")?;
        if called.as_deref() == Some(name) {
            return Ok(());
        }
        let keys = Keys {
            account: self.owner.account.public().to_bytes(),
            phrase: None,
            profile: self.owner.sealed_profile(name).map_err(|error| error.to_string())?,
        };
        self.server.set_owner_keys(&keys).map_err(|error| error.to_string())?;
        *called = Some(name.to_owned());
        Ok(())
    }
}

impl Drop for Hosted {
    fn drop(&mut self) {
        // GPUI may destroy the jobs future after the next workspace has opened.
        self.host.cancel();
    }
}

impl Outliner {
    /// Replace the queue on every graph switch, including in-memory and offline workspaces.
    pub(crate) fn serve(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.service = None;
        let approved = self.settings.agents.get(&self.graph_name).cloned().unwrap_or_default();
        self.agents = Agents::new(approved);
        let (host, jobs) = Host::channel();
        let host = host.exporting(Exporter::sharing(self.config_dir.as_deref(), self.diagrams.service(), self.snippets.service()));
        let attached = self.attach_service(&host);
        self.start_plugins(&host, window, cx);
        let task = cx.spawn_in(window, async move |this, cx| pump(&this, jobs, cx, Self::admit).await);
        let saves = self.workspace.saves().map(|mut saves| {
            cx.spawn(async move |this, cx| {
                while saves.changed().await.is_ok() {
                    if this.update(cx, |this, cx| this.after_save(cx)).is_err() {
                        break;
                    }
                }
            })
        });
        self.service = Some(Hosted {
            host,
            attached,
            _jobs: task,
            _saves: saves,
        });
    }

    /// Shows what only the database knows, once the background writer has tried to store the latest
    /// edits: whether it could, what an outside edit changed, and the answers of queries.
    fn after_save(&mut self, cx: &mut Context<Self>) {
        if !self.workspace.is_settled() {
            return;
        }
        self.workspace.collect_saved();
        let warned = self.status.as_ref().is_some_and(|status| status.starts_with(NOT_SAVED));
        if let Some(problem) = self.workspace.save_problem() {
            if !warned {
                self.status = Some(format!("{NOT_SAVED}: {problem}. Recent edits are kept in memory, and Kastalia keeps trying.").into());
                cx.notify();
            }
            return;
        }
        self.unsaved_warned = false;
        if warned {
            self.status = None;
        }
        if let Some(service) = &self.service {
            service.host.changed();
        }
        let recorded = self.record_outside_changes(cx);
        if warned || recorded || self.queries.any() || !matches!(self.route, Route::Page(_) | Route::Block(_) | Route::Journals) {
            cx.notify();
        }
    }

    fn attach_service(&self, host: &Host) -> Option<Attached> {
        // GPUI's Test Scheduler Refuses Wakes From the Server's Threads, So Tests Run Unserved.
        if cfg!(test) || !crate::policy::get().pairing() || std::env::var_os(DISABLE).is_some() {
            return None;
        }
        let database = self.workspace.path()?;
        let embedded = match embedded(&self.data_dir) {
            Ok(embedded) => embedded,
            Err(error) => {
                tracing::warn!(%error, "cannot start the app's server; agents cannot reach the graph");
                return None;
            }
        };
        let mut attached = match embedded.server.attach(host.clone(), Some(database), &embedded.url, None, true) {
            Ok(attached) => attached,
            Err(error) => {
                tracing::warn!(%error, "cannot serve the graph to agents");
                return None;
            }
        };
        // Agents Paired Over MCP Reach Whichever Graph the App Has Open.
        embedded.server.offer_to_agents(&mut attached);
        Some(attached)
    }

    /// Runs a call, or holds a write from an agent the person has not allowed and asks them.
    fn admit(&mut self, job: Job, window: &mut Window, cx: &mut Context<Self>) {
        if job.is_plugin() || job.access() == Access::Read {
            return self.run_job(job, cx);
        }
        if !crate::policy::get().pairing() {
            return job.decline();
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
        self.run_outside(job, DEFAULT_PRINCIPAL, cx);
    }

    /// Runs a job from outside the window, an agent's call or a sync step, on the open workspace,
    /// and shows what it changed.
    pub(crate) fn run_outside(&mut self, job: Job, principal: &str, cx: &mut Context<Self>) {
        let writes = job.access() == Access::Write;
        let before = self.workspace.revision();
        if writes && self.agents.unread.is_none() {
            self.agents.unread = Graph::borrowed(&mut self.workspace, principal).last_change().ok();
        }
        job.run(&mut Graph::borrowed(&mut self.workspace, principal));
        if self.workspace.revision() == before {
            if self.workspace.is_settled() {
                self.agents.unread = None;
            }
            return;
        }
        self.record_outside_changes(cx);
        self.after_outside_edit();
        self.typst_changed_outside(cx);
        cx.notify();
    }

    /// Notes what an outside edit changed, so its author's cursor and flashes show, and draws again
    /// once they have faded: one scheduled redraw at a time, however many edits arrive. Edits still on
    /// their way to the disk are noted once they are there. Returns whether there were any.
    fn record_outside_changes(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.workspace.is_settled() {
            return false;
        }
        let Some(seen) = self.agents.unread.take() else { return false };
        let Ok(changes) = Graph::borrowed(&mut self.workspace, DEFAULT_PRINCIPAL).changes_since(seen) else { return false };
        let workspace = &self.workspace;
        let describe = |node| {
            workspace.read(|graph| {
                let found = graph.node(node)?;
                let text = if found.kind == kastalia_domain::Kind::Page { graph.page_title(node) } else { found.content.clone() };
                Some((graph.page_of(node), text))
            })
        };
        let first = self.agents.is_empty();
        self.agents.record(&changes, describe, Instant::now());
        let agent = changes.iter().any(|change| change.actor.starts_with("agent:"));
        if first && agent && !(self.settings.right_sidebar && self.settings.panel == crate::settings::Panel::AgentEdits) {
            self.notice = Some("An agent is editing this graph. View > Panels > Agent Edits shows its changes.".into());
        }
        self.outside_redraw = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FLASH).await;
            this.update(cx, |_, cx| cx.notify()).ok();
            cx.background_executor().timer(PRESENCE.saturating_sub(FLASH)).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        }));
        !changes.is_empty()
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
                .title(div().font_family(serif_family()).text_size(ui(20.)).font_weight(FontWeight::SEMIBOLD).child("Allow Agent Edits?"))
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
        match allow && crate::policy::get().pairing() {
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

    /// Pairs `principal` with the app's server and keeps its new token to show, replacing the
    /// token it had.
    pub(crate) fn pair_agent(&mut self, principal: &str, cx: &mut Context<Self>) {
        if !crate::policy::get().pairing() {
            self.status = Some("Your organization has disabled agent pairing.".into());
            return cx.notify();
        }
        let paired =
            embedded(&self.data_dir).and_then(|embedded| embedded.server.pair_agent(principal, false).map_err(|error| error.to_string()));
        match paired {
            Ok(token) => self.agent_token = Some((principal.to_owned(), token)),
            Err(error) => self.status = Some(format!("Cannot pair the agent: {error}").into()),
        }
        cx.notify();
    }

    /// Unpairs `principal`: its token stops working at once.
    pub(crate) fn unpair_agent(&mut self, principal: &str, cx: &mut Context<Self>) {
        let unpaired =
            embedded(&self.data_dir).and_then(|embedded| embedded.server.unpair_agent(principal).map_err(|error| error.to_string()));
        if let Err(error) = unpaired {
            self.status = Some(format!("Cannot unpair the agent: {error}").into());
        }
        if self.agent_token.as_ref().is_some_and(|(paired, _)| paired == principal) {
            self.agent_token = None;
        }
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
        if self.agents.unread.is_none() {
            self.agents.unread = Graph::borrowed(&mut self.workspace, DEFAULT_PRINCIPAL).last_change().ok();
        }
        match self.workspace.undo_as(principal) {
            Ok(true) => {
                self.record_outside_changes(cx);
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
        if let Some(block) = self.editing
            && self.workspace.read(|graph| graph.node(block).is_none())
        {
            self.stop_editing();
        }
    }
}

/* === Public Functions === */

/// Runs the calls in a graph's queue on the window's thread, each with `run`. However many wait, the
/// window answers input and draws once they have held it for a [`SLICE`].
pub(crate) async fn pump(
    outliner: &WeakEntity<Outliner>, mut jobs: Jobs, cx: &mut AsyncWindowContext,
    run: impl Fn(&mut Outliner, Job, &mut Window, &mut Context<Outliner>),
) {
    let mut held = Duration::ZERO;
    while let Some(job) = jobs.next().await {
        if settled(outliner, cx).await.is_none() {
            return;
        }
        let started = Instant::now();
        if outliner.update_in(cx, |this, window, cx| run(this, job, window, cx)).is_err() {
            return;
        }
        held += started.elapsed();
        if held >= SLICE {
            pause(cx).await;
            held = Duration::ZERO;
        }
    }
}

/// Waits, without holding up the window, until the open graph's edits are on disk, so a call from
/// outside finds them there and never waits for them on the window's thread. `None` once the window
/// is gone.
async fn settled(outliner: &WeakEntity<Outliner>, cx: &mut AsyncApp) -> Option<()> {
    loop {
        // An Edit Made Meanwhile Is Waited for Too.
        let settling = outliner.read_with(cx, |this, _| (!this.workspace.is_settled()).then(|| this.workspace.settling())).ok()?;
        match settling {
            Some(settling) => settling.wait().await,
            None => return Some(()),
        };
    }
}

/// The app's server, started the first time it is needed: its data in `data_dir`, listening on a free
/// loopback port.
pub(crate) fn embedded(data_dir: &Path) -> Result<&'static Embedded, String> {
    EMBEDDED.get_or_init(|| start_embedded(data_dir)).as_ref().map_err(Clone::clone)
}

/// The app's server for screens that show it, unless the app runs without one: in tests, or with
/// `KASTALIA_NO_SERVICE` set.
pub(crate) fn embedded_shown(data_dir: &Path) -> Option<&'static Embedded> {
    if cfg!(test) || std::env::var_os(DISABLE).is_some() {
        return None;
    }
    embedded(data_dir).ok()
}

/// Whether `url` is the app's own server, once it runs.
pub(crate) fn is_this_device(url: &str) -> bool {
    matches!(EMBEDDED.get(), Some(Ok(embedded)) if embedded.url == url)
}

/// Deletes what the app's own server keeps of the graph `id`, once the graph itself is deleted.
pub(crate) fn delete_shared(id: kastalia_domain::NodeId) {
    if let Some(Ok(embedded)) = EMBEDDED.get()
        && let Err(error) = embedded.server.delete_graph(LOCAL_OWNER, &id.to_string())
    {
        tracing::warn!(%error, "cannot delete what this device's server keeps of a deleted graph");
    }
}

/// The app's Tokio runtime, built the first time it is needed.
pub(crate) fn runtime() -> std::io::Result<&'static tokio::runtime::Runtime> {
    if let Some(runtime) = RUNTIME.get() {
        return Ok(runtime);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("kastalia-net").enable_all().build()?;
    Ok(RUNTIME.get_or_init(|| runtime))
}

/* === Private Functions === */

fn start_embedded(data_dir: &Path) -> Result<Embedded, String> {
    let runtime = runtime().map_err(|error| error.to_string())?;
    let config = Config {
        data: data_dir.to_owned(),
        library: data_dir.join(SHARED),
        address: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        name: crate::product!().to_owned(),
        identifier: String::new(),
        description: String::new(),
        tags: Vec::new(),
        attributes: BTreeMap::new(),
        provider: None,
        plans: Plans::default(),
        url: None,
        owner_code: None,
        admins: Vec::new(),
        device_idle: DEVICE_IDLE,
        open_graphs: false,
        backup: None,
    };
    let server = Server::open(config).map_err(|error| error.to_string())?;
    let preferred = SocketAddr::from((Ipv4Addr::LOCALHOST, PREFERRED_PORT));
    let listener = runtime
        .block_on(async {
            match tokio::net::TcpListener::bind(preferred).await {
                Ok(listener) => Ok(listener),
                Err(_) => tokio::net::TcpListener::bind(server.config().address).await,
            }
        })
        .map_err(|error| error.to_string())?;
    let url = format!("http://{}", listener.local_addr().map_err(|error| error.to_string())?);
    let token = server.sign_in_app();
    let owner = owner_keys(&data_dir.join(OWNER_KEY), &server.id().map_err(|error| error.to_string())?)?;
    let serving = server.clone();
    runtime.spawn(async move {
        if let Err(error) = serving.serve_on(listener, std::future::pending()).await {
            tracing::error!(%error, "the app's server stopped");
        }
    });
    Ok(Embedded {
        server,
        url,
        token,
        owner: Arc::new(owner),
        called: Mutex::new(None),
    })
}

/// Reads the owner's keys on the server `server` from `path`, making them, readable only by this
/// user, when there are none.
fn owner_keys(path: &Path, server: &str) -> Result<Account, String> {
    let kept = std::fs::read_to_string(path).ok().and_then(|text| Account::from_text(text.trim()).ok());
    if let Some(kept) = kept.filter(|kept| kept.server == server) {
        return Ok(kept);
    }
    let made = Account::of_this_device(server, LOCAL_OWNER, OWN_DEVICE).map_err(|error| error.to_string())?;
    let _ = std::fs::remove_file(path);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    std::io::Write::write_all(&mut file, made.to_text().as_bytes()).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(made)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    // Named One by One: a Glob Would Bring In `gpui_kit::test` in Place of the Standard `#[test]`.
    use crate::app::tests::open;
    use crate::importing::SLICE;
    use gpui_kit::TestAppContext;
    use kastalia_engine::Access;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[gpui_kit::test]
    fn waiting_calls_leave_the_window_its_turn(cx: &mut TestAppContext) {
        let (_, outliner) = open(cx);
        let host = outliner.read_with(cx, |this, _| this.service.as_ref().unwrap().host.clone());
        let ran = Arc::new(AtomicUsize::new(0));
        for _ in 0..3 {
            let (host, ran) = (host.clone(), Arc::clone(&ran));
            let call = async move {
                let slow = move |_: &mut kastalia_engine::Graph<'_>| {
                    std::thread::sleep(SLICE);
                    ran.fetch_add(1, Ordering::Relaxed);
                };
                host.run("agent:test".into(), Access::Read, slow).await;
            };
            cx.executor().spawn(call).detach();
        }
        cx.run_until_parked();
        assert_eq!(ran.load(Ordering::Relaxed), 1, "the second call waits for the window");
        for _ in 0..3 {
            cx.executor().advance_clock(SLICE);
            cx.run_until_parked();
        }
        assert_eq!(ran.load(Ordering::Relaxed), 3);
    }
}
