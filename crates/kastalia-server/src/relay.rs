/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The sync service for the graphs the server keeps for accounts. Every such graph is end-to-end
// encrypted, so the server never opens it: it keeps an append-only log of the sealed, signed
// operations members upload, numbers each on receipt and streams the log back, and keeps sealed
// files under the locators members compute. Graphs shared from the app's own PC still go to the
// [`HostService`], which the [`SyncRouter`] picks for the graphs it serves.

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};

// Third Party Imports
use kastalia_crypto::envelope::{Header, signing_message};
use kastalia_crypto::{DevicePublic, Signature};
use kastalia_engine::service::MESSAGE_LIMIT as MAX_MESSAGE;
use kastalia_engine::sync::parts::{Arrived, Incoming, read_part};
use kastalia_engine::sync::sealed::{ENCRYPTION_HEADER, MEMBERS_HEADER, SEALED};
use kastalia_engine::sync::{Caller, Gate, HostService, Presence, Role};
use kastalia_protocol::sync::v1::{self as pb, sync_service_server::SyncService, sync_service_server::SyncServiceServer};
use kastalia_storage::control::Control;
use kastalia_storage::relay::{self, Relay, Sealed};
use tempfile::NamedTempFile;
use tokio::sync::{broadcast, mpsc, watch};
use tokio_stream::Stream;
use tonic::service::Routes;
use tonic::{Request, Response, Status};

// Local Imports
use crate::plans::Quota;
use kastalia_domain::NodeId;

/* === Constants === */

/// The most operations one pull or stream message carries.
const PAGE: usize = 1_000;

/// The longest sealed message about where someone is.
const MAX_PRESENCE: usize = 1024;

/// The folder of sealed files in a relayed graph's folder.
pub(crate) const FILES: &str = "sealed";

/* === Type Aliases === */

type Stream_ = Pin<Box<dyn Stream<Item = Result<pb::SubscribeResponse, Status>> + Send>>;

/* === Structs === */

/// The relayed graphs, by id.
#[derive(Clone)]
pub(crate) struct Relays {
    shared: Arc<Shared>,
}

/// The sync service the server answers: the host service for graphs shared from this device, the
/// relay for every other graph.
#[derive(Clone)]
pub(crate) struct SyncRouter {
    pub(crate) host: HostService,
    pub(crate) relays: Relays,
}

/// A closed graph, until the last stream following it lets go of its log and files.
pub(crate) struct Released(Weak<Graph>);

impl Released {
    /// Whether a stream still holds the graph open.
    pub(crate) fn held(&self) -> bool {
        self.0.strong_count() > 0
    }
}

struct Shared {
    gate: Box<dyn Gate>,
    control: Arc<Mutex<Control>>,
    host_name: String,
    quota: Arc<Quota>,
    graphs: RwLock<HashMap<String, Arc<Graph>>>,
}

struct Graph {
    log: Mutex<Relay>,
    files: PathBuf,

    /// Files whose parts are still arriving.
    incoming: Incoming,

    /// The bytes the log and the sealed files take up.
    log_size: AtomicU64,
    files_size: AtomicU64,

    /// The newest number in the log, which wakes live streams.
    head: watch::Sender<i64>,

    /// Set once the graph closes, which ends its live streams.
    closed: watch::Sender<bool>,

    /// Bumped when someone loses access, so live streams check whether theirs still stands.
    access: watch::Sender<u64>,
    presence: broadcast::Sender<Presence>,
    present: Mutex<HashMap<String, Presence>>,
}

/* === Implementations === */

impl Relays {
    pub(crate) fn new(host_name: &str, control: Arc<Mutex<Control>>, gate: impl Gate, quota: Arc<Quota>) -> Self {
        Self {
            shared: Arc::new(Shared {
                gate: Box::new(gate),
                control,
                host_name: host_name.to_owned(),
                quota,
                graphs: RwLock::new(HashMap::new()),
            }),
        }
    }

    /// Starts relaying the graph `id` from `folder`, making its log on first use.
    pub(crate) fn open(&self, id: &str, folder: &Path) -> crate::Result<()> {
        let log = Relay::open(folder.join(relay::FILE), id)?;
        let files = folder.join(FILES);
        std::fs::create_dir_all(&files)?;
        let incoming = Incoming::open(&files)?;
        let head = log.head()?;
        let stored = std::fs::read_dir(&files)?.map(|file| Ok(file?.metadata()?.len())).sum::<std::io::Result<u64>>()?;
        let graph = Arc::new(Graph {
            log_size: AtomicU64::new(log.size()?),
            files_size: AtomicU64::new(stored),
            log: Mutex::new(log),
            files,
            incoming,
            head: watch::channel(head).0,
            closed: watch::channel(false).0,
            access: watch::channel(0).0,
            presence: broadcast::channel(256).0,
            present: Mutex::new(HashMap::new()),
        });
        self.shared.graphs.write().expect("graphs lock").insert(id.to_owned(), graph);
        Ok(())
    }

    /// Stops relaying a graph; its streams end and its log closes once they have, which the
    /// returned handle tells.
    pub(crate) fn close(&self, id: &str) -> Option<Released> {
        let graph = self.shared.graphs.write().expect("graphs lock").remove(id)?;
        graph.closed.send_replace(true);
        Some(Released(Arc::downgrade(&graph)))
    }

    /// Ends the live streams of whoever may no longer open what they follow.
    pub(crate) fn access_changed(&self) {
        for graph in self.shared.graphs.read().expect("graphs lock").values() {
            graph.access.send_modify(|version| *version += 1);
        }
    }

    pub(crate) fn close_all(&self) {
        for (_, graph) in self.shared.graphs.write().expect("graphs lock").drain() {
            graph.closed.send_replace(true);
        }
    }

    pub(crate) fn relays(&self, id: &str) -> bool {
        self.shared.graphs.read().expect("graphs lock").contains_key(id)
    }

    /// The bytes a relayed graph takes up; 0 for one the server does not relay.
    pub(crate) fn size(&self, id: &str) -> u64 {
        let graphs = self.shared.graphs.read().expect("graphs lock");
        graphs
            .get(id)
            .map_or(0, |graph| graph.log_size.load(Ordering::Relaxed) + graph.files_size.load(Ordering::Relaxed) + graph.incoming.bytes())
    }

    fn graph(&self, id: &str) -> Option<Arc<Graph>> {
        self.shared.graphs.read().expect("graphs lock").get(id).cloned()
    }

    /// The graph a request names and its caller; refuses a caller without the role `needs`.
    fn admit<T>(&self, request: &Request<T>, graph: &str, needs: Role) -> Result<(Arc<Graph>, Caller), Status> {
        let caller = self.check(request.extensions(), graph, needs)?;
        let found = self.graph(graph).ok_or_else(|| Status::unavailable("the server is not serving this graph right now"))?;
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

    /// Whether `signer` may have signed an operation for `graph`: a device this server does not
    /// know, which another server enrolled, or one whose account may edit the graph here.
    fn signer_may_write(&self, graph: &str, signer: &[u8]) -> Result<bool, Status> {
        let control = self.shared.control.lock().expect("control lock");
        let found = control.device_for_signer(signer).map_err(unavailable)?;
        match found {
            None => Ok(true),
            Some((_, _, true)) => Ok(false),
            Some((_, account, false)) => Ok(control.role(graph, &account).map_err(unavailable)?.is_some_and(Role::can_edit)),
        }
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

    async fn read<R: Send + 'static>(
        self: &Arc<Self>, read: impl FnOnce(&mut Relay) -> kastalia_storage::Result<R> + Send + 'static,
    ) -> Result<R, Status> {
        let graph = Arc::clone(self);
        tokio::task::spawn_blocking(move || read(&mut graph.log.lock().expect("log lock"))).await.map_err(internal)?.map_err(internal)
    }

    fn file(&self, locator: &str) -> Result<PathBuf, Status> {
        if locator.len() != 64 || !locator.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()) {
            return Err(Status::invalid_argument("not a file locator"));
        }
        Ok(self.files.join(locator))
    }

    /// Moves a whole sealed file of `size` bytes to `path`, once the disk holds it, unless one is there
    /// already.
    fn store(&self, file: NamedTempFile, path: &Path, size: u64) -> std::io::Result<()> {
        file.as_file().sync_all()?;
        match file.persist_noclobber(path) {
            Ok(_) => {
                self.files_size.fetch_add(size, Ordering::Relaxed);
                Ok(())
            }
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error.error),
        }
    }
}

#[tonic::async_trait]
impl SyncService for Relays {
    type SubscribeStream = Stream_;

    async fn hello(&self, request: Request<pb::HelloRequest>) -> Result<Response<pb::HelloResponse>, Status> {
        let graph = request.get_ref().graph.clone();
        let (found, caller) = self.admit(&request, &graph, Role::Viewer)?;
        let (head, generation) = found.read(|log| Ok((log.head()?, log.generation()?))).await?;
        let mut response = Response::new(pb::HelloResponse {
            role: kastalia_engine::sync::convert::role_to_pb(Some(caller.role)) as i32,
            head,
            host_name: self.shared.host_name.clone(),
            // Sealed: Members Have It From the Account Service.
            graph_name: String::new(),
        });
        let metadata = response.metadata_mut();
        metadata.insert("kastalia-account", caller.account.parse().map_err(internal)?);
        metadata.insert("kastalia-generation", generation.parse().map_err(internal)?);
        metadata.insert(ENCRYPTION_HEADER, SEALED.parse().map_err(internal)?);
        let mark = self.shared.control.lock().expect("control lock").members_mark(&graph).map_err(internal)?;
        metadata.insert(MEMBERS_HEADER, mark.parse().map_err(internal)?);
        Ok(response)
    }

    async fn join(&self, _: Request<pb::JoinRequest>) -> Result<Response<pb::JoinResponse>, Status> {
        Err(Status::unimplemented("join a graph with a share code instead"))
    }

    async fn get_snapshot(&self, _: Request<pb::GetSnapshotRequest>) -> Result<Response<pb::GetSnapshotResponse>, Status> {
        Err(Status::unimplemented("this graph is end-to-end encrypted: pull its log instead"))
    }

    async fn push(&self, request: Request<pb::PushRequest>) -> Result<Response<pb::PushResponse>, Status> {
        let graph = request.get_ref().graph.clone();
        let (found, caller) = self.admit(&request, &graph, Role::Editor)?;
        let mut sealed = Vec::new();
        for op in request.into_inner().ops {
            let checked = check(&graph, op)?;
            if !self.signer_may_write(&graph, &checked.signer)? {
                return Err(Status::permission_denied("a device that may not edit this graph signed an operation"));
            }
            sealed.push(checked);
        }
        if sealed.is_empty() {
            return Ok(Response::new(pb::PushResponse::default()));
        }
        let extra = sealed.iter().map(|op| (op.sealed.len() + op.signature.len() + op.signer.len()) as u64).sum();
        self.shared.quota.room(self, &graph, extra)?;
        let uploader = caller.id.clone();
        let (numbers, head, size) = found
            .read(move |log| {
                // The Same Id Signed Over Other Bytes Is Refused Whole, So Nothing Half-Lands.
                for op in &sealed {
                    if log.conflicts(op)? {
                        return Ok(Err(format!("operation {}:{} was already stored with other content", op.device, op.counter)));
                    }
                }
                let numbers = log.append(&uploader, &sealed)?;
                let acks: Vec<_> = sealed
                    .iter()
                    .zip(numbers)
                    .map(|(op, seq)| pb::Ack {
                        device: op.device.clone(),
                        counter: op.counter,
                        seq,
                    })
                    .collect();
                Ok(Ok((acks, log.head()?, log.size()?)))
            })
            .await?
            .map_err(Status::invalid_argument)?;
        found.log_size.store(size, Ordering::Relaxed);
        found.head.send_if_modified(|old| std::mem::replace(old, head) != head);
        Ok(Response::new(pb::PushResponse { acks: numbers }))
    }

    async fn pull(&self, request: Request<pb::PullRequest>) -> Result<Response<pb::PullResponse>, Status> {
        let graph = request.get_ref().graph.clone();
        let (found, _) = self.admit(&request, &graph, Role::Viewer)?;
        let pull = request.into_inner();
        let limit = usize::try_from(pull.limit).unwrap_or(PAGE).clamp(1, PAGE);
        let (ops, head) = found.read(move |log| Ok((log.after(pull.after, limit)?, log.head()?))).await?;
        Ok(Response::new(pb::PullResponse {
            ops: ops.into_iter().map(to_pb).collect(),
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
        let mut head = found.head.subscribe();
        let mut closed = found.closed.subscribe();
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
                    let page = found.read(move |log| Ok((log.after(cursor, PAGE)?, log.head()?))).await;
                    let (ops, newest) = match page {
                        Ok(page) => page,
                        Err(error) => {
                            let _ = sender.send(Err(error)).await;
                            break 'stream;
                        }
                    };
                    let Some(last) = ops.last().map(|op| op.seq) else { break };
                    cursor = last;
                    let event = pb::subscribe_response::Event::Operations(pb::Operations {
                        ops: ops.into_iter().map(to_pb).collect(),
                        head: newest,
                    });
                    if sender.send(Ok(pb::SubscribeResponse { event: Some(event) })).await.is_err() {
                        break 'stream;
                    }
                }
                let mut woke = false;
                while !woke {
                    tokio::select! {
                        changed = head.changed() => match changed {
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
                        _ = async { closed.wait_for(|closed| *closed).await.map(drop) } => {
                            let _ = sender.send(Err(Status::not_found("the server no longer serves this graph"))).await;
                            break 'stream;
                        }
                        () = sender.closed() => break 'stream,
                    }
                }
            }
            found.announce(Presence {
                device: me,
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
        if !present.page.is_empty() || !present.block.is_empty() || present.sealed.len() > MAX_PRESENCE {
            return Err(Status::invalid_argument("this graph is end-to-end encrypted: seal where you are"));
        }
        found.announce(Presence {
            device,
            account,
            sealed: present.sealed,
            online: true,
            ..Presence::default()
        });
        Ok(Response::new(pb::PresentResponse {}))
    }

    async fn get_blob(&self, request: Request<pb::GetBlobRequest>) -> Result<Response<pb::GetBlobResponse>, Status> {
        let graph = request.get_ref().graph.clone();
        let (found, _) = self.admit(&request, &graph, Role::Viewer)?;
        let pb::GetBlobRequest { hash, offset, limit, .. } = request.into_inner();
        let path = found.file(&hash)?;
        Ok(Response::new(tokio::task::spawn_blocking(move || read_part(&path, offset, limit)).await.map_err(internal)??))
    }

    async fn put_blob(&self, request: Request<pb::PutBlobRequest>) -> Result<Response<pb::PutBlobResponse>, Status> {
        let graph = request.get_ref().graph.clone();
        let (found, _) = self.admit(&request, &graph, Role::Editor)?;
        let put = request.into_inner();
        if put.locator.is_empty() {
            return Err(Status::invalid_argument("this graph is end-to-end encrypted: upload sealed files under their locator"));
        }
        let path = found.file(&put.locator)?;
        let size = put.data.len() as u64;
        if !path.exists() {
            self.shared.quota.room(self, &graph, size)?;
        }
        let written = move || {
            let mut file = found.incoming.file()?;
            file.write_all(&put.data)?;
            found.store(file, &path, size)
        };
        tokio::task::spawn_blocking(written).await.map_err(internal)?.map_err(internal)?;
        Ok(Response::new(pb::PutBlobResponse { hash: put.locator }))
    }

    async fn begin_blob(&self, request: Request<pb::BeginBlobRequest>) -> Result<Response<pb::BeginBlobResponse>, Status> {
        let graph = request.get_ref().graph.clone();
        let (found, _) = self.admit(&request, &graph, Role::Editor)?;
        let pb::BeginBlobRequest { hash, size, .. } = request.into_inner();
        if found.file(&hash)?.exists() {
            return Ok(Response::new(pb::BeginBlobResponse { stored: true, received: 0 }));
        }
        let received = found.incoming.received(&hash, size);
        // A File That Will Not Fit Is Refused Before Any of It Is Sent.
        self.shared.quota.room(self, &graph, size.saturating_sub(received))?;
        Ok(Response::new(pb::BeginBlobResponse { stored: false, received }))
    }

    async fn put_blob_part(&self, request: Request<pb::PutBlobPartRequest>) -> Result<Response<pb::PutBlobPartResponse>, Status> {
        let graph = request.get_ref().graph.clone();
        let (found, _) = self.admit(&request, &graph, Role::Editor)?;
        let part = request.into_inner();
        let path = found.file(&part.hash)?;
        if path.exists() {
            return Ok(Response::new(pb::PutBlobPartResponse { received: part.size }));
        }
        self.shared.quota.room(self, &graph, part.data.len() as u64)?;
        let write = move || match found.incoming.write(&part.hash, part.size, part.offset, &part.data)? {
            Arrived::Part(received) => Ok(received),
            Arrived::Whole(file) => found.store(file, &path, part.size).map(|()| part.size),
        };
        let received = tokio::task::spawn_blocking(write).await.map_err(internal)?.map_err(internal)?;
        Ok(Response::new(pb::PutBlobPartResponse { received }))
    }
}

#[tonic::async_trait]
impl SyncService for SyncRouter {
    type SubscribeStream = Stream_;

    async fn hello(&self, request: Request<pb::HelloRequest>) -> Result<Response<pb::HelloResponse>, Status> {
        match self.hosts(&request.get_ref().graph) {
            true => self.host.hello(request).await,
            false => self.relays.hello(request).await,
        }
    }

    async fn join(&self, request: Request<pb::JoinRequest>) -> Result<Response<pb::JoinResponse>, Status> {
        match self.hosts(&request.get_ref().graph) {
            true => self.host.join(request).await,
            false => self.relays.join(request).await,
        }
    }

    async fn get_snapshot(&self, request: Request<pb::GetSnapshotRequest>) -> Result<Response<pb::GetSnapshotResponse>, Status> {
        match self.hosts(&request.get_ref().graph) {
            true => self.host.get_snapshot(request).await,
            false => self.relays.get_snapshot(request).await,
        }
    }

    async fn push(&self, request: Request<pb::PushRequest>) -> Result<Response<pb::PushResponse>, Status> {
        match self.hosts(&request.get_ref().graph) {
            true => self.host.push(request).await,
            false => self.relays.push(request).await,
        }
    }

    async fn pull(&self, request: Request<pb::PullRequest>) -> Result<Response<pb::PullResponse>, Status> {
        match self.hosts(&request.get_ref().graph) {
            true => self.host.pull(request).await,
            false => self.relays.pull(request).await,
        }
    }

    async fn subscribe(&self, request: Request<pb::SubscribeRequest>) -> Result<Response<Self::SubscribeStream>, Status> {
        match self.hosts(&request.get_ref().graph) {
            true => Ok(self.host.subscribe(request).await?.map(|stream| stream as Stream_)),
            false => self.relays.subscribe(request).await,
        }
    }

    async fn present(&self, request: Request<pb::PresentRequest>) -> Result<Response<pb::PresentResponse>, Status> {
        match self.hosts(&request.get_ref().graph) {
            true => self.host.present(request).await,
            false => self.relays.present(request).await,
        }
    }

    async fn get_blob(&self, request: Request<pb::GetBlobRequest>) -> Result<Response<pb::GetBlobResponse>, Status> {
        match self.hosts(&request.get_ref().graph) {
            true => self.host.get_blob(request).await,
            false => self.relays.get_blob(request).await,
        }
    }

    async fn put_blob(&self, request: Request<pb::PutBlobRequest>) -> Result<Response<pb::PutBlobResponse>, Status> {
        match self.hosts(&request.get_ref().graph) {
            true => self.host.put_blob(request).await,
            false => self.relays.put_blob(request).await,
        }
    }

    async fn begin_blob(&self, request: Request<pb::BeginBlobRequest>) -> Result<Response<pb::BeginBlobResponse>, Status> {
        match self.hosts(&request.get_ref().graph) {
            true => self.host.begin_blob(request).await,
            false => self.relays.begin_blob(request).await,
        }
    }

    async fn put_blob_part(&self, request: Request<pb::PutBlobPartRequest>) -> Result<Response<pb::PutBlobPartResponse>, Status> {
        match self.hosts(&request.get_ref().graph) {
            true => self.host.put_blob_part(request).await,
            false => self.relays.put_blob_part(request).await,
        }
    }
}

impl SyncRouter {
    /// The gRPC routes to serve.
    pub(crate) fn routes(&self) -> Routes {
        Routes::new(SyncServiceServer::new(self.clone()).max_decoding_message_size(MAX_MESSAGE).max_encoding_message_size(MAX_MESSAGE))
    }

    /// Whether the graph is one this device shares from the app, rather than one the server relays.
    fn hosts(&self, graph: &str) -> bool {
        NodeId::parse(graph).is_some_and(|id| self.host.is_shared(id)) && !self.relays.relays(graph)
    }
}

/* === Private Functions === */

/// The sealed operation a message carries, once its signature checks out over its clear fields.
fn check(graph: &str, op: pb::Envelope) -> Result<Sealed, Status> {
    if op.sealed.is_empty() {
        return Err(Status::invalid_argument("this graph is end-to-end encrypted: upload sealed operations only"));
    }
    if NodeId::parse(&op.device).is_none() || op.counter <= 0 {
        return Err(Status::invalid_argument("malformed operation"));
    }
    let id = op.counter.to_string();
    let clock = op.hlc.to_be_bytes();
    let header = Header {
        graph,
        id: &id,
        device: &op.device,
        clock: &clock,
    };
    let signer = DevicePublic(op.signer.as_slice().try_into().map_err(|_| Status::invalid_argument("malformed signer"))?);
    let signature = Signature::from_slice(&op.signature).map_err(|_| Status::invalid_argument("malformed signature"))?;
    signer
        .verify(&signing_message(&header, &op.sealed), &signature)
        .map_err(|_| Status::invalid_argument("an operation's signature does not match"))?;
    Ok(Sealed {
        device: op.device,
        counter: op.counter,
        hlc: op.hlc,
        epoch: op.epoch,
        sealed: op.sealed,
        signature: op.signature,
        signer: op.signer,
        seq: 0,
    })
}

fn to_pb(op: Sealed) -> pb::Envelope {
    pb::Envelope {
        device: op.device,
        counter: op.counter,
        hlc: op.hlc,
        epoch: op.epoch,
        sealed: op.sealed,
        signature: op.signature,
        signer: op.signer,
        seq: op.seq,
        ..pb::Envelope::default()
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

fn unavailable(error: impl std::fmt::Display) -> Status {
    Status::unavailable(format!("the server cannot check access right now: {error}"))
}

fn internal(error: impl std::fmt::Display) -> Status {
    Status::internal(error.to_string())
}
