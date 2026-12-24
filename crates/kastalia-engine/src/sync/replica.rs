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
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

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
use crate::sync::account::Identity;
use crate::sync::convert::{envelope_from_pb, envelope_to_pb, role_from_pb};
use crate::sync::sealed::{self, ENCRYPTION_HEADER, MEMBERS_HEADER, Place, SEALED, Sealer};
use crate::sync::service::{Presence, presence_from_pb};
use crate::sync::sharing::{self, Pin};
use crate::sync::{PRINCIPAL, Role};
use kastalia_blobs::{BlobStore, Folder};
use kastalia_domain::NodeId;
use kastalia_runtime::{Workspace, files_folder};
use kastalia_storage::{Envelope, Log, sync::blob_hashes};

/* === Constants === */

/// The most operations one push carries.
const BATCH: usize = 500;
const RETRY: Duration = Duration::from_secs(5);
const CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// The most attached files fetched from the host at once.
const FETCHES: usize = 4;

/// The longest wait between attempts to reach the host.
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// The database file in a joined graph's folder.
const DATABASE: &str = "graph.db";

/* === Type Aliases === */

type Client = SyncServiceClient<Transport>;

/* === Structs === */

/// What a joined graph needs to follow its host.
#[derive(Clone, Debug)]
pub struct ReplicaOptions {
    /// Override the thirty-second healthy-stream check (e.g. for loopback tests).
    pub check_interval: Option<Duration>,
    pub graph: NodeId,
    pub server: ServerAddress,
    pub link: i64,
    /// Other authorized sources for missing attachments.
    pub sources: Vec<ServerAddress>,

    /// The replica's database, whose log is watched for local edits.
    pub database: PathBuf,

    /// The account and device keys, which a server that relays sealed operations requires.
    pub identity: Option<Arc<Identity>>,
}

/// A session's options with the sealer for its graph, when the server relays sealed operations.
#[derive(Clone)]
struct Link {
    options: ReplicaOptions,

    /// Swapped for a new one when the graph gains a key, such as after a member's removal.
    sealer: Option<Arc<RwLock<Arc<Sealer>>>>,
}

/// What [`open_sealed`] found for a graph whose server stores only sealed operations.
struct Opened {
    sealer: Arc<Sealer>,
    name: String,

    /// What to remember about the graph's owner and members.
    pin: Pin,
}

/// The outcome of [`join_server`].
#[derive(Clone, Debug)]
pub struct Joined {
    pub link: i64,
    pub graph: NodeId,
    pub graph_name: String,
    pub host_name: String,
    pub role: Role,
    pub database: PathBuf,
}

/// A running replica; dropping it stops syncing.
pub struct Replica {
    status: watch::Receiver<Status>,
    stats: watch::Receiver<Stats>,
    presence: broadcast::Sender<Presence>,

    /// Where this person is now; only the latest place matters, so a slow host never queues old ones.
    here: watch::Sender<Place>,
    task: JoinHandle<()>,
}

/// What a replica has exchanged with its host since it started, for showing how fresh the graph is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// When the replica last knew it held everything the host had and had sent all it could.
    pub synced_at: Option<SystemTime>,

    /// When the current connection opened, or `None` while the host is out of reach.
    pub connected_at: Option<SystemTime>,

    /// When an operation last went up, or another device's came down.
    pub sent_at: Option<SystemTime>,
    pub received_at: Option<SystemTime>,

    /// Operations the host accepted from this device, and other devices' operations applied here.
    pub sent: u64,
    pub received: u64,

    /// Attached files moved each way, and their bytes.
    pub uploaded: u64,
    pub uploaded_bytes: u64,
    pub downloaded: u64,
    pub downloaded_bytes: u64,

    /// How many times the connection was opened.
    pub connections: u64,
}

/* === Enums === */

/// What a replica is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,

    /// Following the host live.
    Online {
        host_name: String,
        role: Role,
        pending: i64,
        refusal: Option<String>,
    },

    /// The host cannot be reached; edits wait in the outbox. Retries on its own.
    Waiting {
        host_name: String,
        reason: String,
    },

    SignIn,
    /// The host refused access. Retry in case membership changes.
    Refused {
        reason: String,
    },
}

/* === Implementations === */

impl Deref for Link {
    type Target = ReplicaOptions;

    fn deref(&self) -> &ReplicaOptions {
        &self.options
    }
}

impl Link {
    fn new(options: ReplicaOptions, sealer: Option<Arc<Sealer>>) -> Self {
        Self {
            options,
            sealer: sealer.map(|sealer| Arc::new(RwLock::new(sealer))),
        }
    }

    fn sealer(&self) -> Option<Arc<Sealer>> {
        self.sealer.as_ref().map(|sealer| Arc::clone(&sealer.read().expect("sealer lock")))
    }

    fn replace_sealer(&self, next: Arc<Sealer>) {
        if let Some(sealer) = &self.sealer {
            *sealer.write().expect("sealer lock") = next;
        }
    }
}

impl Replica {
    /// Starts following the host. `host` is the job queue to the local graph's owner.
    pub fn start(host: Host, options: ReplicaOptions, host_name: &str) -> Self {
        let (status_sender, status) = watch::channel(Status::Connecting);
        let (stats_sender, stats) = watch::channel(Stats::default());
        let presence = broadcast::channel(256).0;
        let (here, places) = watch::channel((None, None));
        let task = tokio::spawn(follow(host, options, host_name.to_owned(), status_sender, stats_sender, presence.clone(), places));
        Self { status, stats, presence, here, task }
    }

    /// What the replica has exchanged with its host, and when, as it changes.
    pub fn stats(&self) -> watch::Receiver<Stats> {
        self.stats.clone()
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
    /// A short line for the current account.
    pub fn describe(&self) -> String {
        match self {
            Self::Connecting => "Connecting".into(),
            Self::Online { refusal: Some(reason), pending: 0, .. } => reason.clone(),
            Self::Online { refusal: Some(reason), pending, .. } => format!("{pending} pending. Refused: {reason}"),
            Self::Online { pending: 0, .. } => "Synced".into(),
            Self::Online { pending, .. } => format!("{pending} pending"),
            Self::Waiting { .. } => "Offline".into(),
            Self::SignIn => "Logged out".into(),
            Self::Refused { reason } => format!("Refused: {reason}"),
        }
    }
}

/* === Public Functions === */

/// Builds the replica of `graph`, which a `kastalia-server` hosts for the signed-in account, in
/// `folder` (as `graph.db` and `files`) from the server's log. The folder must not hold a graph.
/// `identity` is required when the server relays sealed operations.
pub async fn join_server(server: &ServerAddress, graph: NodeId, folder: &Path, identity: Option<Arc<Identity>>) -> Result<Joined> {
    let database = folder.join(DATABASE);
    if database.exists() {
        return Err(Error::Invalid(format!("{} already holds a graph", folder.display())));
    }
    let mut client = server_client(server)?;
    let state = hello(&mut client, server, graph).await?;
    let opened = open_sealed(server, identity.as_deref(), &state, None, &[]).await?;
    let graph_name = opened.as_ref().map_or_else(|| state.graph_name.clone(), |opened| opened.name.clone());
    let link = build(&mut client, server.clone(), &database, state.clone(), identity, opened).await?;
    Ok(Joined {
        link,
        graph,
        graph_name,
        host_name: state.host_name,
        role: state.role,
        database,
    })
}

/// Published replicas retain all originals and can follow additional servers.
pub fn publishable(store: &kastalia_storage::Store) -> Result<NodeId> {
    if store.is_hosting() {
        return Err(Error::Invalid("stop sharing from this device before publishing".into()));
    }
    Ok(store.graph_id())
}

/// The authenticated account and receipt log returned by the host.
#[derive(Clone)]
pub struct FollowState {
    server: String,
    pub account: String,
    graph: NodeId,
    generation: String,
    head: i64,
    graph_name: String,
    host_name: String,
    pub role: Role,

    /// Whether the server stores only sealed operations.
    pub sealed: bool,

    /// The server's mark of the graph's members; see [`MEMBERS_HEADER`].
    members: String,
}

impl FollowState {
    fn connect(&self, store: &mut kastalia_storage::Store, link: i64) -> Result<bool> {
        if self.graph != store.graph_id() || !store.matches_link(link, &self.server, &self.account)? {
            return Err(Error::Denied("The server, account or graph does not match this link.".into()));
        }
        Ok(store.connected(link, &self.generation, self.head, self.role.as_str(), &self.host_name)?)
    }

    pub fn install(&self, store: &mut kastalia_storage::Store) -> Result<i64> {
        if self.graph != store.graph_id() {
            return Err(Error::Invalid("the graph id changed".into()));
        }
        let link = store.add_link(&self.server, &self.account)?;
        self.connect(store, link)?;
        Ok(link)
    }
}

pub async fn follow_state(server: &ServerAddress, graph: NodeId) -> Result<FollowState> {
    hello(&mut server_client(server)?, server, graph).await
}

async fn hello(client: &mut Client, server: &ServerAddress, graph: NodeId) -> Result<FollowState> {
    let response = timed(client.hello(pb::HelloRequest { graph: graph.to_string() })).await.map_err(hello_status)?;
    let header = |key: &'static str| {
        response
            .metadata()
            .get(key)
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| Error::Denied("Upgrade the server to sync this graph.".into()))
    };
    let account = header("kastalia-account")?;
    let generation = header("kastalia-generation")?;
    let sealed = response.metadata().get(ENCRYPTION_HEADER).and_then(|value| value.to_str().ok()) == Some(SEALED);
    let members = header(MEMBERS_HEADER).unwrap_or_default();
    let hello = response.into_inner();
    let role = role_from_pb(hello.role).ok_or_else(|| Error::Denied("The server granted no role.".into()))?;
    Ok(FollowState {
        server: server.url.clone(),
        account,
        graph,
        generation,
        head: hello.head,
        graph_name: hello.graph_name,
        host_name: hello.host_name,
        role,
        sealed,
        members,
    })
}

/// Reads whether the closed graph at `database` can be published; see [`publishable`].
pub fn publishable_at(database: &Path) -> Result<NodeId> {
    publishable(&kastalia_storage::Store::open_read_only(database)?)
}

/// Add a destination while the graph is closed.
pub fn set_follow_state(database: &Path, state: &FollowState) -> Result<i64> {
    let mut workspace = Workspace::open(database)?;
    let link = state.install(workspace.store_mut())?;
    workspace.close()?;
    Ok(link)
}

/* === Private Functions === */

/// Writes a new replica of `graph` at `database` from the host's log and the files it
/// references, with the sync state `values` that say whom it follows.
async fn build(
    client: &mut Client, server: ServerAddress, database: &Path, values: FollowState, identity: Option<Arc<Identity>>,
    opened: Option<Opened>,
) -> Result<i64> {
    // Keep the workspace and its executor on a blocking thread, including failed joins.
    let target = database.to_path_buf();
    let mut client = client.clone();
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || -> Result<i64> {
        let graph = values.graph;
        let id = graph.to_string();
        let folder = target.parent().ok_or_else(|| Error::Invalid("missing replica folder".into()))?;
        if let Some(parent) = folder.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::create_dir(folder)?;
        let files = Folder::open(files_folder(&target)).inspect_err(|_| {
            let _ = std::fs::remove_dir(folder);
        })?;
        let mut workspace = Workspace::open(&target)?;
        workspace.store_mut().adopt_graph_id(graph)?;
        let link = values.install(workspace.store_mut())?;
        if let Some(opened) = &opened {
            workspace.store_mut().add_graph_keys(&opened.sealer.stored_keys())?;
            workspace.store_mut().set_pin(link, &opened.pin.to_bytes())?;
        }
        let options = Link::new(
            ReplicaOptions {
                check_interval: None,
                graph,
                link,
                server,
                database: target,
                sources: Vec::new(),
                identity,
            },
            opened.map(|opened| opened.sealer),
        );
        let mut after = 0;
        let mut missing = Vec::new();
        loop {
            let page = handle
                .block_on(timed(client.pull(pb::PullRequest {
                    graph: id.clone(),
                    after,
                    limit: BATCH as u32,
                })))
                .map_err(status)?
                .into_inner();
            // Page past a missing attachment without crossing its durable cursor
            // gap. Subscribe retries it and can still deliver all later operations.
            let envelopes = sequenced(options.sealer().as_deref(), page.ops)?;
            let cursor = envelopes.last().and_then(|e| e.server_seq).unwrap_or(after);
            let (ready, unavailable) = handle.block_on(available(&options, &files, envelopes))?;
            if let Some(seq) = unavailable.iter().filter_map(|e| e.server_seq).max() {
                workspace.store_mut().wait_for_blobs(link, seq)?;
            }
            missing.extend(unavailable);
            workspace.apply_remote(Some(link), &ready)?;
            if cursor >= page.head {
                // A later page may contain the detach or replacement.
                apply_superseded(&mut workspace, link, missing)?;
                break;
            }
            if cursor <= after {
                return Err(Error::Sync("gap in bootstrap receipts".into()));
            }
            after = cursor;
        }
        workspace.close()?;
        Ok(link)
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

/// A stalled call ends this session only. Its saved receipts survive reconnect.
async fn timed<T>(call: impl std::future::Future<Output = std::result::Result<T, tonic::Status>>) -> std::result::Result<T, tonic::Status> {
    tokio::time::timeout(CALL_TIMEOUT, call).await.map_err(|_| tonic::Status::deadline_exceeded("The server took too long to respond."))?
}

/// Authentication and permission failures need different guidance in the app.
fn status(status: tonic::Status) -> Error {
    match status.code() {
        tonic::Code::Unauthenticated => Error::SignIn,
        tonic::Code::PermissionDenied => Error::Denied(status.message().to_owned()),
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

/// Fetch at most FETCHES hashes at a time. Missing bytes leave a gap only
/// for the operations which reference them, including during a first join.
async fn available(options: &Link, files: &Folder, page: Vec<Envelope>) -> Result<(Vec<Envelope>, Vec<Envelope>)> {
    let hashes: BTreeMap<_, _> = page.iter().flat_map(attachments).collect();
    if hashes.is_empty() {
        return Ok((page, Vec::new()));
    }
    let mut fetching = tokio::task::JoinSet::new();
    let mut missing = BTreeSet::new();
    let mut hashes = hashes.into_iter();
    loop {
        while fetching.len() < FETCHES {
            let Some((hash, size)) = hashes.next() else { break };
            if files.has(&hash)? {
                continue;
            }
            let (options, files) = (options.clone(), files.clone());
            fetching.spawn(async move { recover(&options, &files, &hash, size).await.err().map(|_| hash) });
        }
        let Some(result) = fetching.join_next().await else { break };
        if let Some(hash) = result.map_err(|e| Error::Sync(e.to_string()))? {
            missing.insert(hash);
        }
    }
    Ok(page.into_iter().partition(|e| !blob_hashes(&e.op).iter().any(|h| missing.contains(h))))
}

/// Apply only after the other writes have passed validation and future-clock checks.
/// Unresolved receipts stay behind a cursor gap and are retried by the stream.
fn apply_superseded(workspace: &mut Workspace, link: i64, missing: Vec<Envelope>) -> Result<Vec<Envelope>> {
    let (old, waiting): (Vec<_>, Vec<_>) = missing.into_iter().partition(|e| e.blob_superseded(workspace.store().merge(), &[]));
    if !old.is_empty() {
        workspace.apply_remote(Some(link), &old)?;
    }
    Ok(waiting)
}

/// The operations of a page of the host's sequenced log. A malformed one, or one without its
/// sequence number, refuses the whole page, so the replica never logs it as its own outbox.
/// With a `sealer`, every operation must be sealed, and is opened first; without one, none may be.
fn sequenced(sealer: Option<&Sealer>, ops: Vec<pb::Envelope>) -> Result<Vec<Envelope>> {
    ops.into_iter()
        .map(|op| {
            let op = match (sealer, op.sealed.is_empty()) {
                (Some(sealer), false) => sealer.open(op)?,
                (None, true) => op,
                (Some(_), true) => return Err(Error::Sync("the server sent an operation that is not encrypted".into())),
                (None, false) => return Err(Error::Sync("the server sent an encrypted operation this replica cannot open".into())),
            };
            envelope_from_pb(op)
                .filter(|envelope| envelope.server_seq.is_some())
                .ok_or_else(|| Error::Sync("the host sent a malformed operation".into()))
        })
        .collect()
}

/// Checks who the graph's members are on a server that relays sealed operations and opens its keys, or
/// `None` for a server that does not. The owner's device also takes in whoever joined since. `held`
/// are the keys the replica has already, and `pin` is what it remembers of the graph.
async fn open_sealed(
    server: &ServerAddress, identity: Option<&Identity>, state: &FollowState, pin: Option<&Pin>, held: &[kastalia_crypto::GraphKey],
) -> Result<Option<Opened>> {
    if !state.sealed {
        return Ok(None);
    }
    let identity = identity.filter(|identity| identity.id == state.account).ok_or_else(|| Error::Denied(sealed::LOCKED.into()))?;
    let id = state.graph.to_string();
    let shared = match state.role {
        Role::Owner => sharing::settle(server, identity, &id, pin, held).await?,
        _ => sharing::read(server, identity, &id, pin, held).await?,
    };
    Ok(Some(Opened {
        sealer: Arc::new(Sealer::of(state.graph, &shared, held, &identity.device_key)?),
        name: shared.name,
        pin: shared.pin,
    }))
}

/// Opens the graph with what the replica holds and keeps what it learned; see [`open_sealed`].
async fn open_replica(host: &Host, options: &ReplicaOptions, state: &FollowState) -> Result<Option<Arc<Sealer>>> {
    let link = options.link;
    let (held, pin) = run(host, move |graph| {
        let store = graph.workspace_mut()?.store();
        Ok((store.graph_keys()?, store.pin(link)?))
    })
    .await?;
    let (held, pin) = (sealed::keys_from_store(held), pin.and_then(|pin| Pin::from_bytes(&pin)));
    let Some(opened) = open_sealed(&options.server, options.identity.as_deref(), state, pin.as_ref(), &held).await? else {
        return Ok(None);
    };
    let (keys, pin) = (opened.sealer.stored_keys(), opened.pin.to_bytes());
    run(host, move |graph| {
        let store = graph.workspace_mut()?.store_mut();
        store.add_graph_keys(&keys)?;
        Ok(store.set_pin(link, &pin)?)
    })
    .await?;
    Ok(Some(opened.sealer))
}

/// Whether the host gave the number of the last operation this replica received to another one. That
/// happens when an older copy of its log came back under the same generation and others wrote to it
/// since, so its head no longer shows that it went back.
async fn renumbered(client: &mut Client, host: &Host, options: &Link) -> Result<bool> {
    let link = options.link;
    let last = run(host, move |graph| Ok(graph.workspace_mut()?.store().last_receipt(link)?)).await?;
    let Some((device, counter, seq)) = last else { return Ok(false) };
    let request = pb::PullRequest {
        graph: options.graph.to_string(),
        after: seq - 1,
        limit: 1,
    };
    let page = timed(client.pull(request)).await.map_err(status)?.into_inner();
    Ok(page.ops.first().is_some_and(|op| op.seq == seq && (NodeId::parse(&op.device) != Some(device) || op.counter != counter)))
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
    host: Host, options: ReplicaOptions, host_name: String, status: watch::Sender<Status>, stats: watch::Sender<Stats>,
    presence: broadcast::Sender<Presence>, mut places: watch::Receiver<Place>,
) {
    let mut backoff = Duration::from_millis(500);
    let mut host_name = host_name;
    loop {
        let started = tokio::time::Instant::now();
        let outcome = session(&host, &options, &mut host_name, &status, &stats, &presence, &mut places).await;
        stats.send_modify(|stats| stats.connected_at = None);
        let state = match outcome {
            Err(Error::SignIn) => Status::SignIn,
            Err(Error::Denied(reason)) => Status::Refused { reason },
            Err(error @ Error::Unconfirmed(_)) => Status::Refused { reason: error.to_string() },
            Err(Error::Storage(error @ kastalia_storage::Error::Conflict(..))) => Status::Refused { reason: error.to_string() },
            Err(error) => Status::Waiting {
                host_name: host_name.clone(),
                reason: error.to_string(),
            },
            Ok(()) => return,
        };
        status.send_replace(state);
        if started.elapsed() > MAX_BACKOFF {
            backoff = Duration::from_millis(500);
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

/// One connection to the host: catch up, then follow the stream and push local edits until either
/// side drops.
async fn session(
    host: &Host, options: &ReplicaOptions, host_name: &mut String, status: &watch::Sender<Status>, stats: &watch::Sender<Stats>,
    presence: &broadcast::Sender<Presence>, places: &mut watch::Receiver<Place>,
) -> Result<()> {
    let graph = options.graph.to_string();
    let mut client = server_client(&options.server)?;
    let link = options.link;
    let state = hello(&mut client, &options.server, options.graph).await?;
    let sealer = open_replica(host, options, &state).await?;
    let mut members = state.members.clone();
    let options = &Link::new(options.clone(), sealer);
    let role = state.role;
    let initial_head = state.head;
    state.host_name.clone_into(host_name);
    let renumbered = renumbered(&mut client, host, options).await?;
    let (cursor, device) = run(host, move |graph| {
        let workspace = graph.workspace_mut()?;
        workspace.save_pending()?;
        let store = workspace.store_mut();
        if renumbered {
            store.forget_receipts(link)?;
        }
        state.connect(store, link)?;
        Ok((store.cursor(link)?, store.device_id()))
    })
    .await?;
    let files = Folder::open(files_folder(&options.database))?;
    let mut log = Log::open(&options.database)?;
    host.follow(&options.database)?;
    let mut changes = host.subscribe();
    let mut stream =
        timed(client.subscribe(pb::SubscribeRequest { graph: graph.clone(), after: cursor })).await.map_err(self::status)?.into_inner();
    let mut retry = tokio::time::interval(RETRY);
    retry.tick().await;
    let mut check = tokio::time::interval(options.check_interval.filter(|period| !period.is_zero()).unwrap_or(Duration::from_secs(30)));
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    check.tick().await;
    let mut transfers = Transfers {
        device: Some(device),
        ..Transfers::default()
    };
    stats.send_modify(|stats| {
        stats.connected_at = Some(SystemTime::now());
        stats.connections += 1;
    });
    let mut received = cursor;
    let mut send = true;
    loop {
        // Read through the advertised log before offering our originals. A slow
        // file can leave a cursor gap without delaying later edits in either direction.
        if received >= initial_head {
            let mut pending = if role.can_edit() { log.pending(link)? } else { 0 };
            if send && pending > 0 {
                report(status, host_name, role, pending, log.refusal(link)?);
                transfers.counts.sent += push(&mut client, host, options, &files, &mut log, &mut transfers).await?;
                pending = log.pending(link)?;
            }
            let refusal = if role.can_edit() { log.refusal(link)? } else { None };
            let download = transfers.errors.iter().find_map(|(job, error)| matches!(job, Transfer::Download(_)).then(|| error.to_string()));
            let synced = pending == 0 && refusal.is_none() && download.is_none() && transfers.waiting.is_empty();
            note(stats, std::mem::take(&mut transfers.counts), synced);
            report(status, host_name, role, pending, download.or(refusal));
        } else {
            note(stats, std::mem::take(&mut transfers.counts), false);
        }
        send = false;
        tokio::select! {
            result = transfers.tasks.join_next(), if !transfers.tasks.is_empty() => {
                let (job, result) = result.unwrap().map_err(|e| Error::Sync(e.to_string()))?;
                transfers.active.remove(&job);
                send = true;
                match result {
                    Err(Error::SignIn) => return Err(Error::SignIn),
                    Err(e) => { transfers.errors.insert(job, e); }
                    Ok(size) => match job {
                        Transfer::Upload(hash) => {
                            transfers.uploaded.insert(hash);
                            transfers.counts.uploaded += 1;
                            transfers.counts.uploaded_bytes += size;
                        }
                        Transfer::Download(_) => {
                            transfers.counts.downloaded += 1;
                            transfers.counts.downloaded_bytes += size;
                        }
                    }
                }
                transfers.receive(host, options, &files, vec![]).await?;
            }
            _ = retry.tick() => {
                run(host, move |graph| {
                    graph.workspace_mut()?.apply_remote(Some(link), &[])?;
                    Ok(())
                }).await?;
                transfers.errors.clear();
                transfers.receive(host, options, &files, vec![]).await?;
                send = true;
            }
            _ = check.tick() => {
                let fresh = hello(&mut client, &options.server, options.graph).await?;
                // Someone Joined, Left or Has New Keys, so the Graph May Have Moved to a New Key.
                if fresh.members != members {
                    if let Some(sealer) = open_replica(host, options, &fresh).await? {
                        options.replace_sealer(sealer);
                    }
                    fresh.members.clone_into(&mut members);
                }
                let head = fresh.head;
                fresh.host_name.clone_into(host_name);
                let after = run(host, move |graph| {
                    let workspace = graph.workspace_mut()?;
                    workspace.save_pending()?;
                    let store = workspace.store_mut();
                    if fresh.connect(store, link)? || fresh.role != role || head < initial_head {
                        return Err(Error::Sync("The server log or role changed. Reconnecting.".into()));
                    }
                    Ok(store.cursor(link)?)
                }).await?;
                if after < head {
                    let request = pb::PullRequest { graph: graph.clone(), after, limit: BATCH as u32 };
                    let page = timed(client.pull(request)).await.map_err(self::status)?.into_inner();
                    received = received.max(transfers.receive(host, options, &files, page.ops).await?);
                    send = true;
                }
            }
            event = stream.next() => {
                let Some(event) = event else { return Err(Error::Sync("the host ended the stream".into())) };
                match event.map_err(self::status)?.event {
                    Some(pb::subscribe_response::Event::Operations(page)) => {
                        received = received.max(transfers.receive(host, options, &files, page.ops).await?);
                        send = true;
                    }
                    Some(pb::subscribe_response::Event::Presence(event)) => {
                        if let Some(event) = place_of(options.sealer().as_deref(), presence_from_pb(event)) {
                            let _ = presence.send(event);
                        }
                    }
                    None => {}
                }
            }
            changed = places.changed() => {
                if changed.is_err() {
                    return Ok(());
                }
                let (page, block) = *places.borrow_and_update();
                let request = match options.sealer() {
                    Some(sealer) => pb::PresentRequest {
                        graph: graph.clone(),
                        sealed: sealer.seal_place((page, block))?,
                        ..pb::PresentRequest::default()
                    },
                    None => pb::PresentRequest {
                        graph: graph.clone(),
                        page: page.map(|id| id.to_string()).unwrap_or_default(),
                        block: block.map(|id| id.to_string()).unwrap_or_default(),
                        ..pb::PresentRequest::default()
                    },
                };
                timed(client.present(request)).await.map_err(self::status)?;
            }
            changed = changes.changed() => {
                if changed.is_err() {
                    return Ok(());
                }
                send = true;
            }
        }
    }
}

/// Where someone is on a graph, opened and named when the server only relays it. `None` when it does
/// not open, such as before this replica has the graph's newest key.
fn place_of(sealer: Option<&Sealer>, presence: Presence) -> Option<Presence> {
    let Some(sealer) = sealer else { return Some(presence) };
    let (page, block) = match presence.sealed.is_empty() {
        true => (String::new(), String::new()),
        false => sealer.open_place(&presence.sealed)?,
    };
    Some(Presence {
        name: sealer.name_of(&presence.account),
        page,
        block,
        sealed: Vec::new(),
        ..presence
    })
}

/// Adds what moved since the last note to the replica's stats, and marks it synced now when it is.
/// A synced replica restamps at most once a second, so a busy stream does not flood the window.
fn note(stats: &watch::Sender<Stats>, moved: Counts, synced: bool) {
    let now = SystemTime::now();
    stats.send_if_modified(|stats| {
        let mut changed = false;
        if moved.sent > 0 {
            stats.sent += moved.sent;
            stats.sent_at = Some(now);
            changed = true;
        }
        if moved.received > 0 {
            stats.received += moved.received;
            stats.received_at = Some(now);
            changed = true;
        }
        if moved.uploaded > 0 || moved.downloaded > 0 {
            stats.uploaded += moved.uploaded;
            stats.uploaded_bytes += moved.uploaded_bytes;
            stats.downloaded += moved.downloaded;
            stats.downloaded_bytes += moved.downloaded_bytes;
            changed = true;
        }
        let stale = stats.synced_at.is_none_or(|at| now.duration_since(at).unwrap_or_default() >= Duration::from_secs(1));
        if synced && (changed || stale) {
            stats.synced_at = Some(now);
            changed = true;
        }
        changed
    });
}

fn report(status: &watch::Sender<Status>, name: &str, role: Role, pending: i64, refusal: Option<String>) {
    status.send_if_modified(|old| {
        let next = Status::Online {
            host_name: name.into(),
            role,
            pending,
            refusal,
        };
        if *old == next {
            return false;
        }
        *old = next;
        true
    });
}

/// Race authorized sources so an unreachable server cannot hold up another source.
async fn recover(options: &Link, files: &Folder, hash: &str, size: u64) -> Result<Vec<u8>> {
    // A Sealed Graph Asks Only by Locator, So No Server Learns Which File It Holds.
    let places = match &options.sealer() {
        Some(sealer) => sealer.file_locators(hash)?.into_iter().map(|(epoch, locator)| (Some(epoch), locator)).collect(),
        None => vec![(None, hash.to_owned())],
    };
    let mut requests = tokio::task::JoinSet::new();
    for server in std::iter::once(&options.server).chain(&options.sources) {
        for (epoch, place) in &places {
            let Ok(mut client) = server_client(server) else { continue };
            let request = pb::GetBlobRequest {
                graph: options.graph.to_string(),
                hash: place.clone(),
            };
            let epoch = *epoch;
            requests.spawn(async move { client.get_blob(request).await.map(|response| (epoch, response.into_inner().data)) });
        }
    }
    let sealer = options.sealer();
    let found = tokio::time::timeout(transfer_time(size), async {
        while let Some(result) = requests.join_next().await {
            let Ok(Ok((epoch, data))) = result else { continue };
            let data = match (epoch, &sealer) {
                (Some(epoch), Some(sealer)) => match sealer.open_file(epoch, hash, &data) {
                    Ok(data) => data,
                    Err(_) => continue,
                },
                _ => data,
            };
            if (size == u64::MAX || data.len() as u64 == size) && kastalia_blobs::hash(&data) == hash {
                return Some(data);
            }
        }
        None
    })
    .await;
    let Ok(Some(data)) = found else { return Err(kastalia_storage::Error::MissingBlob(hash.to_owned()).into()) };
    files.put(&data)?;
    Ok(data)
}

/// Allow 64 KiB/s in addition to setup time. Inline drawings carry no size.
fn transfer_time(size: u64) -> Duration {
    CALL_TIMEOUT + Duration::from_secs(size.min(MAX_MESSAGE as u64).div_ceil(64 * 1024))
}

fn attachments(e: &Envelope) -> impl Iterator<Item = (String, u64)> {
    let size = match &e.op.op {
        Some(kastalia_protocol::model::v1::op::Op::File(put)) => put.file.as_ref().map_or(0, |f| f.size),
        _ => u64::MAX,
    };
    blob_hashes(&e.op).into_iter().map(move |hash| (hash, size))
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Transfer {
    Upload(String),
    Download(String),
}

/// Session-owned workers are cancelled with the stream. SQLite retains the
/// unacknowledged originals and the cursor before any missing downloads.
#[derive(Default)]
struct Transfers {
    tasks: tokio::task::JoinSet<(Transfer, Result<u64>)>,
    active: BTreeSet<Transfer>,
    uploaded: BTreeSet<String>,
    errors: BTreeMap<Transfer, Error>,
    waiting: BTreeMap<i64, Envelope>,

    /// This device, whose own operations coming back from the host are not counted as received.
    device: Option<NodeId>,

    /// What moved since the stats last took it.
    counts: Counts,
}

/// Operations and files moved during part of a session.
#[derive(Default)]
struct Counts {
    sent: u64,
    received: u64,
    uploaded: u64,
    uploaded_bytes: u64,
    downloaded: u64,
    downloaded_bytes: u64,
}

impl Transfers {
    fn start(&mut self, options: &Link, files: &Folder, job: Transfer, size: u64) {
        if self.tasks.len() >= FETCHES || self.errors.contains_key(&job) || !self.active.insert(job.clone()) {
            return;
        }
        let (options, files) = (options.clone(), files.clone());
        self.tasks.spawn(async move {
            let result = match &job {
                Transfer::Upload(hash) => upload(&options, &files, hash, size).await,
                Transfer::Download(hash) => recover(&options, &files, hash, size).await.map(|data| data.len() as u64),
            };
            (job, result)
        });
    }

    async fn receive(&mut self, host: &Host, options: &Link, files: &Folder, ops: Vec<pb::Envelope>) -> Result<i64> {
        let mut last = 0;
        for e in sequenced(options.sealer().as_deref(), ops)? {
            let seq = e.server_seq.expect("sequenced operation");
            last = last.max(seq);
            if let Some(old) = self.waiting.get(&seq)
                && (old.device != e.device || old.counter != e.counter || old.hlc != e.hlc || old.op != e.op)
            {
                return Err(Error::Denied("Conflicting operations for the same receipt.".into()));
            }
            self.waiting.insert(seq, e);
        }
        let mut ready = Vec::new();
        let mut unavailable = Vec::new();
        for (seq, e) in std::mem::take(&mut self.waiting) {
            let mut fetching = false;
            let mut missing = false;
            for (hash, size) in attachments(&e) {
                if !files.has(&hash)? {
                    let job = Transfer::Download(hash);
                    if self.errors.contains_key(&job) {
                        missing = true;
                    } else {
                        fetching = true;
                        self.start(options, files, job, size);
                    }
                }
            }
            if fetching {
                self.waiting.insert(seq, e);
            } else if missing {
                unavailable.push(e);
            } else {
                ready.push(e);
            }
        }
        let withheld = self.waiting.keys().copied().chain(unavailable.iter().filter_map(|e| e.server_seq)).max();
        if !ready.is_empty() || !unavailable.is_empty() || withheld.is_some() {
            let theirs = ready.iter().chain(&unavailable).filter(|e| Some(e.device) != self.device).count();
            self.counts.received += theirs as u64;
            let link = options.link;
            let waiting = run(host, move |graph| {
                let workspace = graph.workspace_mut()?;
                if let Some(seq) = withheld {
                    workspace.store_mut().wait_for_blobs(link, seq)?;
                }
                if !ready.is_empty() {
                    workspace.apply_remote(Some(link), &ready)?;
                }
                apply_superseded(workspace, link, unavailable)
            })
            .await?;
            for e in waiting {
                self.waiting.insert(e.server_seq.expect("sequenced operation"), e);
            }
            self.errors.retain(|job, _| match job {
                Transfer::Download(hash) => self.waiting.values().any(|e| blob_hashes(&e.op).contains(hash)),
                Transfer::Upload(_) => true,
            });
        }
        Ok(last)
    }
}

/// Puts a file on the host unless it already holds it, returning the bytes sent.
async fn upload(options: &Link, files: &Folder, hash: &str, size: u64) -> Result<u64> {
    let mut client = server_client(&options.server)?;
    let graph = options.graph.to_string();
    let timeout = |_| Error::Sync(format!("Timed out transferring file {hash}"));
    let data = match files.get_limited(hash, size) {
        Ok(data) => data,
        Err(_) => recover(options, files, hash, size).await?,
    };
    // A Sealed File Goes Up Under Its Locator; the Same File Always Seals the Same Way.
    let (place, data, locator) = match &options.sealer() {
        Some(sealer) => {
            let (locator, sealed) = sealer.seal_file(hash, &data)?;
            (locator.clone(), sealed, locator)
        }
        None => (hash.to_owned(), data, String::new()),
    };
    // GetBlob doubles as an existence check on the current protocol.
    let existing = tokio::time::timeout(
        transfer_time(size),
        client.get_blob(pb::GetBlobRequest {
            graph: graph.clone(),
            hash: place.clone(),
        }),
    )
    .await
    .map_err(timeout)?;
    match existing {
        Ok(found) if found.get_ref().data == data => return Ok(0),
        Err(e) if e.code() != tonic::Code::NotFound => return Err(status(e)),
        _ => {}
    }
    let request = pb::PutBlobRequest { graph, data, locator };
    let sent = request.data.len() as u64;
    let stored = tokio::time::timeout(transfer_time(request.data.len() as u64), client.put_blob(request))
        .await
        .map_err(timeout)?
        .map_err(status)?
        .into_inner();
    if stored.hash != place {
        return Err(Error::Sync(format!("The server did not store file {hash}")));
    }
    Ok(sent)
}

/// Advance by local sequence even when the server accepts only part of a page.
/// All outbox scans use the WAL reader, outside the graph owner's edit queue.
/// Sends the outbox, returning how many operations the host accepted.
async fn push(client: &mut Client, host: &Host, options: &Link, files: &Folder, log: &mut Log, transfers: &mut Transfers) -> Result<u64> {
    let link = options.link;
    let mut after = 0;
    let mut sent = 0;
    loop {
        let (page, last) = log.unsent_after(link, after, BATCH)?;
        if page.is_empty() {
            return Ok(sent);
        }
        after = last;
        let mut ready = Vec::new();
        let mut refused = Vec::new();
        let mut unavailable = Vec::new();
        'op: for e in &page {
            let mut fetching = false;
            let mut missing = None;
            for (hash, size) in attachments(e) {
                if !transfers.uploaded.contains(&hash) {
                    let job = Transfer::Upload(hash);
                    match transfers.errors.get(&job) {
                        Some(error @ Error::Storage(kastalia_storage::Error::MissingBlob(_))) => missing = Some(error.to_string()),
                        Some(error) => {
                            refused.push((e.device, e.counter, error.to_string()));
                            continue 'op;
                        }
                        None => {
                            fetching = true;
                            transfers.start(options, files, job, size);
                        }
                    }
                }
            }
            if !fetching {
                if let Some(reason) = missing {
                    unavailable.push((e, reason));
                } else {
                    ready.push(e);
                }
            }
        }
        if !unavailable.is_empty() {
            let check: Vec<_> = unavailable.iter().map(|(e, _)| (*e).clone()).collect();
            let old = run(host, move |graph| {
                let merge = graph.workspace_mut()?.store().merge();
                Ok(check.iter().map(|e| e.blob_superseded(merge, &[])).collect::<Vec<_>>())
            })
            .await?;
            for ((e, reason), superseded) in unavailable.into_iter().zip(old) {
                if superseded {
                    ready.push(e);
                } else {
                    refused.push((e.device, e.counter, reason));
                }
            }
        }
        let mut batches = vec![ready.as_slice()];
        let mut acks = Vec::new();
        let mut full: Option<String> = None;
        while let Some(batch) = batches.pop() {
            if batch.is_empty() {
                continue;
            }
            if let Some(reason) = &full {
                refused.extend(batch.iter().map(|e| (e.device, e.counter, reason.clone())));
                continue;
            }
            let request = pb::PushRequest {
                graph: options.graph.to_string(),
                ops: match &options.sealer() {
                    Some(sealer) => batch.iter().map(|e| sealer.seal(e)).collect::<Result<_>>()?,
                    None => batch.iter().map(|e| envelope_to_pb(e)).collect(),
                },
            };
            let response = match timed(client.push(request)).await {
                Ok(response) => response.into_inner(),
                // No Smaller Batch Fits Either. Receiving Goes On, and the Outbox Waits for Room.
                Err(error) if error.code() == tonic::Code::ResourceExhausted => {
                    full = Some(error.message().to_owned());
                    batches.push(batch);
                    continue;
                }
                Err(error)
                    if matches!(
                        error.code(),
                        tonic::Code::InvalidArgument
                            | tonic::Code::FailedPrecondition
                            | tonic::Code::PermissionDenied
                            | tonic::Code::OutOfRange
                    ) =>
                {
                    // Recheck a revoked or downgraded account once before
                    // isolating per-operation refusals in a partly valid page.
                    if error.code() == tonic::Code::PermissionDenied && batch.len() == ready.len() {
                        let fresh = hello(client, &options.server, options.graph).await?;
                        if !fresh.role.can_edit() {
                            return Err(status(error));
                        }
                    }
                    if batch.len() > 1 {
                        let (left, right) = batch.split_at(batch.len() / 2);
                        batches.extend([right, left]);
                    } else {
                        if error.code() == tonic::Code::FailedPrecondition {
                            for hash in blob_hashes(&batch[0].op) {
                                transfers.uploaded.remove(&hash);
                            }
                        }
                        refused.push((batch[0].device, batch[0].counter, error.message().to_owned()));
                    }
                    continue;
                }
                Err(error) => return Err(status(error)),
            };
            let mut waiting: BTreeSet<_> = batch.iter().map(|e| (e.device, e.counter)).collect();
            for ack in response.acks {
                if let Some(device) = NodeId::parse(&ack.device)
                    && ack.seq > 0
                    && waiting.remove(&(device, ack.counter))
                {
                    acks.push((device, ack.counter, ack.seq));
                }
            }
            for (device, counter) in waiting {
                refused.push((device, counter, "The server deferred this operation. Check the device clock.".into()));
            }
        }
        if acks.is_empty() && refused.is_empty() {
            continue;
        }
        sent += acks.len() as u64;
        run(host, move |graph| {
            let workspace = graph.workspace_mut()?;
            workspace.acknowledge(link, &acks)?;
            if !refused.is_empty() {
                workspace.store_mut().park(link, &refused, kastalia_storage::store::now().saturating_add(RETRY.as_millis() as i64))?;
            }
            Ok(())
        })
        .await?;
        if page.len() < BATCH || full.is_some() {
            return Ok(sent);
        }
    }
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
        assert_eq!(sequenced(None, vec![op(device.clone(), 7)]).unwrap()[0].server_seq, Some(7));
        assert!(sequenced(None, vec![op(device.clone(), 7), op("not an id".into(), 8)]).is_err());
        assert!(sequenced(None, vec![op(device, 0)]).is_err(), "an unsequenced operation would join the outbox");
    }

    #[test]
    fn file_deadlines_allow_slow_transfers_but_are_bounded() {
        assert_eq!(transfer_time(0), CALL_TIMEOUT);
        assert_eq!(transfer_time(64 * 1024 + 1), CALL_TIMEOUT + Duration::from_secs(2));
        assert_eq!(transfer_time(256 * 1024 * 1024), CALL_TIMEOUT + Duration::from_secs(4096));
        assert_eq!(transfer_time(u64::MAX), transfer_time(MAX_MESSAGE as u64));
    }

    #[test]
    fn authentication_and_refusal() {
        let denied = |error: Error| matches!(error, Error::Denied(_));
        assert!(denied(status(tonic::Status::permission_denied("revoked"))));
        assert!(matches!(status(tonic::Status::unauthenticated("signed out")), Error::SignIn));
        assert!(!denied(status(tonic::Status::not_found("no such file"))), "a missing file is retried");
        assert!(!denied(status(tonic::Status::unavailable("restarting"))));
        assert!(denied(hello_status(tonic::Status::not_found("no such graph"))));
    }
}
