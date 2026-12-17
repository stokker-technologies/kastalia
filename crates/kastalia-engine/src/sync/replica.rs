/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A joined graph's side of sync. [`join`] redeems an invite and builds the local replica from the
// host's snapshot; [`join_server`] does the same for a graph a `kastalia-server` hosts for the
// signed-in account. A [`Replica`] then keeps it in step while the app runs: it follows the host's
// live stream, applies what the host sequences through the graph's owner, pushes the outbox when
// the local log changes, moves attached files both ways, and reconnects with backoff, saying what
// it is doing in its [`Status`]. Edits made offline wait in the outbox.

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

// Third Party Imports
use kastalia_protocol::sync::v1::{self as pb, sync_service_client::SyncServiceClient};
use kastalia_transport::web::{ServerAddress, Transport, peer_transport, server_transport};
use kastalia_transport::{EndpointAddr, MAX_MESSAGE, Peer};
use tokio::sync::{broadcast, mpsc, watch};
use tokio::task::JoinHandle;
use tokio_stream::StreamExt as _;

// Local Imports
use crate::error::{Error, Result};
use crate::host::{Access, Host, Outcome};
use crate::sync::convert::{attached_hash, envelope_from_pb, envelope_to_pb, role_from_pb, snapshot_envelopes};
use crate::sync::service::{Presence, presence_from_pb};
use crate::sync::{Invite, PRINCIPAL, Role};
use kastalia_blobs::{BlobStore, Folder};
use kastalia_domain::NodeId;
use kastalia_runtime::{Workspace, files_folder};
use kastalia_storage::{Envelope, Log};

/* === Constants === */

/// How often the replica looks for local edits to push.
const POLL: Duration = Duration::from_millis(40);

/// The most operations one push carries.
const BATCH: usize = 500;

/// The longest wait between attempts to reach the host.
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// The database file in a joined graph's folder.
const DATABASE: &str = "graph.db";

/// The sync state keys that record a replica's host: its key, its relay and direct addresses, its
/// name, and the role it granted.
pub const REMOTE_KEY: &str = "remote";
pub const ADDRESSES_KEY: &str = "remote_addresses";
pub const HOST_NAME_KEY: &str = "remote_host_name";
pub const ROLE_KEY: &str = "remote_role";

/// The sync state key that records the URL of the server a replica follows, instead of a peer.
pub const SERVER_KEY: &str = "remote_server";

/* === Type Aliases === */

type Client = SyncServiceClient<Transport>;

/* === Structs === */

/// What a joined graph needs to follow its host.
#[derive(Clone, Debug)]
pub struct ReplicaOptions {
    pub graph: NodeId,
    pub upstream: Upstream,

    /// The replica's database, whose log is watched for local edits.
    pub database: PathBuf,
}

/// The outcome of [`join`].
#[derive(Clone, Debug)]
pub struct Joined {
    pub graph: NodeId,
    pub graph_name: String,
    pub host_name: String,
    pub role: Role,
    pub database: PathBuf,
}

/// A running replica; dropping it stops syncing.
pub struct Replica {
    status: watch::Receiver<Status>,
    presence: broadcast::Sender<Presence>,
    here: mpsc::UnboundedSender<(Option<NodeId>, Option<NodeId>)>,
    task: JoinHandle<()>,
}

/* === Enums === */

/// Who sequences a replica's graph: a peer hosting it from their PC, or a server.
#[derive(Clone)]
pub enum Upstream {
    Peer { peer: Arc<Peer>, host: EndpointAddr },
    Server(ServerAddress),
}

/// What a replica is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,

    /// Following the host live.
    Online {
        host_name: String,
        role: Role,
        unsent: bool,
    },

    /// The host cannot be reached; edits wait in the outbox. Retries on its own.
    Waiting {
        host_name: String,
        reason: String,
    },

    /// The host refused this device, such as after its invite was revoked. Does not retry.
    Refused {
        reason: String,
    },
}

/* === Implementations === */

impl Replica {
    /// Starts following the host. `host` is the job queue to the local graph's owner.
    pub fn start(host: Host, options: ReplicaOptions, host_name: &str) -> Self {
        let (status_sender, status) = watch::channel(Status::Connecting);
        let presence = broadcast::channel(256).0;
        let (here, places) = mpsc::unbounded_channel();
        let task = tokio::spawn(follow(host, options, host_name.to_owned(), status_sender, presence.clone(), places));
        Self { status, presence, here, task }
    }

    /// What the replica is doing now, and as it changes.
    pub fn status(&self) -> watch::Receiver<Status> {
        self.status.clone()
    }

    /// Where the other participants are, as it changes.
    pub fn presence(&self) -> broadcast::Receiver<Presence> {
        self.presence.subscribe()
    }

    /// Tells the others where this person is.
    pub fn present(&self, page: Option<NodeId>, block: Option<NodeId>) {
        let _ = self.here.send((page, block));
    }
}

impl Drop for Replica {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Upstream {
    async fn client(&self) -> Result<Client> {
        match self {
            Self::Peer { peer, host } => peer_client(peer, host.clone()).await,
            Self::Server(server) => server_client(server),
        }
    }
}

impl std::fmt::Debug for Upstream {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Peer { host, .. } => formatter.debug_struct("Peer").field("host", &host.id).finish(),
            Self::Server(server) => formatter.debug_struct("Server").field("url", &server.url).finish(),
        }
    }
}

impl Status {
    /// A short line for the window, such as "Waiting for Dana's PC".
    pub fn describe(&self) -> String {
        match self {
            Self::Connecting => "Connecting".into(),
            Self::Online { unsent: true, .. } => "Syncing".into(),
            Self::Online { .. } => "Synced".into(),
            Self::Waiting { host_name, .. } if !host_name.is_empty() => format!("Waiting for {host_name}"),
            Self::Waiting { .. } => "Waiting for the host".into(),
            Self::Refused { .. } => "No longer shared with you".into(),
        }
    }
}

/* === Public Functions === */

/// Redeems `invite` as `name` and builds the replica in `folder` (as `graph.db` and `files`) from
/// the host's snapshot, with the attached files it references. The folder must not hold a graph.
pub async fn join(peer: &Peer, invite: &Invite, name: &str, folder: &Path) -> Result<Joined> {
    let database = folder.join(DATABASE);
    if database.exists() {
        return Err(Error::Invalid(format!("{} already holds a graph", folder.display())));
    }
    let mut client = peer_client(peer, invite.host.clone()).await?;
    let graph = invite.graph.to_string();
    let joined = client
        .join(pb::JoinRequest {
            graph: graph.clone(),
            invite: invite.id.clone(),
            secret: invite.secret.clone(),
            name: name.to_owned(),
        })
        .await
        .map_err(status)?
        .into_inner();
    let role = role_from_pb(joined.role).ok_or_else(|| Error::Sync("the host granted no role".into()))?;
    let values = vec![
        (REMOTE_KEY, invite.host.id.to_string()),
        (ADDRESSES_KEY, addresses(&invite.host)),
        (HOST_NAME_KEY, joined.host_name.clone()),
        (ROLE_KEY, role.as_str().to_owned()),
    ];
    let id = invite.graph;
    build(&mut client, id, &database, values).await?;
    Ok(Joined {
        graph: id,
        graph_name: joined.graph_name,
        host_name: joined.host_name,
        role,
        database,
    })
}

/// Builds the replica of `graph`, which a `kastalia-server` hosts for the signed-in account, in
/// `folder` (as `graph.db` and `files`) from the server's snapshot. The folder must not hold a graph.
pub async fn join_server(server: &ServerAddress, graph: NodeId, folder: &Path) -> Result<Joined> {
    let database = folder.join(DATABASE);
    if database.exists() {
        return Err(Error::Invalid(format!("{} already holds a graph", folder.display())));
    }
    let mut client = server_client(server)?;
    let hello = client.hello(pb::HelloRequest { graph: graph.to_string() }).await.map_err(status)?.into_inner();
    let role = role_from_pb(hello.role).ok_or_else(|| Error::Sync("the server granted no role".into()))?;
    let values = vec![(SERVER_KEY, server.url.clone()), (HOST_NAME_KEY, hello.host_name.clone()), (ROLE_KEY, role.as_str().to_owned())];
    build(&mut client, graph, &database, values).await?;
    Ok(Joined {
        graph,
        graph_name: hello.graph_name,
        host_name: hello.host_name,
        role,
        database,
    })
}

/// The URL of the server a replica follows, from its sync state; `None` for one that follows a
/// peer or nothing.
pub fn server_url(store: &kastalia_storage::Store) -> Option<String> {
    store.sync_value(SERVER_KEY).ok().flatten().filter(|url| !url.is_empty())
}

/// Where a replica's host is, from its sync state; `None` for a graph that follows no host.
pub fn host_address(store: &kastalia_storage::Store) -> Option<EndpointAddr> {
    let host = store.sync_value(REMOTE_KEY).ok().flatten()?;
    let addresses = store.sync_value(ADDRESSES_KEY).ok().flatten().unwrap_or_default();
    parse_address(&host, &addresses)
}

/// The relay URLs and direct addresses of `addr`, space-separated.
pub fn addresses(addr: &EndpointAddr) -> String {
    addr.relay_urls().map(ToString::to_string).chain(addr.ip_addrs().map(ToString::to_string)).collect::<Vec<_>>().join(" ")
}

/// A host's address from its key and the addresses [`addresses`] wrote.
pub fn parse_address(host: &str, addresses: &str) -> Option<EndpointAddr> {
    use kastalia_transport::{RelayUrl, TransportAddr};
    let id: kastalia_transport::EndpointId = host.parse().ok()?;
    let addrs = addresses.split_whitespace().filter_map(|text| match text.parse() {
        Ok(ip) => Some(TransportAddr::Ip(ip)),
        Err(_) => text.parse::<RelayUrl>().ok().map(TransportAddr::Relay),
    });
    Some(EndpointAddr::from_parts(id, addrs))
}

/* === Private Functions === */

/// Writes a new replica of `graph` at `database` from the host's snapshot and the files it
/// references, with the sync state `values` that say whom it follows.
async fn build(client: &mut Client, graph: NodeId, database: &Path, values: Vec<(&'static str, String)>) -> Result<()> {
    let id = graph.to_string();
    let snapshot = client.get_snapshot(pb::GetSnapshotRequest { graph: id.clone() }).await.map_err(status)?.into_inner();
    let hashes: BTreeSet<String> = snapshot.ops.iter().filter_map(attached_hash).collect();
    let files = Folder::open(files_folder(database))?;
    for hash in hashes {
        fetch_blob(client, &id, &files, &hash).await?;
    }
    let head = snapshot.head;
    let envelopes = snapshot_envelopes(graph, head, snapshot.ops);
    let target = database.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<()> {
        std::fs::create_dir_all(target.parent().unwrap_or(Path::new(".")))?;
        let mut workspace = Workspace::open(&target)?;
        workspace.store_mut().adopt_graph_id(graph)?;
        workspace.apply_remote(&envelopes)?;
        workspace.store_mut().advance(head)?;
        let store = workspace.store_mut();
        for (key, value) in &values {
            store.set_sync_value(key, value)?;
        }
        workspace.close()?;
        Ok(())
    })
    .await
    .map_err(|error| Error::Sync(error.to_string()))?
}

async fn peer_client(peer: &Peer, host: EndpointAddr) -> Result<Client> {
    let channel = peer.channel(host).await.map_err(|error| Error::Sync(error.to_string()))?;
    Ok(sized(SyncServiceClient::new(peer_transport(channel))))
}

fn server_client(server: &ServerAddress) -> Result<Client> {
    let (transport, origin) = server_transport(server).map_err(|error| Error::Invalid(error.to_string()))?;
    Ok(sized(SyncServiceClient::with_origin(transport, origin)))
}

fn sized(client: Client) -> Client {
    client.max_decoding_message_size(MAX_MESSAGE).max_encoding_message_size(MAX_MESSAGE)
}

fn status(status: tonic::Status) -> Error {
    match status.code() {
        tonic::Code::PermissionDenied | tonic::Code::Unauthenticated | tonic::Code::NotFound => Error::Denied(status.message().to_owned()),
        _ => Error::Sync(status.message().to_owned()),
    }
}

async fn fetch_blob(client: &mut Client, graph: &str, files: &Folder, hash: &str) -> Result<()> {
    if files.has(hash)? {
        return Ok(());
    }
    let data = client
        .get_blob(pb::GetBlobRequest {
            graph: graph.to_owned(),
            hash: hash.to_owned(),
        })
        .await
        .map_err(status)?
        .into_inner()
        .data;
    let stored = files.put(&data)?;
    if stored != hash {
        return Err(Error::Sync(format!("the host sent other bytes for file {hash}")));
    }
    Ok(())
}

/// Runs `call` on the local graph's owner.
async fn run<R: Send + 'static>(host: &Host, call: impl for<'w> FnOnce(&mut crate::Graph<'w>) -> Result<R> + Send + 'static) -> Result<R> {
    match host.run(PRINCIPAL.to_owned(), Access::Write, call).await {
        Some(Outcome::Ran(result)) => result,
        Some(Outcome::Declined) | None => Err(Error::Sync("the graph was closed".into())),
    }
}

/// The replica's whole life: sessions with the host, with backoff between them.
async fn follow(
    host: Host, options: ReplicaOptions, host_name: String, status: watch::Sender<Status>, presence: broadcast::Sender<Presence>,
    mut places: mpsc::UnboundedReceiver<(Option<NodeId>, Option<NodeId>)>,
) {
    let mut backoff = Duration::from_millis(500);
    let mut host_name = host_name;
    loop {
        status.send_replace(Status::Connecting);
        let outcome = session(&host, &options, &mut host_name, &status, &presence, &mut places).await;
        match outcome {
            Err(Error::Denied(reason)) => {
                status.send_replace(Status::Refused { reason });
                return;
            }
            Err(error) => {
                tracing::debug!(%error, "sync session ended");
                status.send_replace(Status::Waiting {
                    host_name: host_name.clone(),
                    reason: error.to_string(),
                });
            }
            Ok(()) => return,
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

/// One connection to the host: catch up, then follow the stream and push local edits until either
/// side drops.
async fn session(
    host: &Host, options: &ReplicaOptions, host_name: &mut String, status: &watch::Sender<Status>, presence: &broadcast::Sender<Presence>,
    places: &mut mpsc::UnboundedReceiver<(Option<NodeId>, Option<NodeId>)>,
) -> Result<()> {
    let graph = options.graph.to_string();
    let mut client = options.upstream.client().await?;
    let hello = client.hello(pb::HelloRequest { graph: graph.clone() }).await.map_err(status_error)?.into_inner();
    let role = role_from_pb(hello.role).unwrap_or(Role::Viewer);
    hello.host_name.clone_into(host_name);
    let files = Folder::open(files_folder(&options.database))?;
    let log = Log::open(&options.database)?;

    // Push What Waited Offline First, So the Stream Brings It Back Acknowledged.
    push(&mut client, host, &graph, &files, role).await?;
    let cursor = run(host, |graph| Ok(graph.workspace_mut()?.store().cursor()?)).await?;
    let mut stream =
        client.subscribe(pb::SubscribeRequest { graph: graph.clone(), after: cursor }).await.map_err(status_error)?.into_inner();
    let unsent = log.has_unsent()?;
    status.send_replace(Status::Online {
        host_name: host_name.clone(),
        role,
        unsent,
    });
    let mut version = log.data_version()?;
    let mut ticker = tokio::time::interval(POLL);
    loop {
        tokio::select! {
            event = stream.next() => {
                let Some(event) = event else { return Err(Error::Sync("the host ended the stream".into())) };
                match event.map_err(status_error)?.event {
                    Some(pb::subscribe_response::Event::Operations(operations)) => {
                        let envelopes: Vec<Envelope> = operations.ops.into_iter().filter_map(envelope_from_pb).collect();
                        let hashes: BTreeSet<String> = envelopes.iter().filter_map(|envelope| attached_hash(&envelope.op)).collect();
                        for hash in hashes {
                            fetch_blob(&mut client, &graph, &files, &hash).await?;
                        }
                        run(host, move |graph| Ok(graph.workspace_mut()?.apply_remote(&envelopes)?)).await?;
                    }
                    Some(pb::subscribe_response::Event::Presence(event)) => {
                        let _ = presence.send(presence_from_pb(event));
                    }
                    None => {}
                }
            }
            place = places.recv() => {
                let Some((page, block)) = place else { return Ok(()) };
                let request = pb::PresentRequest {
                    graph: graph.clone(),
                    page: page.map(|page| page.to_string()).unwrap_or_default(),
                    block: block.map(|block| block.to_string()).unwrap_or_default(),
                };
                client.present(request).await.map_err(status_error)?;
            }
            _ = ticker.tick() => {
                let now = log.data_version()?;
                if now == version {
                    continue;
                }
                version = now;
                if log.has_unsent()? {
                    status.send_replace(Status::Online { host_name: host_name.clone(), role, unsent: true });
                    push(&mut client, host, &graph, &files, role).await?;
                } else if matches!(&*status.borrow(), Status::Online { unsent: true, .. }) {
                    status.send_replace(Status::Online { host_name: host_name.clone(), role, unsent: false });
                }
            }
        }
    }
}

/// Sends the outbox in batches, uploading the files it attaches first, and records the host's
/// sequence numbers. A viewer has nothing to send.
async fn push(client: &mut Client, host: &Host, graph: &str, files: &Folder, role: Role) -> Result<()> {
    if !role.can_edit() {
        return Ok(());
    }
    loop {
        let unsent = run(host, |graph| Ok(graph.workspace_mut()?.store().unsent(BATCH)?)).await?;
        if unsent.is_empty() {
            return Ok(());
        }
        for hash in unsent.iter().filter_map(|envelope| attached_hash(&envelope.op)).collect::<BTreeSet<_>>() {
            if let Ok(data) = files.get(&hash) {
                client.put_blob(pb::PutBlobRequest { graph: graph.to_owned(), data }).await.map_err(status_error)?;
            }
        }
        let request = pb::PushRequest {
            graph: graph.to_owned(),
            ops: unsent.iter().map(envelope_to_pb).collect(),
        };
        let acks = client.push(request).await.map_err(status_error)?.into_inner().acks;
        let acks: Vec<(NodeId, i64, i64)> = acks
            .into_iter()
            .filter(|ack| ack.seq > 0)
            .filter_map(|ack| Some((NodeId::parse(&ack.device)?, ack.counter, ack.seq)))
            .collect();
        let sent = unsent.len();
        run(host, move |graph| Ok(graph.workspace_mut()?.acknowledge(&acks)?)).await?;
        if sent < BATCH {
            return Ok(());
        }
    }
}

fn status_error(status: tonic::Status) -> Error {
    self::status(status)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_addresses_round_trip() {
        let key = kastalia_transport::SecretKey::generate();
        let addr = EndpointAddr::new(key.public()).with_ip_addr("10.0.0.2:5000".parse().unwrap());
        assert_eq!(parse_address(&key.public().to_string(), &addresses(&addr)), Some(addr));
    }
}
