/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A joined graph's side of sync. [`join_server`] builds the local replica of a graph a
// `kastalia-server` hosts for the signed-in account from the server's log. A [`Replica`] then keeps it in step while the app runs: it follows the host's
// live stream, applies what the host sequences through the graph's owner, pushes the outbox when
// the local log changes, moves attached files both ways, and reconnects with backoff, saying what
// it is doing in its [`Status`]. Edits made offline wait in the outbox.

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

// Third Party Imports
use kastalia_protocol::sync::v1::{self as pb, sync_service_client::SyncServiceClient};
use kastalia_transport::MAX_MESSAGE;
use kastalia_transport::web::{ServerAddress, Transport, server_transport};
use tokio::sync::{broadcast, watch};
use tokio::task::JoinHandle;
use tokio_stream::StreamExt as _;

// Local Imports
use crate::error::{Error, Result};
use crate::host::{Access, Host, Outcome};
use crate::sync::convert::{attached_hash, envelope_from_pb, envelope_to_pb, role_from_pb};
use crate::sync::service::{Presence, presence_from_pb};
use crate::sync::{PRINCIPAL, Role};
use kastalia_blobs::{BlobStore, Folder};
use kastalia_domain::NodeId;
use kastalia_runtime::{Workspace, files_folder};
use kastalia_storage::{Envelope, Log};

/* === Constants === */

/// The most operations one push carries.
const BATCH: usize = 500;

/// The most attached files fetched from the host at once.
const FETCHES: usize = 4;

/// The longest wait between attempts to reach the host.
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// The database file in a joined graph's folder.
const DATABASE: &str = "graph.db";

/// The sync state keys that record a replica's server: its name and the role it granted.
pub const HOST_NAME_KEY: &str = "remote_host_name";
pub const ROLE_KEY: &str = "remote_role";

/// The sync state key that records the URL of the server a replica follows.
pub const SERVER_KEY: &str = "remote_server";

/* === Type Aliases === */

type Client = SyncServiceClient<Transport>;

/* === Structs === */

/// What a joined graph needs to follow its host.
#[derive(Clone, Debug)]
pub struct ReplicaOptions {
    pub graph: NodeId,
    pub server: ServerAddress,

    /// The replica's database, whose log is watched for local edits.
    pub database: PathBuf,
}

/// The outcome of [`join_server`].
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

    /// Where this person is now; only the latest place matters, so a slow host never queues old ones.
    here: watch::Sender<Place>,
    task: JoinHandle<()>,
}

/// A page and block someone is at.
type Place = (Option<NodeId>, Option<NodeId>);

/* === Enums === */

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
        let (here, places) = watch::channel((None, None));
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
        self.here.send_replace((page, block));
    }
}

impl Drop for Replica {
    fn drop(&mut self) {
        self.task.abort();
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

/// Builds the replica of `graph`, which a `kastalia-server` hosts for the signed-in account, in
/// `folder` (as `graph.db` and `files`) from the server's log. The folder must not hold a graph.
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

/// Whether a local graph can be published to a server: it has never synced with one, nor been
/// shared from this PC, so every change it holds is still unsent and uploads as it is. Returns
/// the graph's id, which the server adopts.
pub fn publishable(store: &kastalia_storage::Store) -> Result<NodeId> {
    if store.is_hosting() || server_url(store).is_some() || store.cursor()? > 0 {
        return Err(Error::Invalid("this graph has synced before, so it cannot be published as it is; publish a new graph instead".into()));
    }
    Ok(store.graph_id())
}

/// The sync state that makes a published graph follow `server`, which now hosts `graph` under the
/// same id: the server's url and name and the role it grants. Written to the graph's store, it
/// makes the graph a replica whose unsent changes upload on its first connection.
pub async fn follow_state(server: &ServerAddress, graph: NodeId) -> Result<Vec<(&'static str, String)>> {
    let mut client = server_client(server)?;
    let hello = client.hello(pb::HelloRequest { graph: graph.to_string() }).await.map_err(hello_status)?.into_inner();
    let role = role_from_pb(hello.role).ok_or_else(|| Error::Sync("the server granted no role".into()))?;
    Ok(vec![(SERVER_KEY, server.url.clone()), (HOST_NAME_KEY, hello.host_name), (ROLE_KEY, role.as_str().to_owned())])
}

/// Reads whether the closed graph at `database` can be published; see [`publishable`].
pub fn publishable_at(database: &Path) -> Result<NodeId> {
    publishable(&kastalia_storage::Store::open_read_only(database)?)
}

/// Writes the sync state `values` into the closed graph at `database`.
pub fn set_follow_state(database: &Path, values: &[(&'static str, String)]) -> Result<()> {
    let mut workspace = Workspace::open(database)?;
    let store = workspace.store_mut();
    for (key, value) in values {
        store.set_sync_value(key, value)?;
    }
    workspace.close()?;
    Ok(())
}

/// The URL of the server a replica follows, from its sync state; `None` for a graph that follows
/// none.
pub fn server_url(store: &kastalia_storage::Store) -> Option<String> {
    store.sync_value(SERVER_KEY).ok().flatten().filter(|url| !url.is_empty())
}

/* === Private Functions === */

/// Writes a new replica of `graph` at `database` from the host's log and the files it
/// references, with the sync state `values` that say whom it follows.
async fn build(client: &mut Client, graph: NodeId, database: &Path, values: Vec<(&'static str, String)>) -> Result<()> {
    // Keep the workspace and its executor on a blocking thread, including failed joins.
    let target = database.to_path_buf();
    let mut client = client.clone();
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let id = graph.to_string();
        std::fs::create_dir_all(target.parent().unwrap_or(Path::new(".")))?;
        let files = Folder::open(files_folder(&target))?;
        let mut workspace = Workspace::open(&target)?;
        workspace.store_mut().adopt_graph_id(graph)?;
        for (key, value) in &values {
            workspace.store_mut().set_sync_value(key, value)?;
        }
        let mut after = 0;
        loop {
            let page = handle
                .block_on(client.pull(pb::PullRequest {
                    graph: id.clone(),
                    after,
                    limit: BATCH as u32,
                }))
                .map_err(status)?
                .into_inner();
            let envelopes = sequenced(page.ops)?;
            let hashes = envelopes.iter().filter_map(|e| attached_hash(&e.op)).collect();
            handle.block_on(fetch_blobs(&client, &id, &files, hashes))?;
            workspace.apply_remote(&envelopes)?;
            let cursor = workspace.store().cursor()?;
            if cursor >= page.head {
                break;
            }
            if cursor <= after {
                return Err(Error::Sync("gap in bootstrap receipts".into()));
            }
            after = cursor;
        }
        workspace.close()?;
        Ok(())
    })
    .await
    .map_err(|e| Error::Sync(e.to_string()))?
}

fn server_client(server: &ServerAddress) -> Result<Client> {
    let (transport, origin) = server_transport(server).map_err(|error| Error::Invalid(error.to_string()))?;
    Ok(sized(SyncServiceClient::with_origin(transport, origin)))
}

fn sized(client: Client) -> Client {
    client.max_decoding_message_size(MAX_MESSAGE).max_encoding_message_size(MAX_MESSAGE)
}

/// A failed call to the host. Only a refusal of this device ends sync for good: everything else,
/// a file the host lacks included, is retried.
fn status(status: tonic::Status) -> Error {
    match status.code() {
        tonic::Code::PermissionDenied | tonic::Code::Unauthenticated => Error::Denied(status.message().to_owned()),
        _ => Error::Sync(status.message().to_owned()),
    }
}

/// A failed hello: a graph the host does not know, or no longer shares, is refused too.
fn hello_status(status: tonic::Status) -> Error {
    match status.code() {
        tonic::Code::NotFound => Error::Denied(status.message().to_owned()),
        _ => self::status(status),
    }
}

/// Fetches the attached files in `hashes` that `files` lacks, [`FETCHES`] at a time, checking each
/// against its hash.
async fn fetch_blobs(client: &Client, graph: &str, files: &Folder, hashes: BTreeSet<String>) -> Result<()> {
    let mut fetching = tokio::task::JoinSet::new();
    for hash in hashes {
        if files.has(&hash)? {
            continue;
        }
        if fetching.len() >= FETCHES
            && let Some(done) = fetching.join_next().await
        {
            done.map_err(|error| Error::Sync(error.to_string()))??;
        }
        let (mut client, graph, files) = (client.clone(), graph.to_owned(), files.clone());
        fetching.spawn(async move {
            let data = client.get_blob(pb::GetBlobRequest { graph, hash: hash.clone() }).await.map_err(status)?.into_inner().data;
            match files.put(&data)? == hash {
                true => Ok(()),
                false => Err(Error::Sync(format!("the host sent other bytes for file {hash}"))),
            }
        });
    }
    while let Some(done) = fetching.join_next().await {
        done.map_err(|error| Error::Sync(error.to_string()))??;
    }
    Ok(())
}

/// The operations of a page of the host's sequenced log. A malformed one, or one without its
/// sequence number, refuses the whole page, so the replica never logs it as its own outbox.
fn sequenced(ops: Vec<pb::Envelope>) -> Result<Vec<Envelope>> {
    ops.into_iter()
        .map(|op| {
            envelope_from_pb(op)
                .filter(|envelope| envelope.server_seq.is_some())
                .ok_or_else(|| Error::Sync("the host sent a malformed operation".into()))
        })
        .collect()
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
    mut places: watch::Receiver<Place>,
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
    places: &mut watch::Receiver<Place>,
) -> Result<()> {
    let graph = options.graph.to_string();
    let mut client = server_client(&options.server)?;
    let hello = client.hello(pb::HelloRequest { graph: graph.clone() }).await.map_err(hello_status)?.into_inner();
    let role = role_from_pb(hello.role).unwrap_or(Role::Viewer);
    hello.host_name.clone_into(host_name);
    let files = Folder::open(files_folder(&options.database))?;
    let log = Log::open(&options.database)?;
    // Local Edits Wake the Replica Through the Host's Change Signal, Which Also Sees Commits From the App's Own Connection.
    host.follow(&options.database)?;
    let mut changes = host.subscribe();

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
    let mut retry = tokio::time::interval(Duration::from_secs(10));
    loop {
        tokio::select! {
            _ = retry.tick() => {
                run(host, |graph| Ok(graph.workspace_mut()?.apply_remote(&[])?)).await?;
                if log.has_unsent()? { push(&mut client, host, &graph, &files, role).await?; }
            }
            event = stream.next() => {
                let Some(event) = event else { return Err(Error::Sync("the host ended the stream".into())) };
                match event.map_err(status_error)?.event {
                    Some(pb::subscribe_response::Event::Operations(operations)) => {
                        let envelopes = sequenced(operations.ops)?;
                        let hashes: BTreeSet<String> = envelopes.iter().filter_map(|envelope| attached_hash(&envelope.op)).collect();
                        fetch_blobs(&client, &graph, &files, hashes).await?;
                        run(host, move |graph| Ok(graph.workspace_mut()?.apply_remote(&envelopes)?)).await?;
                    }
                    Some(pb::subscribe_response::Event::Presence(event)) => {
                        let _ = presence.send(presence_from_pb(event));
                    }
                    None => {}
                }
            }
            changed = places.changed() => {
                if changed.is_err() {
                    return Ok(());
                }
                let (page, block) = *places.borrow_and_update();
                let request = pb::PresentRequest {
                    graph: graph.clone(),
                    page: page.map(|page| page.to_string()).unwrap_or_default(),
                    block: block.map(|block| block.to_string()).unwrap_or_default(),
                };
                client.present(request).await.map_err(status_error)?;
            }
            changed = changes.changed() => {
                if changed.is_err() {
                    return Ok(());
                }
                changes.mark_unchanged();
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
    let mut after = 0;
    loop {
        let (unsent, last) = run(host, move |graph| Ok(graph.workspace_mut()?.store().unsent_after(after, BATCH)?)).await?;
        after = last;
        if unsent.is_empty() {
            return Ok(());
        }
        // An Operation Never Goes Out Without Its File: a File That Cannot Be Read Here Holds the Outbox.
        for hash in unsent.iter().filter_map(|envelope| attached_hash(&envelope.op)).collect::<BTreeSet<_>>() {
            let data = files.get(&hash)?;
            client.put_blob(pb::PutBlobRequest { graph: graph.to_owned(), data }).await.map_err(status_error)?;
        }
        let request = pb::PushRequest {
            graph: graph.to_owned(),
            ops: unsent.iter().map(envelope_to_pb).collect(),
        };
        let acks = client.push(request).await.map_err(status_error)?.into_inner().acks;
        let sent = unsent.len();
        // A future operation stays pending. Store the other receipts before retrying.
        let acks: Vec<(NodeId, i64, i64)> = acks
            .into_iter()
            .filter(|ack| ack.seq > 0)
            .filter_map(|ack| Some((NodeId::parse(&ack.device)?, ack.counter, ack.seq)))
            .collect();
        if !acks.is_empty() {
            run(host, move |graph| Ok(graph.workspace_mut()?.acknowledge(&acks)?)).await?;
        }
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
    fn a_page_with_a_malformed_or_unsequenced_operation_is_refused() {
        let op = |device: String, seq: i64| pb::Envelope {
            device,
            counter: 1,
            op: Some(kastalia_protocol::model::v1::Op::default()),
            seq,
            ..pb::Envelope::default()
        };
        let device = NodeId::generate().to_string();
        assert_eq!(sequenced(vec![op(device.clone(), 7)]).unwrap()[0].server_seq, Some(7));
        assert!(sequenced(vec![op(device.clone(), 7), op("not an id".into(), 8)]).is_err());
        assert!(sequenced(vec![op(device, 0)]).is_err(), "an unsequenced operation would join the outbox");
    }

    #[test]
    fn only_a_refusal_ends_sync_for_good() {
        let denied = |error: Error| matches!(error, Error::Denied(_));
        assert!(denied(status(tonic::Status::permission_denied("revoked"))));
        assert!(denied(status(tonic::Status::unauthenticated("signed out"))));
        assert!(!denied(status(tonic::Status::not_found("no such file"))), "a missing file is retried");
        assert!(!denied(status(tonic::Status::unavailable("restarting"))));
        assert!(denied(hello_status(tonic::Status::not_found("no such graph"))));
    }
}
