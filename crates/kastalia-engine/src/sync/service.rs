/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The sync service a hosting installation serves to its peers. The graph's own log is the
// sequenced log: a push runs as a job on the graph's owner, which applies and sequences it in one
// transaction, and pulls and the live stream read the log beside the writer through WAL, on the
// service's threads. The live stream wakes on the host's change signal. Who may call, and with
// which role, is up to the [`Gate`] the service is made with.

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, RwLock};

// Third Party Imports
use kastalia_protocol::sync::v1::{self as pb, sync_service_server::SyncService, sync_service_server::SyncServiceServer};
use kastalia_transport::MAX_MESSAGE;
use tokio::sync::{broadcast, mpsc, watch};
use tokio_stream::Stream;
use tonic::service::Routes;
use tonic::{Request, Response, Status};

// Local Imports
use crate::host::{Access, Host, Outcome};
use crate::sync::convert::{envelope_from_pb, envelope_to_pb, role_to_pb, snapshot_ops};
use crate::sync::parts::{Arrived, Incoming, read_part};
use crate::sync::{PRINCIPAL, Role};
use kastalia_blobs::{BlobStore, Folder};
use kastalia_domain::NodeId;
use kastalia_storage::{Envelope, Log};

/* === Constants === */

/// The most operations one pull or stream message carries.
const PAGE: usize = 1_000;

/* === Type Aliases === */

type Stream_ = Pin<Box<dyn Stream<Item = Result<pb::SubscribeResponse, Status>> + Send>>;

/* === Structs === */

/// The sync service for every graph this installation hosts.
#[derive(Clone)]
pub struct HostService {
    shared: Arc<Shared>,
}

/// Decides who may call the service for a graph, and with which role.
pub trait Gate: Send + Sync + 'static {
    /// The caller of a request for `graph`, from the request's extensions, or `None` when they may
    /// not open it. An error is a fault, not a refusal.
    fn admit(&self, request: &tonic::Extensions, graph: NodeId) -> Result<Option<Caller>, Status>;
}

/// Someone calling the service for a graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    /// Tells this caller's presence apart from others', such as a device id.
    pub id: String,
    pub account: String,
    pub role: Role,
}

/// One hosted graph: where it lives and the queue to its owner.
pub struct Hosted {
    pub id: NodeId,
    pub name: String,

    /// The graph's database, read beside the writer for pulls, the stream and roles.
    pub database: PathBuf,

    /// The folder of attached files.
    pub files: PathBuf,

    /// The job queue to the graph's owner, which applies pushes and redeems invites.
    pub host: Host,
}

/// Where one participant is in a hosted graph.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Presence {
    pub device: String,

    /// What to call them; empty on an end-to-end encrypted graph, whose member list has the name of
    /// their `account`.
    pub name: String,
    pub account: String,
    pub page: String,
    pub block: String,

    /// The page and block, sealed, on an end-to-end encrypted graph.
    pub sealed: Vec<u8>,
    pub online: bool,
}

struct Shared {
    gate: Box<dyn Gate>,
    host_name: RwLock<String>,

    /// What to call the accounts that open the hosted graphs. The names are sealed on the way here,
    /// so the app that owns the graphs says them.
    names: RwLock<HashMap<String, String>>,
    graphs: RwLock<HashMap<String, Arc<Graph>>>,
}

// Fields Drop in Order: the Log's Connection Closes Before the Owner's Queue, Whose Drop Can End
// the Owner Thread and Let Someone Move the Graph's Folder.
struct Graph {
    log: Mutex<Log>,
    blobs: Folder,

    /// Files whose parts are still arriving.
    incoming: Incoming,

    /// Set once the graph is unshared, which ends its live streams.
    unshared: watch::Sender<bool>,

    /// Bumped when someone loses access, so live streams check whether theirs still stands.
    access: watch::Sender<u64>,
    presence: broadcast::Sender<Presence>,
    present: Mutex<HashMap<String, Presence>>,
    hosted: Hosted,
}

/* === Implementations === */

impl HostService {
    /// A service with no graphs yet, named `host_name`, such as "Dana's PC", whose `gate` admits
    /// callers.
    pub fn new(host_name: &str, gate: impl Gate) -> Self {
        Self {
            shared: Arc::new(Shared {
                gate: Box::new(gate),
                host_name: RwLock::new(host_name.to_owned()),
                names: RwLock::default(),
                graphs: RwLock::new(HashMap::new()),
            }),
        }
    }

    /// The gRPC routes to serve on the peer endpoint.
    pub fn routes(&self) -> Routes {
        Routes::new(SyncServiceServer::new(self.clone()).max_decoding_message_size(MAX_MESSAGE).max_encoding_message_size(MAX_MESSAGE))
    }

    pub fn set_host_name(&self, name: &str) {
        name.clone_into(&mut self.shared.host_name.write().expect("host name lock"));
    }

    /// Sets what to call the accounts that open the hosted graphs, by account id.
    pub fn set_names(&self, names: HashMap<String, String>) {
        *self.shared.names.write().expect("names lock") = names;
    }

    fn name_of(&self, account: &str) -> String {
        self.shared.names.read().expect("names lock").get(account).cloned().unwrap_or_else(|| "Someone".to_owned())
    }

    /// Starts serving `hosted` to the devices on its access list. The graph must already sequence
    /// its log; see `Workspace::start_hosting`.
    pub fn share(&self, hosted: Hosted) -> crate::Result<()> {
        let log = Log::open(&hosted.database)?;
        hosted.host.follow(&hosted.database)?;
        let blobs = Folder::open(&hosted.files)?;
        let graph = Arc::new(Graph {
            incoming: Incoming::new(blobs.root()),
            blobs,
            log: Mutex::new(log),
            unshared: watch::channel(false).0,
            access: watch::channel(0).0,
            presence: broadcast::channel(256).0,
            present: Mutex::new(HashMap::new()),
            hosted,
        });
        self.shared.graphs.write().expect("graphs lock").insert(graph.hosted.id.to_string(), graph);
        Ok(())
    }

    /// Stops serving a graph; its open streams end.
    pub fn unshare(&self, graph: NodeId) {
        if let Some(graph) = self.shared.graphs.write().expect("graphs lock").remove(&graph.to_string()) {
            graph.unshared.send_replace(true);
        }
    }

    /// Ends the live streams of whoever may no longer open what they follow.
    pub fn access_changed(&self) {
        for graph in self.shared.graphs.read().expect("graphs lock").values() {
            graph.access.send_modify(|version| *version += 1);
        }
    }

    pub fn is_shared(&self, graph: NodeId) -> bool {
        self.shared.graphs.read().expect("graphs lock").contains_key(&graph.to_string())
    }

    /// Shares where the host's own person is, as the owner's presence.
    pub fn present_local(&self, graph: NodeId, name: &str, page: Option<NodeId>, block: Option<NodeId>) {
        if let Some(graph) = self.graph(&graph.to_string()) {
            graph.announce(Presence {
                device: HOST.to_owned(),
                name: name.to_owned(),
                page: page.map(|page| page.to_string()).unwrap_or_default(),
                block: block.map(|block| block.to_string()).unwrap_or_default(),
                online: true,
                ..Presence::default()
            });
        }
    }

    /// Where every peer is, as it changes, and who is there now.
    pub fn watch_presence(&self, graph: NodeId) -> Option<(Vec<Presence>, broadcast::Receiver<Presence>)> {
        let graph = self.graph(&graph.to_string())?;
        let present = graph.present.lock().expect("presence lock").values().cloned().collect();
        Some((present, graph.presence.subscribe()))
    }

    fn graph(&self, id: &str) -> Option<Arc<Graph>> {
        self.shared.graphs.read().expect("graphs lock").get(id).cloned()
    }

    /// The graph a request names and its caller; refuses a caller without the role `needs`. A graph
    /// the caller may open but its host does not serve right now is unavailable, so replicas wait
    /// for it rather than give up.
    fn admit<T>(&self, request: &Request<T>, graph: &str, needs: Role) -> Result<(Arc<Graph>, Caller), Status> {
        let caller = self.check(request.extensions(), graph, needs)?;
        let found = self.graph(graph).ok_or_else(|| Status::unavailable("the graph's host is not sharing it right now"))?;
        Ok((found, caller))
    }

    /// The caller behind `extensions`, when their role on the graph is at least `needs`.
    fn check(&self, extensions: &tonic::Extensions, graph: &str, needs: Role) -> Result<Caller, Status> {
        let id = NodeId::parse(graph).ok_or_else(|| Status::invalid_argument("not a graph id"))?;
        match self.shared.gate.admit(extensions, id)? {
            Some(caller) if caller.role >= needs => Ok(caller),
            Some(_) => Err(Status::permission_denied("your role on this graph does not allow this")),
            None => Err(Status::permission_denied("this graph is not shared with you")),
        }
    }

    fn host_name(&self) -> String {
        self.shared.host_name.read().expect("host name lock").clone()
    }
}

impl Graph {
    fn announce(&self, presence: Presence) {
        let mut present = self.present.lock().expect("presence lock");
        match presence.online {
            true => present.insert(presence.device.clone(), presence.clone()),
            false => present.remove(&presence.device),
        };
        let _ = self.presence.send(presence);
    }

    /// Runs `call` on the graph's owner.
    async fn run<R: Send + 'static>(
        &self, access: Access, call: impl for<'w> FnOnce(&mut crate::Graph<'w>) -> crate::Result<R> + Send + 'static,
    ) -> Result<R, Status> {
        if self.hosted.host.is_full() {
            return Err(Status::resource_exhausted("the host is busy; try again shortly"));
        }
        match self.hosted.host.run(PRINCIPAL.to_owned(), access, call).await {
            Some(Outcome::Ran(Err(crate::Error::Storage(error @ kastalia_storage::Error::MissingBlob(_))))) => {
                Err(Status::failed_precondition(error.to_string()))
            }
            Some(Outcome::Ran(result)) => result.map_err(internal),
            Some(Outcome::Declined) => Err(Status::unavailable("the host declined the call")),
            None => Err(Status::unavailable("the host closed the graph")),
        }
    }

    async fn read_log<R: Send + 'static>(
        self: &Arc<Self>, read: impl FnOnce(&Log) -> kastalia_storage::Result<R> + Send + 'static,
    ) -> Result<R, Status> {
        let graph = Arc::clone(self);
        tokio::task::spawn_blocking(move || read(&graph.log.lock().expect("log lock")))
            .await
            .map_err(|error| Status::internal(error.to_string()))?
            .map_err(internal)
    }
}

#[tonic::async_trait]
impl SyncService for HostService {
    type SubscribeStream = Stream_;

    async fn hello(&self, request: Request<pb::HelloRequest>) -> Result<Response<pb::HelloResponse>, Status> {
        let graph = request.get_ref().graph.clone();
        let (found, caller) = self.admit(&request, &graph, Role::Viewer)?;
        let (head, generation) = found.read_log(|log| Ok((log.head()?, log.generation()?))).await?;
        let mut response = Response::new(pb::HelloResponse {
            role: role_to_pb(Some(caller.role)) as i32,
            head,
            host_name: self.host_name(),
            graph_name: found.hosted.name.clone(),
        });
        response.metadata_mut().insert("kastalia-account", caller.account.parse().map_err(internal)?);
        response.metadata_mut().insert("kastalia-generation", generation.parse().map_err(internal)?);
        Ok(response)
    }

    async fn join(&self, _: Request<pb::JoinRequest>) -> Result<Response<pb::JoinResponse>, Status> {
        Err(Status::unimplemented("invites from a PC are gone: sign in to its server with a share code instead"))
    }

    async fn get_snapshot(&self, request: Request<pb::GetSnapshotRequest>) -> Result<Response<pb::GetSnapshotResponse>, Status> {
        let graph = request.get_ref().graph.clone();
        let (found, _) = self.admit(&request, &graph, Role::Viewer)?;
        let (head, ops) = found
            .run(Access::Read, |graph| {
                let workspace = graph.workspace_mut()?;
                Ok((workspace.store().head(), workspace.read(snapshot_ops)))
            })
            .await?;
        Ok(Response::new(pb::GetSnapshotResponse { head, ops }))
    }

    async fn push(&self, request: Request<pb::PushRequest>) -> Result<Response<pb::PushResponse>, Status> {
        let graph = request.get_ref().graph.clone();
        let (found, caller) = self.admit(&request, &graph, Role::Editor)?;
        let name = self.name_of(&caller.account);
        let mut envelopes: Vec<Envelope> = Vec::new();
        for envelope in request.into_inner().ops {
            let mut envelope = envelope_from_pb(envelope).ok_or_else(|| Status::invalid_argument("malformed operation"))?;
            // The uploader is authenticated. Keep existing peer and agent display labels
            // across hops. Neither label is an identity or a grant of access.
            if !envelope.actor.starts_with("agent:") && !envelope.actor.starts_with("peer:") {
                envelope.actor = format!("peer:{name}");
            }
            envelope.server_seq = None;
            envelopes.push(envelope);
        }
        if envelopes.is_empty() {
            return Ok(Response::new(pb::PushResponse::default()));
        }
        let hashes: std::collections::BTreeSet<_> = envelopes.iter().flat_map(|e| kastalia_storage::sync::blob_hashes(&e.op)).collect();
        let missing = if hashes.is_empty() {
            hashes
        } else {
            let files = found.blobs.clone();
            tokio::task::spawn_blocking(move || hashes.into_iter().filter(|hash| files.verify(hash).is_err()).collect())
                .await
                .map_err(internal)?
        };
        let acks = found
            .run(Access::Write, move |graph| {
                let workspace = graph.workspace_mut()?;
                workspace.apply_remote_with_missing(None, &envelopes, kastalia_storage::store::now(), &missing)?;
                let mut acks = Vec::with_capacity(envelopes.len());
                for envelope in &envelopes {
                    let Some(seq) = workspace.store().sequence_of(None, envelope.device, envelope.counter)? else { continue };
                    acks.push(pb::Ack {
                        device: envelope.device.to_string(),
                        counter: envelope.counter,
                        seq,
                    });
                }
                Ok(acks)
            })
            .await?;
        Ok(Response::new(pb::PushResponse { acks }))
    }

    async fn pull(&self, request: Request<pb::PullRequest>) -> Result<Response<pb::PullResponse>, Status> {
        let graph = request.get_ref().graph.clone();
        let (found, _) = self.admit(&request, &graph, Role::Viewer)?;
        let pull = request.into_inner();
        let limit = usize::try_from(pull.limit).unwrap_or(PAGE).clamp(1, PAGE);
        let (ops, head) = found.read_log(move |log| Ok((log.sequenced_after(pull.after, limit)?, log.head()?))).await?;
        Ok(Response::new(pb::PullResponse {
            ops: ops.iter().map(envelope_to_pb).collect(),
            head,
        }))
    }

    async fn subscribe(&self, request: Request<pb::SubscribeRequest>) -> Result<Response<Self::SubscribeStream>, Status> {
        let graph = request.get_ref().graph.clone();
        let (found, Caller { id: me, account, .. }) = self.admit(&request, &graph, Role::Viewer)?;
        let (service, extensions) = (self.clone(), request.extensions().clone());
        let mut access = found.access.subscribe();
        // Someone Removed Between the Check Above and Here Is Caught by a First Check in the Stream.
        access.mark_changed();
        let mut cursor = request.into_inner().after;
        let (sender, receiver) = mpsc::channel::<Result<pb::SubscribeResponse, Status>>(16);
        let mut changed = found.hosted.host.subscribe();
        let mut unshared = found.unshared.subscribe();
        let mut presence = found.presence.subscribe();
        let present: Vec<Presence> = found.present.lock().expect("presence lock").values().cloned().collect();
        tokio::spawn(async move {
            for other in present.into_iter().filter(|other| other.device != me) {
                if sender.send(Ok(presence_event(other))).await.is_err() {
                    return;
                }
            }
            'stream: loop {
                loop {
                    let page = found.read_log(move |log| Ok((log.sequenced_after(cursor, PAGE)?, log.head()?))).await;
                    let (ops, head) = match page {
                        Ok(page) => page,
                        Err(error) => {
                            let _ = sender.send(Err(error)).await;
                            break 'stream;
                        }
                    };
                    let Some(last) = ops.last().and_then(|envelope| envelope.server_seq) else { break };
                    cursor = last;
                    let event = pb::subscribe_response::Event::Operations(pb::Operations {
                        ops: ops.iter().map(envelope_to_pb).collect(),
                        head,
                    });
                    if sender.send(Ok(pb::SubscribeResponse { event: Some(event) })).await.is_err() {
                        break 'stream;
                    }
                }
                // Presence Wakes the Stream Too, So It Rereads the Log Only on a Change.
                let mut woke = false;
                while !woke {
                    tokio::select! {
                        changes = changed.changed() => match changes {
                            Ok(()) => woke = true,
                            Err(_) => break 'stream,
                        },
                        _ = access.changed() => {
                            if let Err(refused) = service.check(&extensions, &graph, Role::Viewer) {
                                let _ = sender.send(Err(refused)).await;
                                break 'stream;
                            }
                        }
                        event = presence.recv() => match event {
                            Ok(event) if event.device != me => {
                                if sender.send(Ok(presence_event(event))).await.is_err() {
                                    break 'stream;
                                }
                            }
                            Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                            Err(broadcast::error::RecvError::Closed) => break 'stream,
                        },
                        _ = async { unshared.wait_for(|unshared| *unshared).await.map(drop) } => {
                            let _ = sender.send(Err(Status::not_found("the graph is no longer shared"))).await;
                            break 'stream;
                        }
                        () = sender.closed() => break 'stream,
                    }
                }
            }
            found.announce(Presence {
                device: me,
                name: service.name_of(&account),
                account,
                ..Presence::default()
            });
        });
        Ok(Response::new(Box::pin(tokio_stream::wrappers::ReceiverStream::new(receiver))))
    }

    async fn present(&self, request: Request<pb::PresentRequest>) -> Result<Response<pb::PresentResponse>, Status> {
        let graph = request.get_ref().graph.clone();
        let (found, Caller { id: device, account, .. }) = self.admit(&request, &graph, Role::Viewer)?;
        let present = request.into_inner();
        found.announce(Presence {
            device,
            name: self.name_of(&account),
            account,
            page: present.page,
            block: present.block,
            sealed: Vec::new(),
            online: true,
        });
        Ok(Response::new(pb::PresentResponse {}))
    }

    async fn get_blob(&self, request: Request<pb::GetBlobRequest>) -> Result<Response<pb::GetBlobResponse>, Status> {
        let graph = request.get_ref().graph.clone();
        let (found, _) = self.admit(&request, &graph, Role::Viewer)?;
        let request = request.into_inner();
        check_hash(&request.hash)?;
        // Whoever Asked Checks the Hash, Once the Last Part Is There.
        let read = move || match found.blobs.local_path(&request.hash) {
            Ok(path) => read_part(&path, request.offset, request.limit),
            Err(kastalia_blobs::Error::Missing(_)) => Err(Status::not_found("the host does not have that file")),
            Err(error) => Err(internal(error)),
        };
        Ok(Response::new(tokio::task::spawn_blocking(read).await.map_err(internal)??))
    }

    async fn put_blob(&self, request: Request<pb::PutBlobRequest>) -> Result<Response<pb::PutBlobResponse>, Status> {
        let graph = request.get_ref().graph.clone();
        let (found, _) = self.admit(&request, &graph, Role::Editor)?;
        let data = request.into_inner().data;
        let hash = tokio::task::spawn_blocking(move || found.blobs.put(&data))
            .await
            .map_err(|error| Status::internal(error.to_string()))?
            .map_err(internal)?;
        Ok(Response::new(pb::PutBlobResponse { hash }))
    }

    async fn begin_blob(&self, request: Request<pb::BeginBlobRequest>) -> Result<Response<pb::BeginBlobResponse>, Status> {
        let graph = request.get_ref().graph.clone();
        let (found, _) = self.admit(&request, &graph, Role::Editor)?;
        let pb::BeginBlobRequest { hash, size, .. } = request.into_inner();
        check_hash(&hash)?;
        let begun = move || -> Result<_, Status> {
            Ok(pb::BeginBlobResponse {
                stored: found.blobs.has(&hash).map_err(internal)?,
                received: found.incoming.received(&hash, size),
            })
        };
        Ok(Response::new(tokio::task::spawn_blocking(begun).await.map_err(internal)??))
    }

    async fn put_blob_part(&self, request: Request<pb::PutBlobPartRequest>) -> Result<Response<pb::PutBlobPartResponse>, Status> {
        let graph = request.get_ref().graph.clone();
        let (found, _) = self.admit(&request, &graph, Role::Editor)?;
        let part = request.into_inner();
        check_hash(&part.hash)?;
        let write = move || -> Result<_, Status> {
            if found.blobs.has(&part.hash).map_err(internal)? {
                return Ok(part.size);
            }
            match found.incoming.write(&part.hash, part.size, part.offset, &part.data).map_err(internal)? {
                Arrived::Part(received) => Ok(received),
                Arrived::Whole(file) => match found.blobs.adopt(file, &part.hash) {
                    Ok(()) => Ok(part.size),
                    Err(kastalia_blobs::Error::Corrupt(_)) => Err(Status::invalid_argument("the file does not match its content hash")),
                    Err(error) => Err(internal(error)),
                },
            }
        };
        let received = tokio::task::spawn_blocking(write).await.map_err(internal)??;
        Ok(Response::new(pb::PutBlobPartResponse { received }))
    }
}

/* === Public Functions === */

/// The presence id of the host's own person.
pub const HOST: &str = "host";

pub(crate) fn presence_from_pb(presence: pb::Presence) -> Presence {
    Presence {
        device: presence.device,
        name: presence.name,
        page: presence.page,
        block: presence.block,
        online: presence.online,
        account: presence.account,
        sealed: presence.sealed,
    }
}

/* === Private Functions === */

fn check_hash(hash: &str) -> Result<(), Status> {
    match hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        true => Ok(()),
        false => Err(Status::invalid_argument("not a content hash")),
    }
}

fn presence_event(presence: Presence) -> pb::SubscribeResponse {
    pb::SubscribeResponse {
        event: Some(pb::subscribe_response::Event::Presence(pb::Presence {
            device: presence.device,
            name: presence.name,
            page: presence.page,
            block: presence.block,
            online: presence.online,
            account: presence.account,
            sealed: presence.sealed,
        })),
    }
}

fn internal(error: impl std::fmt::Display) -> Status {
    Status::internal(error.to_string())
}
