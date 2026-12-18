/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Carries Kastalia's gRPC services between peers over iroh. A [`Peer`] is this installation's
//! endpoint: its id is the device's public key, and others dial it by that key, directly on a LAN,
//! through NAT hole punching, or through a relay that only forwards encrypted traffic.
//!
//! Each QUIC bidirectional stream carries one HTTP/2 connection, so tonic services and clients run
//! over it unchanged. A served request carries the authenticated [`Caller`] in its extensions. No
//! graph logic lives here.

/* === Modules === */

pub mod web;

/* === Re-Exports === */

pub use iroh::{EndpointAddr, EndpointId, PublicKey, RelayUrl, SecretKey, TransportAddr};

/* === Imports === */

// Standard Library Imports
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::task::{Context, Poll};

// Third Party Imports
use hyper_util::rt::TokioIo;
use iroh::endpoint::{Connection, RecvStream, SendStream, presets};
use iroh::{Endpoint, RelayMap, RelayMode};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tonic::service::Routes;
use tonic::transport::server::Connected;
use tonic::transport::{Channel, Server, Uri};

// Local Imports

/* === Constants === */

/// The protocol peers negotiate: version 1 of the sync service over HTTP/2 per stream.
pub const ALPN: &[u8] = b"kastalia/sync/1";

/// The largest gRPC message a peer accepts, enough for a large snapshot or attached file.
pub const MAX_MESSAGE: usize = 256 * 1024 * 1024;

/* === Type Aliases === */

pub type Result<T, E = Error> = std::result::Result<T, E>;

/* === Structs === */

/// Who is on the other end of a served request: the device key the QUIC handshake proved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Caller(pub EndpointId);

/// How a [`Peer`] reaches others.
#[derive(Clone, Debug)]
pub struct Options {
    pub relays: Relays,

    /// Publish this endpoint's addresses under its key and resolve others' the same way, through
    /// n0's DNS, so a key alone is enough to dial. Off, an address must carry a relay or a direct
    /// address.
    pub lookup: bool,

    /// The local UDP address to bind, such as `127.0.0.1:0` in tests; any address by default.
    pub bind: Option<SocketAddr>,
}

/// This installation's endpoint.
pub struct Peer {
    endpoint: Endpoint,
}

/// A running service on a [`Peer`]; dropping it stops accepting.
pub struct Serving {
    accept: JoinHandle<()>,
    server: JoinHandle<()>,
}

/// One bidirectional QUIC stream, as the byte stream of one HTTP/2 connection.
pub struct PeerStream {
    send: SendStream,
    recv: RecvStream,
    caller: Caller,
}

/* === Enums === */

/// The relays a [`Peer`] uses when a direct path is not possible.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Relays {
    /// n0's public relays: free and need no setup, rate-limited, meant for hobby use.
    #[default]
    Default,

    /// Relays an organization runs, such as `kastalia-server relay`.
    Custom(Vec<RelayUrl>),

    /// Direct connections only, such as on one LAN.
    Disabled,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("peer endpoint: {0}")]
    Bind(String),

    #[error("connecting to the peer: {0}")]
    Connect(String),

    #[error(transparent)]
    Transport(#[from] tonic::transport::Error),
}

/* === Implementations === */

impl Default for Options {
    fn default() -> Self {
        Self {
            relays: Relays::Default,
            lookup: true,
            bind: None,
        }
    }
}

impl Options {
    /// The default options, or [`Options::local`] when `KASTALIA_PEERS_LOCAL` is set, for testing
    /// on one machine.
    pub fn from_env() -> Self {
        match std::env::var_os("KASTALIA_PEERS_LOCAL") {
            Some(_) => Self::local(),
            None => Self::default(),
        }
    }

    /// Loopback only, with no relays and no lookup: for tests and for peers on one machine.
    pub fn local() -> Self {
        Self {
            relays: Relays::Disabled,
            lookup: false,
            bind: Some(SocketAddr::from(([127, 0, 0, 1], 0))),
        }
    }
}

impl Peer {
    /// Starts this installation's endpoint with its device key.
    pub async fn bind(key: SecretKey, options: &Options) -> Result<Self> {
        let mut builder = match options.lookup {
            true => Endpoint::builder(presets::N0),
            false => Endpoint::builder(presets::Minimal),
        };
        builder = builder.secret_key(key).alpns(vec![ALPN.to_vec()]).relay_mode(match &options.relays {
            Relays::Default => RelayMode::Default,
            Relays::Custom(urls) => RelayMode::Custom(RelayMap::from_iter(urls.iter().cloned())),
            Relays::Disabled => RelayMode::Disabled,
        });
        if let Some(bind) = options.bind {
            builder = builder.clear_ip_transports().bind_addr(bind).map_err(|error| Error::Bind(error.to_string()))?;
        }
        let endpoint = builder.bind().await.map_err(|error| Error::Bind(error.to_string()))?;
        Ok(Self { endpoint })
    }

    /// The device key others dial.
    pub fn id(&self) -> EndpointId {
        self.endpoint.id()
    }

    /// Everything a peer needs to dial this endpoint now: its key, its home relay and its direct
    /// addresses.
    pub fn addr(&self) -> EndpointAddr {
        self.endpoint.addr()
    }

    /// Waits until the endpoint has a home relay, so an address handed out can be dialled from
    /// anywhere. Returns at once without relays.
    pub async fn online(&self) {
        self.endpoint.online().await;
    }

    /// Serves `routes` to every peer that connects, each request carrying its [`Caller`].
    pub fn serve(&self, routes: Routes) -> Serving {
        let (streams, incoming) = mpsc::channel::<io::Result<PeerStream>>(16);
        let endpoint = self.endpoint.clone();
        let accept = tokio::spawn(async move {
            while let Some(incoming) = endpoint.accept().await {
                let streams = streams.clone();
                tokio::spawn(async move {
                    let connection = match incoming.await {
                        Ok(connection) => connection,
                        Err(error) => return tracing::debug!(%error, "peer handshake failed"),
                    };
                    accept_streams(connection, streams).await;
                });
            }
        });
        let server = tokio::spawn(async move {
            let incoming = tokio_stream::wrappers::ReceiverStream::new(incoming);
            let served = Server::builder().add_routes(routes).serve_with_incoming(incoming).await;
            if let Err(error) = served {
                tracing::warn!(%error, "peer service stopped");
            }
        });
        Serving { accept, server }
    }

    /// A gRPC channel to the peer at `addr`. Each HTTP/2 connection the channel opens is a new
    /// stream on one QUIC connection, dialled again when it drops.
    pub async fn channel(&self, addr: EndpointAddr) -> Result<Channel> {
        let endpoint = self.endpoint.clone();
        let connector = tower::service_fn(move |_: Uri| {
            let (endpoint, addr) = (endpoint.clone(), addr.clone());
            async move { open(&endpoint, addr).await }
        });
        Ok(tonic::transport::Endpoint::from_static("http://kastalia.peer").connect_with_connector(connector).await?)
    }

    /// Opens a stream to the peer at `addr`, as the byte stream of one HTTP/2 connection.
    pub async fn open(&self, addr: EndpointAddr) -> io::Result<TokioIo<PeerStream>> {
        open(&self.endpoint, addr).await
    }

    /// Closes every connection and the endpoint.
    pub async fn close(&self) {
        self.endpoint.close().await;
    }
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.accept.abort();
        self.server.abort();
    }
}

impl PeerStream {
    pub fn caller(&self) -> Caller {
        self.caller
    }
}

impl Connected for PeerStream {
    type ConnectInfo = Caller;

    fn connect_info(&self) -> Caller {
        self.caller
    }
}

impl AsyncRead for PeerStream {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.recv).poll_read(cx, buf)
    }
}

impl AsyncWrite for PeerStream {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.send).poll_write(cx, buf).map_err(io::Error::other)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.send).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.send).poll_shutdown(cx)
    }
}

/* === Public Functions === */

/// The caller of a served request.
pub fn caller<T>(request: &tonic::Request<T>) -> Option<Caller> {
    request.extensions().get::<Caller>().copied()
}

/* === Private Functions === */

async fn open(endpoint: &Endpoint, addr: EndpointAddr) -> io::Result<TokioIo<PeerStream>> {
    let connection = endpoint.connect(addr, ALPN).await.map_err(|error| io::Error::other(error.to_string()))?;
    let caller = Caller(connection.remote_id());
    let (send, recv) = connection.open_bi().await.map_err(io::Error::other)?;
    Ok(TokioIo::new(PeerStream { send, recv, caller }))
}

/// Hands every stream the peer opens on `connection` to the server, until it closes.
async fn accept_streams(connection: Connection, streams: mpsc::Sender<io::Result<PeerStream>>) {
    let caller = Caller(connection.remote_id());
    loop {
        match connection.accept_bi().await {
            Ok((send, recv)) => {
                if streams.send(Ok(PeerStream { send, recv, caller })).await.is_err() {
                    return;
                }
            }
            Err(error) => return tracing::debug!(%error, peer = %caller.0, "peer connection closed"),
        }
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use kastalia_protocol::sync::v1 as sync;

    /// Answers Hello with the caller's key as the host name, to show the caller arrives.
    struct Echo;

    #[tonic::async_trait]
    impl sync::sync_service_server::SyncService for Echo {
        type SubscribeStream = tokio_stream::Empty<Result<sync::SubscribeResponse, tonic::Status>>;

        async fn hello(&self, request: tonic::Request<sync::HelloRequest>) -> Result<tonic::Response<sync::HelloResponse>, tonic::Status> {
            let caller = caller(&request).ok_or_else(|| tonic::Status::unauthenticated("no caller"))?;
            let token = request.metadata().get("authorization").and_then(|value| value.to_str().ok()).unwrap_or_default().to_owned();
            Ok(tonic::Response::new(sync::HelloResponse {
                host_name: caller.0.to_string(),
                graph_name: format!("{}|{token}", request.into_inner().graph),
                ..Default::default()
            }))
        }

        async fn join(&self, _: tonic::Request<sync::JoinRequest>) -> Result<tonic::Response<sync::JoinResponse>, tonic::Status> {
            Err(tonic::Status::unimplemented("join"))
        }

        async fn get_snapshot(
            &self, _: tonic::Request<sync::GetSnapshotRequest>,
        ) -> Result<tonic::Response<sync::GetSnapshotResponse>, tonic::Status> {
            Err(tonic::Status::unimplemented("snapshot"))
        }

        async fn push(&self, _: tonic::Request<sync::PushRequest>) -> Result<tonic::Response<sync::PushResponse>, tonic::Status> {
            Err(tonic::Status::unimplemented("push"))
        }

        async fn pull(&self, _: tonic::Request<sync::PullRequest>) -> Result<tonic::Response<sync::PullResponse>, tonic::Status> {
            Err(tonic::Status::unimplemented("pull"))
        }

        async fn subscribe(
            &self, _: tonic::Request<sync::SubscribeRequest>,
        ) -> Result<tonic::Response<Self::SubscribeStream>, tonic::Status> {
            Ok(tonic::Response::new(tokio_stream::empty()))
        }

        async fn present(&self, _: tonic::Request<sync::PresentRequest>) -> Result<tonic::Response<sync::PresentResponse>, tonic::Status> {
            Ok(tonic::Response::new(sync::PresentResponse {}))
        }

        async fn get_blob(&self, _: tonic::Request<sync::GetBlobRequest>) -> Result<tonic::Response<sync::GetBlobResponse>, tonic::Status> {
            Err(tonic::Status::unimplemented("blob"))
        }

        async fn put_blob(&self, _: tonic::Request<sync::PutBlobRequest>) -> Result<tonic::Response<sync::PutBlobResponse>, tonic::Status> {
            Err(tonic::Status::unimplemented("blob"))
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_peer_dialled_by_key_sees_the_caller_key() {
        let host = Peer::bind(SecretKey::generate(), &Options::local()).await.unwrap();
        let _serving = host.serve(Routes::new(sync::sync_service_server::SyncServiceServer::new(Echo)));
        let guest_key = SecretKey::generate();
        let guest_id = guest_key.public();
        let guest = Peer::bind(guest_key, &Options::local()).await.unwrap();
        let channel = guest.channel(host.addr()).await.unwrap();
        let mut client = sync::sync_service_client::SyncServiceClient::new(channel);
        for _ in 0..2 {
            let answer = client.hello(sync::HelloRequest { graph: "g".into() }).await.unwrap().into_inner();
            assert_eq!(answer.host_name, guest_id.to_string());
            assert_eq!(answer.graph_name, "g|");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_tunnel_carries_the_bearer_token_to_a_server_behind_its_address() {
        let host = Peer::bind(SecretKey::generate(), &Options::local()).await.unwrap();
        let _serving = host.serve(Routes::new(sync::sync_service_server::SyncServiceServer::new(Echo)));
        let url = web::tunnel_url(&host.addr());
        assert!(url.starts_with("iroh:"));
        let addr = web::parse_tunnel(&url).unwrap();
        assert_eq!(addr.id, host.id());
        let guest = std::sync::Arc::new(Peer::bind(SecretKey::generate(), &Options::local()).await.unwrap());
        let transport = web::tunnel(move || std::future::ready(Ok(std::sync::Arc::clone(&guest))), addr, "secret").unwrap();
        let mut client = sync::sync_service_client::SyncServiceClient::new(transport);
        let answer = client.hello(sync::HelloRequest { graph: "g".into() }).await.unwrap().into_inner();
        assert_eq!(answer.graph_name, "g|Bearer secret");
        assert!(web::parse_tunnel("https://example.com").is_none());
    }
}
