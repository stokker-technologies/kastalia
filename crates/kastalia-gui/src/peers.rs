/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Following the open graph on its servers. Sharing it from this device is the same: the app puts it on
// the server it runs itself, under the person's own account, follows it there like any other, and opens
// an iroh tunnel to that server, so people who open a share link reach it. Every change a sync makes
// arrives as a job on this window's thread, like an agent's call, so the person's own edit path is
// untouched; others' cursors show through the agents' presence.

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

// Third Party Imports
use gpui_kit::{Context, Task, Window};
use kastalia_domain::NodeId;
use kastalia_engine::Host;
use kastalia_engine::sync::{FollowState, Presence, Replica, ReplicaOptions, Role, ServerAddress, Status, put_online};
use kastalia_registry::{Auth, Remote};
use kastalia_server::Server;
use kastalia_transport::web::tunnel_url;
use kastalia_transport::{Options, Peer, Serving, load_key};

// Local Imports
use crate::app::Outliner;
use crate::connect::ServerSession;
use crate::service::{embedded, runtime};
use crate::sync_status::{self, Section, SyncReport};

/* === Constants === */

/// Set to any value to keep the app off the network: no sharing and no following.
const DISABLE: &str = "KASTALIA_NO_PEERS";

/// The tunnel's key in the data folder, so the address in a share link outlives a restart.
const TUNNEL_KEY: &str = "tunnel.key";

/// How long the tunnel waits for a relay before it hands out the addresses it has.
const ONLINE_WAIT: Duration = Duration::from_secs(10);

/// How often the app asks its own server whether someone joined, whom it then lets in.
const SETTLE_EVERY: Duration = Duration::from_secs(15);

/* === Structs === */

/// The window's sharing: the tunnel to this device's server and the servers the open graph is on.
#[derive(Default)]
pub(crate) struct Peers {
    tunnel: Option<Tunnel>,
    opening: Option<Task<()>>,
    shared: Option<SharedHere>,
    links: Vec<Following>,

    /// Who else is here now, by device.
    pub(crate) here: Vec<Presence>,

    tasks: Vec<Task<()>>,
}

struct Following {
    id: i64,
    remote: Remote,
    role: Option<Role>,
    status: Status,
    replica: Option<Replica>,
}

/// The open graph on this device's server, which others reach only while it is open here.
struct SharedHere {
    server: Server,
    graph: NodeId,
}

/// This Device's server, reachable from anywhere through iroh while it shares a graph.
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
        self.links.clear();
        self.here.clear();
        self.tasks.clear();
    }

    /// The tunnel address people reach this device's server at, once it is open.
    pub(crate) fn tunnel_url(&self) -> Option<&str> {
        self.tunnel.as_ref().map(|tunnel| tunnel.url.as_str())
    }

    /// Whether the tunnel is being opened, before its address is known.
    pub(crate) fn tunnel_opening(&self) -> bool {
        self.opening.is_some()
    }

    /// Whether this device shares the open graph.
    pub(crate) fn shares_here(&self) -> bool {
        self.shared.is_some()
    }

    /// Whether this device may only read the open graph.
    pub(crate) fn read_only(&self) -> bool {
        !self.links.is_empty() && self.links.iter().all(|link| link.role == Some(Role::Viewer))
    }

    /// The open graph's link to the account `account` on `url`.
    pub(crate) fn link_of(&self, url: &str, account: &str) -> Option<i64> {
        self.links.iter().find(|link| link.remote.url == url && link.remote.account == account).map(|link| link.id)
    }

    pub(crate) fn describe(&self, remote: &kastalia_registry::Remote) -> Option<String> {
        self.links
            .iter()
            .find(|link| link.remote.url == remote.url && link.remote.account == remote.account)
            .map(|link| link.status.describe())
    }
}

impl Drop for SharedHere {
    fn drop(&mut self) {
        self.server.close_graph(self.graph);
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
        // An Older Version Shared It From the Graph's Own Database.
        if store.is_hosting() || store.is_shared_here().unwrap_or(false) {
            self.share_here(window, cx);
        }
        let Some(graph) = self.registry.get(&self.graph_name).cloned() else { return };
        let Some(database) = self.workspace.path().map(Path::to_path_buf) else { return };
        if graph.path != database {
            return;
        }
        let id = self.workspace.store().graph_id();
        let remotes: Vec<_> = graph.remotes.iter().filter(|r| r.is_server()).collect();
        let entries: Vec<_> = remotes.iter().map(|r| (r.url.as_str(), r.account.as_str())).collect();
        let links = match self.workspace.store_mut().reconcile_links(&entries) {
            Ok(links) => links,
            Err(error) => {
                self.status = Some(error.to_string().into());
                return;
            }
        };
        if links.is_empty() {
            return;
        }
        // Redraw now and then, so "Synced 2 minutes ago" keeps up while nothing else changes.
        self.peers.tasks.push(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(sync_status::REFRESH).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        }));
        let host = self.pump_sync_jobs(window, cx);
        let sessions: Vec<_> = remotes.iter().map(|remote| self.account_session(&remote.url, &remote.account)).collect();
        let addresses: Vec<ServerAddress> = sessions.iter().flatten().map(ServerSession::address).collect();
        for ((remote, link), session) in remotes.into_iter().zip(links).zip(&sessions) {
            if self.peers.links.iter().any(|l| l.id == link) {
                continue;
            }
            let role = self.workspace.store().link_role(link).ok().as_deref().and_then(Role::parse);
            let mut following = Following {
                id: link,
                role,
                remote: remote.clone(),
                replica: None,
                status: Status::SignIn,
            };
            if let Err(reason) = crate::policy::get().server(&remote.url) {
                following.status = Status::Refused { reason };
            } else if !remote.graph.is_empty() && remote.graph != id.to_string() {
                following.status = Status::Refused {
                    reason: "The graph ID does not match.".into(),
                };
            } else if let Some(session) = session {
                let server = session.address();
                let sources = addresses.iter().filter(|a| a.url != server.url || a.token != server.token).cloned().collect();
                let options = ReplicaOptions {
                    check_interval: None,
                    graph: id,
                    server,
                    database: database.clone(),
                    link,
                    sources,
                    identity: Some(Arc::clone(&session.identity)),
                };
                self.follow(&mut following, host.clone(), options, window, cx);
            }
            self.peers.links.push(following);
        }
    }

    /// Shares the open graph from this device's server.
    pub(crate) fn share_from_this_pc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = crate::policy::get().share() {
            self.share.attempt.error = Some(error);
            return cx.notify();
        }
        self.share.attempt.error = None;
        self.share_here(window, cx);
        cx.notify();
    }

    /// Stops sharing the open graph and closes the tunnel. People it was shared with keep their
    /// copies, and sync again once it is shared again.
    pub(crate) fn stop_sharing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.peers.tunnel = None;
        self.peers.opening = None;
        let stopped = self.workspace.store_mut().stop_sharing_here();
        // A Graph an Older Version Shared Can Still Be on Its Way to the Server.
        if let Err(error) = stopped.map_err(kastalia_runtime::Error::from).and_then(|()| self.workspace.stop_hosting()) {
            self.share.attempt.error = Some(error.to_string());
        }
        self.connect_peers(window, cx);
        cx.notify();
    }

    /// Puts the open graph on this device's server, unless it is there, and follows it.
    fn share_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.try_share_here(window, cx) {
            self.cannot_share_here(&error, cx);
        }
    }

    fn cannot_share_here(&mut self, error: &str, cx: &mut Context<Self>) {
        let error = format!("Cannot share from this device: {error}");
        self.peers.shared = None;
        self.share.attempt.error = Some(error.clone());
        self.status = Some(error.into());
        cx.notify();
    }

    fn try_share_here(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        crate::policy::get().share()?;
        let database = self.workspace.path().ok_or("This graph is not saved on this device.")?.to_path_buf();
        let server = embedded(&self.data_dir)?.server.clone();
        let session = self.this_device().ok_or("This device's server is not running.")?;
        let graph = self.workspace.store().graph_id();
        self.peers.shared = Some(SharedHere { server: server.clone(), graph });
        let (owner, name, me) = (session.clone(), self.graph_name.clone(), self.display_name());
        let sharing = runtime().map_err(|error| error.to_string())?.spawn(async move {
            // Its Log Opens First: What Follows Asks for It.
            let opened = tokio::task::spawn_blocking(move || server.open_graph(graph)).await;
            opened.map_err(|error| error.to_string())?.map_err(|error| error.to_string())?;
            put_online(&owner.address(), &owner.identity, graph, &name, &me).await.map_err(crate::connect::refusal)
        });
        self.peers.tasks.push(cx.spawn_in(window, async move |this, cx| {
            let shared = sharing.await.map_err(|error| error.to_string()).and_then(|shared| shared);
            this.update_in(cx, |this, window, cx| {
                if let Err(error) = shared.and_then(|state| this.follow_here(&session, &state, database, window, cx)) {
                    this.cannot_share_here(&error, cx);
                }
                cx.notify();
            })
            .ok();
        }));
        Ok(())
    }

    /// Follows the open graph on this device's server, where it is `state`, and lets others reach it.
    fn follow_here(
        &mut self, session: &ServerSession, state: &FollowState, database: PathBuf, window: &mut Window, cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.open_tunnel(cx)?;
        let link = state.install_here(self.workspace.store_mut()).map_err(|error| error.to_string())?;
        if self.workspace.store().is_hosting() {
            self.workspace.stop_hosting().map_err(|error| error.to_string())?;
        }
        let graph = self.workspace.store().graph_id();
        let mut following = Following {
            id: link,
            role: Some(state.role),
            remote: Remote {
                url: session.url.clone(),
                account: session.account.clone(),
                auth: Auth::Token,
                name: session.name.clone(),
                graph: graph.to_string(),
            },
            replica: None,
            status: Status::Connecting,
        };
        let options = ReplicaOptions {
            check_interval: Some(SETTLE_EVERY),
            graph,
            server: session.address(),
            database,
            link,
            sources: Vec::new(),
            identity: Some(Arc::clone(&session.identity)),
        };
        let host = self.pump_sync_jobs(window, cx);
        self.follow(&mut following, host, options, window, cx);
        self.peers.links.push(following);
        self.load_people(window, cx);
        Ok(())
    }

    /// Opens the tunnel to this device's server, once: its key, its relay, and the server's routes.
    fn open_tunnel(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.peers.tunnel.is_some() || self.peers.opening.is_some() {
            return Ok(());
        }
        let router = embedded(&self.data_dir)?.server.router();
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
                    Err(error) => this.share.attempt.error = Some(format!("Cannot reach the network: {error}")),
                }
                cx.notify();
            })
            .ok();
        }));
        Ok(())
    }

    /// Follows the open graph on its server.
    fn follow(
        &mut self, following: &mut Following, host_queue: Host, options: ReplicaOptions, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let link = options.link;
        let Ok(runtime) = runtime() else { return };
        let replica = {
            let _guard = runtime.enter();
            Replica::start(host_queue, options, following.remote.host())
        };
        let mut status = replica.status();
        let mut presence = replica.presence();
        let mut stats = replica.stats();
        following.status = status.borrow().clone();
        following.replica = Some(replica);
        self.peers.tasks.push(cx.spawn_in(window, async move |this, cx| {
            while status.changed().await.is_ok() {
                let now = status.borrow_and_update().clone();
                if this.update_in(cx, |this, window, cx| this.on_status(link, now, window, cx)).is_err() {
                    break;
                }
            }
        }));
        self.peers.tasks.push(cx.spawn(async move |this, cx| {
            while stats.changed().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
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
                if crate::service::settled(&this, cx).await.is_none() {
                    break;
                }
                if this.update_in(cx, |this, _, cx| this.run_outside(job, kastalia_engine::sync::PRINCIPAL, cx)).is_err() {
                    break;
                }
            }
        }));
        host
    }

    fn on_status(&mut self, id: i64, status: Status, window: &mut Window, cx: &mut Context<Self>) {
        let could_write = !self.read_only();
        if let Some(link) = self.peers.links.iter_mut().find(|l| l.id == id) {
            if let Status::Online { role, .. } = &status {
                link.role = Some(*role);
            }
            let refused = matches!(status, Status::SignIn).then(|| link.remote.clone());
            link.status = status;
            // The Server Signed This Device Out, Which the Account's Check Finds and Says.
            if let Some(session) = refused.and_then(|remote| self.account_session(&remote.url, &remote.account)) {
                self.check_account(session, window, cx);
            }
            cx.notify();
        }
        // Typst Files Saved While Only Reading Was Allowed Go Out Once Editing Is.
        if !could_write && !self.read_only() {
            self.typst_changed_outside(cx);
        }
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
        if self.peers.links.is_empty() {
            return;
        }
        let page = self.shown_page();
        let block = self.editing;
        let page = page.or_else(|| block.and_then(|block| self.workspace.read(|graph| graph.page_of(block))));
        for replica in self.peers.links.iter().filter_map(|l| l.replica.as_ref()) {
            replica.present(page, block);
        }
    }

    /// The name others see for this person.
    pub(crate) fn display_name(&self) -> String {
        self.settings.name.clone().filter(|name| !name.trim().is_empty()).unwrap_or_else(system_user)
    }

    /// The sharing state of the open graph for the top bar: one line, and per server link how long
    /// ago it last synced and what it exchanged, for the tooltip.
    pub(crate) fn sync_report(&self) -> Option<SyncReport> {
        let quiet = |link: &Following| matches!(link.status, Status::Connecting | Status::Online { refusal: None, .. });
        if self.peers.shares_here() && self.peers.links.iter().all(quiet) {
            let others = self.peers.here.iter().filter(|presence| presence.online).count();
            let line = match others {
                0 => "Shared From This Device".into(),
                1 => "Shared · 1 Other Here".into(),
                others => format!("Shared · {others} Others Here"),
            };
            return Some(SyncReport { line, sections: Vec::new() });
        }
        let now = SystemTime::now();
        let links: Vec<_> = self
            .peers
            .links
            .iter()
            .map(|link| {
                let stats = link.replica.as_ref().map(|replica| replica.stats().borrow().clone()).unwrap_or_default();
                let line = sync_status::line(&link.status, &stats, now);
                let title = match crate::service::is_this_device(&link.remote.url) {
                    true => crate::connect::THIS_DEVICE.to_owned(),
                    false => format!("{} ({})", link.remote.host(), link.remote.who()),
                };
                let section = sync_status::section(Some(title.clone()), &link.status, &stats, link.role, now);
                (title, line, section)
            })
            .collect();
        let line = match links.as_slice() {
            [] => return None,
            [(_, line, _)] => line.clone(),
            links => links.iter().map(|(title, line, _)| format!("{title}: {line}")).collect::<Vec<_>>().join(" / "),
        };
        let sections: Vec<Section> = links.into_iter().map(|(_, _, section)| section).collect();
        Some(SyncReport { line, sections })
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
