/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Sharing the open graph from this PC, and following a graph on a server. Both run on the app's
// one embedded server: sharing from this PC records the graph on it under the person's own account
// and opens an iroh tunnel to it, so people who redeem a share code reach it like any server. Every
// change a sync makes arrives as a job on this window's thread, like an agent's call, so the
// person's own edit path is untouched; others' cursors show through the agents' presence.

/* === Imports === */

// Standard Library Imports
use std::path::Path;
use std::time::{Duration, Instant};

// Third Party Imports
use gpui_kit::{Context, Task, Window};
use kastalia_engine::Host;
use kastalia_engine::sync::{Presence, Replica, ReplicaOptions, Role, ServerAddress, Status, replica};
use kastalia_server::SharedGraph;
use kastalia_transport::web::tunnel_url;
use kastalia_transport::{Options, Peer, Serving, load_key};

// Local Imports
use crate::app::Outliner;
use crate::service::{embedded, runtime};

/* === Constants === */

/// Set to any value to keep the app off the network: no sharing and no following.
const DISABLE: &str = "KASTALIA_NO_PEERS";

/// The tunnel's key in the data folder, so the address in a share link outlives a restart.
const TUNNEL_KEY: &str = "tunnel.key";

/// How long the tunnel waits for a relay before it hands out the addresses it has.
const ONLINE_WAIT: Duration = Duration::from_secs(10);

/* === Structs === */

/// The window's sharing: the tunnel to this PC's server, what it shares and what it follows.
#[derive(Default)]
pub(crate) struct Peers {
    tunnel: Option<Tunnel>,
    opening: Option<Task<()>>,
    shared: Option<SharedGraph>,

    /// The open graph's id while this PC shares it.
    pub(crate) hosting: Option<kastalia_domain::NodeId>,

    /// The open graph's replica while it follows a server.
    pub(crate) replica: Option<Replica>,

    /// The replica's latest status.
    pub(crate) status: Option<Status>,

    /// The role the server grants this device on the open graph.
    pub(crate) role: Option<Role>,

    /// Who else is here now, by device.
    pub(crate) here: Vec<Presence>,

    tasks: Vec<Task<()>>,
}

/// This PC's server, reachable from anywhere through iroh while it shares a graph.
struct Tunnel {
    url: String,
    _peer: Peer,
    _serving: Serving,
}

/* === Implementations === */

impl Peers {
    /// Stops sharing and following the open graph, keeping the tunnel for the next one.
    pub(crate) fn stop(&mut self) {
        self.shared = None;
        self.hosting = None;
        self.replica = None;
        self.status = None;
        self.role = None;
        self.here.clear();
        self.tasks.clear();
    }

    /// The tunnel address people reach this PC's server at, once it is open.
    pub(crate) fn tunnel_url(&self) -> Option<&str> {
        self.tunnel.as_ref().map(|tunnel| tunnel.url.as_str())
    }

    /// Whether the tunnel is being opened, before its address is known.
    pub(crate) fn tunnel_opening(&self) -> bool {
        self.opening.is_some()
    }

    /// Whether the open graph has company: shared from here, or followed on a server.
    pub(crate) fn is_shared(&self) -> bool {
        self.hosting.is_some() || self.replica.is_some()
    }

    /// Whether this device may only read the open graph.
    pub(crate) fn read_only(&self) -> bool {
        self.role == Some(Role::Viewer)
    }
}

impl Outliner {
    /// Starts sharing or following for the graph just opened, as its sync state says.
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
                Some((_, token)) => self.follow(ServerAddress { url, token }, window, cx),
                None => self.status = Some("Sign in to this graph's server again: open Add Graph, then Connect to Server.".into()),
            }
        }
    }

    /// Shares the open graph from this PC's server.
    pub(crate) fn share_from_this_pc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.workspace.start_hosting() {
            self.share.error = Some(format!("Cannot share this graph: {error}"));
            return cx.notify();
        }
        self.host_open_graph(window, cx);
        cx.notify();
    }

    /// Stops sharing the open graph and closes the tunnel. People it was shared with keep their
    /// copies, and sync again once it is shared again.
    pub(crate) fn stop_sharing(&mut self, cx: &mut Context<Self>) {
        self.peers.stop();
        self.peers.tunnel = None;
        self.peers.opening = None;
        if let Err(error) = self.workspace.stop_hosting() {
            self.share.error = Some(error.to_string());
        }
        cx.notify();
    }

    /// Serves the open graph from this PC's server, under the person's own account.
    fn host_open_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.try_host_open_graph(window, cx) {
            self.status = Some(format!("Cannot share from this PC: {error}").into());
        }
    }

    fn try_host_open_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(database) = self.workspace.path().map(Path::to_path_buf) else { return Ok(()) };
        let embedded = embedded(&self.data_dir, &self.library())?;
        let owner = embedded.server.local_owner(&self.display_name()).map_err(|error| error.to_string())?;
        let graph = self.workspace.store().graph_id();
        let host = self.pump_sync_jobs(window, cx);
        let shared = embedded.server.share_graph(&owner, graph, &self.graph_name, &database, host).map_err(|error| error.to_string())?;
        let sync = embedded.server.sync();
        sync.set_host_name(&self.host_name());
        self.peers.shared = Some(shared);
        self.peers.hosting = Some(graph);
        if let Some((here, mut changes)) = sync.watch_presence(graph) {
            self.peers.here = here;
            self.peers.tasks.push(cx.spawn(async move |this, cx| {
                while let Ok(presence) = changes.recv().await {
                    if this.update(cx, |this, cx| this.on_presence(presence, cx)).is_err() {
                        break;
                    }
                }
            }));
        }
        self.open_tunnel(cx)
    }

    /// Opens the tunnel to this PC's server, once: its key, its relay, and the server's routes.
    fn open_tunnel(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.peers.tunnel.is_some() || self.peers.opening.is_some() {
            return Ok(());
        }
        let router = embedded(&self.data_dir, &self.library())?.server.router();
        let key = self.data_dir.join(TUNNEL_KEY);
        let opening = runtime().map_err(|error| error.to_string())?.spawn(async move {
            let key = load_key(&key).map_err(|error| error.to_string())?;
            let peer = Peer::bind(key, &Options::from_env()).await.map_err(|error| error.to_string())?;
            let _ = tokio::time::timeout(ONLINE_WAIT, peer.online()).await;
            let serving = peer.serve(tonic::service::Routes::from(router));
            Ok::<_, String>(Tunnel {
                url: tunnel_url(&peer.addr()),
                _peer: peer,
                _serving: serving,
            })
        });
        self.peers.opening = Some(cx.spawn(async move |this, cx| {
            let opened = opening.await.map_err(|error| error.to_string()).and_then(|opened| opened);
            this.update(cx, |this, cx| {
                this.peers.opening = None;
                match opened {
                    Ok(tunnel) => this.peers.tunnel = Some(tunnel),
                    Err(error) => this.share.error = Some(format!("Cannot reach the network: {error}")),
                }
                cx.notify();
            })
            .ok();
        }));
        Ok(())
    }

    /// Follows the open graph on its server.
    fn follow(&mut self, server: ServerAddress, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.workspace.store();
        let host_name = store.sync_value(replica::HOST_NAME_KEY).ok().flatten().unwrap_or_default();
        self.peers.role = store.sync_value(replica::ROLE_KEY).ok().flatten().as_deref().and_then(Role::parse);
        let Some(database) = self.workspace.path().map(Path::to_path_buf) else { return };
        let options = ReplicaOptions {
            graph: store.graph_id(),
            server,
            database,
        };
        let host_queue = self.pump_sync_jobs(window, cx);
        let Ok(runtime) = runtime() else { return };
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

    /// A queue for the sync's jobs, run on this window's thread in order, like an agent's calls.
    fn pump_sync_jobs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Host {
        let (host, mut jobs) = Host::channel();
        self.peers.tasks.push(cx.spawn_in(window, async move |this, cx| {
            while let Some(job) = jobs.next().await {
                if this.update_in(cx, |this, _, cx| this.run_outside(job, kastalia_engine::sync::PRINCIPAL, cx)).is_err() {
                    break;
                }
            }
        }));
        host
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
        } else if let Some(graph) = self.peers.hosting
            && let Ok(embedded) = embedded(&self.data_dir, &self.library())
        {
            embedded.server.sync().present_local(graph, &self.display_name(), page, block);
        }
    }

    /// The name others see for this person.
    pub(crate) fn display_name(&self) -> String {
        self.settings.name.clone().filter(|name| !name.trim().is_empty()).unwrap_or_else(system_user)
    }

    /// The name others see for this PC, such as "Dana's PC".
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
}

/* === Private Functions === */

/// The person's account name, as the system knows it.
fn system_user() -> String {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .ok()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "Someone".into())
}
