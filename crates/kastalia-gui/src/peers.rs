/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Sharing the open graph from this device, and following a graph on a server. Both run on the app's
// one embedded server: sharing from this device records the graph on it under the person's own account
// and opens an iroh tunnel to it, so people who open a share link reach it like any server. Every
// change a sync makes arrives as a job on this window's thread, like an agent's call, so the
// person's own edit path is untouched; others' cursors show through the agents' presence.

/* === Imports === */

// Standard Library Imports
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

// Third Party Imports
use gpui_kit::{Context, Task, Window};
use kastalia_engine::Host;
use kastalia_engine::sync::sharing::{self, graphs_on};
use kastalia_engine::sync::{Presence, Replica, ReplicaOptions, Role, ServerAddress, Status};
use kastalia_server::SharedGraph;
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

/// How often a graph shared from here takes in people who joined.
const SETTLE_EVERY: Duration = Duration::from_secs(15);

/* === Structs === */

/// The window's sharing: the tunnel to this device's server, what it shares and what it follows.
#[derive(Default)]
pub(crate) struct Peers {
    tunnel: Option<Tunnel>,
    opening: Option<Task<()>>,
    shared: Option<SharedGraph>,

    /// The open graph's id while this device shares it.
    pub(crate) hosting: Option<kastalia_domain::NodeId>,

    links: Vec<Following>,

    /// Who else is here now, by device.
    pub(crate) here: Vec<Presence>,

    tasks: Vec<Task<()>>,
}

struct Following {
    id: i64,
    remote: kastalia_registry::Remote,
    role: Option<Role>,
    status: Status,
    replica: Option<Replica>,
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
        self.hosting = None;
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

    /// Whether the open graph has company: shared from here, or followed on a server.
    pub(crate) fn is_shared(&self) -> bool {
        self.hosting.is_some() || !self.links.is_empty()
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

impl Outliner {
    /// Starts sharing or following for the graph just opened, as its sync state says.
    pub(crate) fn connect_peers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.peers.stop();
        if cfg!(test) || std::env::var_os(DISABLE).is_some() {
            return;
        }
        if self.workspace.store().is_hosting() {
            self.host_open_graph(window, cx);
            return;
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
        if let Err(error) = self.workspace.start_hosting() {
            self.share.attempt.error = Some(format!("Cannot share this graph: {error}"));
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
            self.share.attempt.error = Some(error.to_string());
        }
        cx.notify();
    }

    /// Serves the open graph from this device's server, under the person's own account.
    fn host_open_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.try_host_open_graph(window, cx) {
            self.status = Some(format!("Cannot share from this device: {error}").into());
        }
    }

    fn try_host_open_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        crate::policy::get().share()?;
        let Some(database) = self.workspace.path().map(Path::to_path_buf) else { return Ok(()) };
        let embedded = embedded(&self.data_dir, &self.library())?;
        let owner = self.this_device().ok_or("This device's server is not running.")?;
        let graph = self.workspace.store().graph_id();
        let host = self.pump_sync_jobs(window, cx);
        let shared = embedded.server.share_graph(graph, &self.graph_name, &database, host).map_err(|error| error.to_string())?;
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
        self.keep_members(owner, graph, window, cx);
        self.open_tunnel(cx)
    }

    /// Signs the first member list of a graph shared from here, then takes in whoever joined now and
    /// then and tells the server what they are called.
    fn keep_members(&mut self, owner: ServerSession, graph: kastalia_domain::NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(runtime) = runtime() else { return };
        let (name, me) = (self.graph_name.clone(), self.display_name());
        self.peers.tasks.push(cx.spawn_in(window, async move |this, cx| {
            let mut published = false;
            loop {
                let (owner, name, me) = (owner.clone(), name.clone(), me.clone());
                let names = runtime.spawn(async move { members_of(&owner, &graph.to_string(), &name, &me).await }).await;
                match names.map_err(|error| error.to_string()).and_then(|names| names.map_err(crate::connect::refusal)) {
                    Ok(names) => {
                        let shown = this.update_in(cx, |this, window, cx| {
                            if let Ok(embedded) = embedded(&this.data_dir, &this.library()) {
                                embedded.server.set_names(names);
                            }
                            if !published {
                                this.load_people(window, cx);
                            }
                        });
                        published = true;
                        if shown.is_err() {
                            break;
                        }
                    }
                    Err(error) => tracing::warn!(%error, "cannot read who a graph shared from here is shared with"),
                }
                cx.background_executor().timer(SETTLE_EVERY).await;
            }
        }));
    }

    /// Opens the tunnel to this device's server, once: its key, its relay, and the server's routes.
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
        if !self.peers.is_shared() {
            return;
        }
        let page = self.shown_page();
        let block = self.editing;
        let page = page.or_else(|| block.and_then(|block| self.workspace.read(|graph| graph.page_of(block))));
        for replica in self.peers.links.iter().filter_map(|l| l.replica.as_ref()) {
            replica.present(page, block);
        }
        if let Some(graph) = self.peers.hosting
            && let Ok(embedded) = embedded(&self.data_dir, &self.library())
        {
            embedded.server.sync().present_local(graph, &self.display_name(), page, block);
        }
    }

    /// The name others see for this person.
    pub(crate) fn display_name(&self) -> String {
        self.settings.name.clone().filter(|name| !name.trim().is_empty()).unwrap_or_else(system_user)
    }

    /// The name others see for this device, such as "Dana's PC".
    fn host_name(&self) -> String {
        format!("{}'s PC", self.display_name())
    }

    /// The sharing state of the open graph for the top bar: one line, and per server link how long
    /// ago it last synced and what it exchanged, for the tooltip.
    pub(crate) fn sync_report(&self) -> Option<SyncReport> {
        if self.peers.hosting.is_some() {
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
                let title = format!("{} ({})", link.remote.host(), link.remote.who());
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

/// What to call everyone on `graph`, which `owner` shares from this device under `name` as `me`. The
/// first call signs its member list.
async fn members_of(
    owner: &ServerSession, graph: &str, name: &str, me: &str,
) -> kastalia_engine::Result<std::collections::HashMap<String, String>> {
    let (address, identity) = (owner.address(), &owner.identity);
    if graphs_on(&address, identity).await?.iter().all(|listed| listed.id != graph || listed.version == 0) {
        sharing::publish(&address, identity, graph, name, me).await?;
    }
    Ok(sharing::settle(&address, identity, graph, None, &[]).await?.names())
}

/// The person's account name, as the system knows it.
fn system_user() -> String {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .ok()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "Someone".into())
}
