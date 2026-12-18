/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Sharing a graph from this PC, and following a graph someone shares. The network runs on a Tokio
// runtime of its own; every change the sync makes to the graph arrives as a job on this window's
// thread, like an agent's call, so the person's own edit path is untouched. Peers' changes and
// cursors show through the same presence the agents use.

/* === Imports === */

// Standard Library Imports
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

// Third Party Imports
use gpui_kit::component::WindowExt as _;
use gpui_kit::{Context, Task, Window};
use kastalia_engine::sync::{
    Device, EndpointAddr, HostService, Hosted, Invite, Peer, PeerKeys, PeerOptions, Presence, Relays, Replica, ReplicaOptions, Role,
    ServerAddress, Status, Upstream, replica,
};
use kastalia_engine::{Graph, Host, Job};
use kastalia_registry::{Auth, Remote};
use kastalia_runtime::files_folder;
use kastalia_transport::Serving;

// Local Imports
use crate::agents::{FLASH, PRESENCE};
use crate::app::Outliner;

/* === Constants === */

/// Set to any value to keep the app off the network: no hosting and no following.
const DISABLE: &str = "KASTALIA_NO_PEERS";

/// Set to any value to reach peers only on this machine, without relays or lookup, for testing.
const LOCAL: &str = "KASTALIA_PEERS_LOCAL";

/// How long an invite lasts unless the person picks another expiry, in days.
pub const INVITE_DAYS: u16 = 7;

/* === Structs === */

/// The window's peer networking: its endpoint, what it hosts and what it follows.
#[derive(Default)]
pub(crate) struct Peers {
    runtime: Option<tokio::runtime::Runtime>,
    device: Option<Device>,
    peer: Option<Arc<Peer>>,
    service: Option<HostService>,
    serving: Option<Serving>,

    /// The open graph's id while this PC shares it.
    pub(crate) hosting: Option<kastalia_domain::NodeId>,

    /// The open graph's replica while it follows a host.
    pub(crate) replica: Option<Replica>,

    /// The replica's latest status.
    pub(crate) status: Option<Status>,

    /// The role a joined graph grants this device.
    pub(crate) role: Option<Role>,

    /// Who else is here now, by device.
    pub(crate) here: Vec<Presence>,

    tasks: Vec<Task<()>>,
}

/* === Implementations === */

impl Peers {
    /// Stops hosting and following, keeping the endpoint for the next graph.
    pub(crate) fn stop(&mut self) {
        if let (Some(service), Some(graph)) = (&self.service, self.hosting.take()) {
            service.unshare(graph);
        }
        self.serving = None;
        self.replica = None;
        self.status = None;
        self.role = None;
        self.here.clear();
        self.tasks.clear();
    }

    pub(crate) fn runtime(&mut self) -> std::io::Result<&tokio::runtime::Runtime> {
        if self.runtime.is_none() {
            self.runtime =
                Some(tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("kastalia-peers").enable_all().build()?);
        }
        Ok(self.runtime.as_ref().expect("runtime just built"))
    }

    /// This installation's endpoint, bound on first use with its device key.
    fn endpoint(&mut self, data_dir: &Path) -> Result<Arc<Peer>, String> {
        if let Some(peer) = &self.peer {
            return Ok(Arc::clone(peer));
        }
        let device = match &self.device {
            Some(device) => device.clone(),
            None => Device::load_or_create(&data_dir.join(kastalia_engine::sync::device::FILE)).map_err(|error| error.to_string())?,
        };
        let options = match std::env::var_os(LOCAL) {
            Some(_) => PeerOptions::local(),
            None => PeerOptions {
                relays: Relays::Default,
                ..PeerOptions::default()
            },
        };
        let runtime = self.runtime().map_err(|error| error.to_string())?;
        let peer = runtime.block_on(Peer::bind(device.key().clone(), &options)).map_err(|error| error.to_string())?;
        let peer = Arc::new(peer);
        self.device = Some(device);
        self.peer = Some(Arc::clone(&peer));
        Ok(peer)
    }

    /// Whether the open graph has company: peers here, or a host it follows.
    pub(crate) fn is_shared(&self) -> bool {
        self.hosting.is_some() || self.replica.is_some()
    }

    /// Whether this device may only read the open graph.
    pub(crate) fn read_only(&self) -> bool {
        self.role == Some(Role::Viewer)
    }
}

impl Outliner {
    /// Starts hosting or following for the graph just opened, as its sync state says.
    pub(crate) fn connect_peers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.peers.stop();
        if cfg!(test) || std::env::var_os(DISABLE).is_some() {
            return;
        }
        let store = self.workspace.store();
        if store.is_hosting() {
            self.host_open_graph(window, cx);
        } else if let Some(url) = replica::server_url(store) {
            // A server graph whose remote was disconnected stays local, with its changes kept.
            if !crate::connect::has_server_remote(self) {
                return;
            }
            match crate::connect::server_token(self) {
                Some((_, token)) => self.follow(Upstream::Server(ServerAddress { url, token }), window, cx),
                None => self.status = Some("Sign in to this graph's server again: open Add Graph, then Connect to Server.".into()),
            }
        } else if let Some(host) = replica::host_address(store) {
            self.follow_host(host, window, cx);
        }
    }

    /// Makes this PC the host of the open graph and serves it to the people it invites.
    pub(crate) fn share_from_this_pc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.workspace.start_hosting() {
            self.share.error = Some(format!("Cannot share this graph: {error}"));
            return cx.notify();
        }
        self.host_open_graph(window, cx);
        cx.notify();
    }

    /// Stops sharing the open graph. People who joined keep their copies, and see that the host is
    /// away until it shares again.
    pub(crate) fn stop_sharing(&mut self, cx: &mut Context<Self>) {
        self.peers.stop();
        if let Err(error) = self.workspace.stop_hosting() {
            self.share.error = Some(error.to_string());
        }
        cx.notify();
    }

    /// Creates an invite to the open graph and returns its link.
    pub(crate) fn create_invite(&mut self, role: Role, days: Option<u16>, single_use: bool) -> Result<String, String> {
        let peer = self.peers.peer.clone().ok_or("Share the graph from this PC first.")?;
        let graph = self.workspace.store().graph_id();
        let invite = Invite::new(peer.addr(), graph, role);
        let expires = days.map(|days| now_ms() + i64::from(days) * 86_400_000);
        self.workspace
            .store_mut()
            .create_invite(&invite.id, &invite.secret_hash(), role, expires, single_use.then_some(1))
            .map_err(|error| error.to_string())?;
        Ok(invite.to_string())
    }

    /// Joins the graph an invite link names, as `name`, into a new folder in the library, and opens
    /// it once its copy is ready.
    pub(crate) fn join_shared_graph(&mut self, link: &str, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let invite: Invite = match link.parse() {
            Ok(invite) => invite,
            Err(error) => {
                self.share.join_error = Some(error.to_string());
                return cx.notify();
            }
        };
        let peer = match self.peers.endpoint(&self.data_dir) {
            Ok(peer) => peer,
            Err(error) => {
                self.share.join_error = Some(format!("Cannot reach the network: {error}"));
                return cx.notify();
            }
        };
        let folder_name = self.registry.free_name("Shared Graph");
        let folder = self.library().join(&folder_name);
        let Ok(runtime) = self.peers.runtime() else { return };
        let (who, target) = (name.to_owned(), folder.clone());
        let joining =
            runtime.spawn(async move { kastalia_engine::sync::join(&peer, &invite, &who, &target).await.map(|joined| (joined, invite)) });
        self.share.joining = true;
        self.share.join_error = None;
        self.settings.name = Some(name.to_owned());
        self.save_settings();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = joining.await;
            this.update_in(cx, |this, window, cx| {
                this.share.joining = false;
                match outcome {
                    Ok(Ok((joined, invite))) => this.adopt_joined(joined, &invite, &folder, window, cx),
                    Ok(Err(error)) => this.share.join_error = Some(error.to_string()),
                    Err(error) => this.share.join_error = Some(error.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Registers a joined graph under the host's name for it and opens it.
    fn adopt_joined(
        &mut self, joined: kastalia_engine::sync::Joined, invite: &Invite, folder: &Path, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let name = self.registry.free_name(&joined.graph_name);
        if let Err(error) = self.registry.add(&name, &joined.database) {
            self.share.join_error = Some(error.to_string());
            return;
        }
        let remote = Remote {
            url: format!("peer://{}", invite.host.id),
            account: self.settings.name.clone().unwrap_or_default(),
            auth: Auth::Invite,
            name: joined.host_name.clone(),
            ..Remote::default()
        };
        let _ = self.registry.set_remote(&name, Some(remote));
        self.save_registry();
        tracing::info!(folder = %folder.display(), graph = %joined.graph, "joined a shared graph");
        window.close_dialog(cx);
        self.switch_graph(&name, window, cx);
        self.inform(format!("Joined {} from {}.", joined.graph_name, joined.host_name));
    }

    /// Serves the open graph on this PC's endpoint.
    fn host_open_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let peer = match self.peers.endpoint(&self.data_dir) {
            Ok(peer) => peer,
            Err(error) => {
                self.status = Some(format!("Cannot share from this PC: {error}").into());
                return;
            }
        };
        let Some(database) = self.workspace.path().map(Path::to_path_buf) else { return };
        let graph = self.workspace.store().graph_id();
        let host_name = self.host_name();
        let service = self
            .peers
            .service
            .get_or_insert_with(|| {
                let gate = PeerKeys {
                    owner: peer.id(),
                    owner_name: host_name.clone(),
                };
                HostService::new(&host_name, gate)
            })
            .clone();
        service.set_host_name(&host_name);
        let host = self.pump_sync_jobs(window, cx);
        let hosted = Hosted {
            id: graph,
            name: self.graph_name.clone(),
            files: files_folder(&database),
            database,
            host,
        };
        if let Err(error) = service.share(hosted) {
            self.status = Some(format!("Cannot share from this PC: {error}").into());
            return;
        }
        if self.peers.serving.is_none() {
            let Ok(runtime) = self.peers.runtime() else { return };
            let _guard = runtime.enter();
            self.peers.serving = Some(peer.serve(service.routes()));
        }
        self.peers.hosting = Some(graph);
        if let Some((here, mut changes)) = service.watch_presence(graph) {
            self.peers.here = here;
            self.peers.tasks.push(cx.spawn(async move |this, cx| {
                while let Ok(presence) = changes.recv().await {
                    if this.update(cx, |this, cx| this.on_presence(presence, cx)).is_err() {
                        break;
                    }
                }
            }));
        }
    }

    /// Follows the peer that hosts the open graph.
    fn follow_host(&mut self, address: EndpointAddr, window: &mut Window, cx: &mut Context<Self>) {
        let peer = match self.peers.endpoint(&self.data_dir) {
            Ok(peer) => peer,
            Err(error) => {
                self.status = Some(format!("Cannot reach the network: {error}").into());
                return;
            }
        };
        self.follow(Upstream::Peer { peer, host: address }, window, cx);
    }

    /// Follows the open graph's host, a peer or a server.
    fn follow(&mut self, upstream: Upstream, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.workspace.store();
        let host_name = store.sync_value(replica::HOST_NAME_KEY).ok().flatten().unwrap_or_default();
        self.peers.role = store.sync_value(replica::ROLE_KEY).ok().flatten().as_deref().and_then(Role::parse);
        let Some(database) = self.workspace.path().map(Path::to_path_buf) else { return };
        let options = ReplicaOptions {
            graph: self.workspace.store().graph_id(),
            upstream,
            database,
        };
        let host_queue = self.pump_sync_jobs(window, cx);
        let Ok(runtime) = self.peers.runtime() else { return };
        let replica = {
            let _guard = runtime.enter();
            Replica::start(host_queue, options, &host_name)
        };
        let mut status = replica.status();
        let mut presence = replica.presence();
        self.peers.status = Some(status.borrow().clone());
        self.peers.replica = Some(replica);
        self.peers.tasks.push(cx.spawn(async move |this, cx| {
            while status.changed().await.is_ok() {
                let now = status.borrow_and_update().clone();
                if this.update(cx, |this, cx| this.on_status(now, cx)).is_err() {
                    break;
                }
            }
        }));
        self.peers.tasks.push(cx.spawn(async move |this, cx| {
            while let Ok(event) = presence.recv().await {
                if this.update(cx, |this, cx| this.on_presence(event, cx)).is_err() {
                    break;
                }
            }
        }));
    }

    /// A queue for the sync's jobs, run on this window's thread in order.
    fn pump_sync_jobs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Host {
        let (host, mut jobs) = Host::channel();
        self.peers.tasks.push(cx.spawn_in(window, async move |this, cx| {
            while let Some(job) = jobs.next().await {
                if this.update_in(cx, |this, _, cx| this.run_sync_job(job, cx)).is_err() {
                    break;
                }
            }
        }));
        host
    }

    /// Runs one sync job on the open workspace and shows what it changed.
    fn run_sync_job(&mut self, job: Job, cx: &mut Context<Self>) {
        let before = self.workspace.revision();
        let seen = Graph::borrowed(&mut self.workspace, kastalia_engine::sync::PRINCIPAL).last_change().ok();
        job.run(&mut Graph::borrowed(&mut self.workspace, kastalia_engine::sync::PRINCIPAL));
        if self.workspace.revision() == before {
            return;
        }
        if let Some(seen) = seen {
            self.record_peer_changes(seen, cx);
        }
        self.after_remote_edit();
        cx.notify();
    }

    /// Notes what peers changed, so their cursors and flashes show, and draws again once they fade.
    fn record_peer_changes(&mut self, seen: i64, cx: &mut Context<Self>) {
        let Ok(changes) = Graph::borrowed(&mut self.workspace, kastalia_engine::sync::PRINCIPAL).changes_since(seen) else { return };
        let workspace = &self.workspace;
        let describe = |node| {
            workspace.read(|graph| {
                let found = graph.node(node)?;
                let text = if found.title.is_empty() { found.content.clone() } else { found.title.clone() };
                Some((graph.page_of(node), text))
            })
        };
        self.agents.record(&changes, describe, Instant::now());
        for delay in [FLASH, PRESENCE] {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            })
            .detach();
        }
    }

    fn on_status(&mut self, status: Status, cx: &mut Context<Self>) {
        if let Status::Online { role, .. } = &status {
            self.peers.role = Some(*role);
            let _ = self.workspace.store_mut().set_sync_value(replica::ROLE_KEY, role.as_str());
        }
        self.peers.status = Some(status);
        cx.notify();
    }

    fn on_presence(&mut self, presence: Presence, cx: &mut Context<Self>) {
        self.peers.here.retain(|other| other.device != presence.device);
        if let Some(block) = kastalia_domain::NodeId::parse(&presence.block)
            && presence.online
        {
            self.agents.place(&format!("peer:{}", presence.name), block, Instant::now());
        }
        if presence.online {
            self.peers.here.push(presence);
        }
        cx.notify();
    }

    /// Tells the others which page and block this person is on.
    pub(crate) fn present_here(&mut self) {
        if !self.peers.is_shared() {
            return;
        }
        let page = match self.route {
            crate::app::Route::Page(page) => Some(page),
            _ => None,
        };
        let block = self.editing;
        let page = page.or_else(|| block.and_then(|block| self.workspace.read(|graph| graph.page_of(block))));
        if let Some(replica) = &self.peers.replica {
            replica.present(page, block);
        } else if let (Some(service), Some(graph)) = (&self.peers.service, self.peers.hosting) {
            service.present_local(graph, &self.display_name(), page, block);
        }
    }

    /// The name others see for this person.
    pub(crate) fn display_name(&self) -> String {
        self.settings.name.clone().filter(|name| !name.trim().is_empty()).unwrap_or_else(system_user)
    }

    /// The name peers see for this PC, such as "Dana's PC".
    fn host_name(&self) -> String {
        format!("{}'s PC", self.display_name())
    }

    /// One line on the sharing state of the open graph, for the top bar.
    pub(crate) fn sharing_line(&self) -> Option<String> {
        if self.peers.hosting.is_some() {
            let others = self.peers.here.iter().filter(|presence| presence.online).count();
            return Some(match others {
                0 => "Shared From This PC".into(),
                1 => "Shared · 1 Other Here".into(),
                others => format!("Shared · {others} Others Here"),
            });
        }
        self.peers.status.as_ref().map(Status::describe)
    }

    fn after_remote_edit(&mut self) {
        if let Some(block) = self.editing
            && self.workspace.read(|graph| graph.node(block).is_none())
        {
            self.editing = None;
        }
    }
}

/* === Private Functions === */

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
}

/// The person's account name, as the system knows it.
fn system_user() -> String {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .ok()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "Someone".into())
}
