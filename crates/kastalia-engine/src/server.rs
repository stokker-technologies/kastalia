/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Serves the graph service on a loopback port from a thread of its own, with its own Tokio runtime,
// so the app's thread never runs network code. Every call must carry the server's bearer token,
// which only processes of the same user can read from the endpoint file.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

// Third Party Imports
use kastalia_protocol::graph::v1::graph_service_server::GraphServiceServer;
use tokio::sync::oneshot;
use tonic::transport::server::TcpIncoming;
use tonic::{Request, Status};

// Local Imports
use crate::error::Result;
use crate::host::Host;
use crate::service::GraphServer;
use kastalia_protocol::Endpoint;

/* === Constants === */

/// The largest message either side accepts, which bounds an attached file.
pub const MESSAGE_LIMIT: usize = 256 * 1024 * 1024;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Where and how to serve.
#[derive(Clone, Debug)]
pub struct ServerOptions {
    /// The address to listen on; a loopback address with port 0 by default, so the system picks a
    /// free port.
    pub address: SocketAddr,

    /// The bearer token; a fresh random one when `None`.
    pub token: Option<String>,

    /// Whether to write the endpoint file beside the graph's database so local clients find it.
    pub endpoint_file: bool,
}

/// A running server; dropping it stops the server and removes its endpoint file.
pub struct Server {
    url: String,
    token: String,
    endpoint: Option<PathBuf>,
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Default for ServerOptions {
    fn default() -> Self {
        Self {
            address: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            token: None,
            endpoint_file: true,
        }
    }
}

impl Server {
    /// Starts serving the graph behind `host`. `database` is the graph's database file, beside which
    /// the endpoint file goes and whose commits by other connections wake change watches; `None`
    /// for a graph in memory.
    pub fn start(host: Host, database: Option<&Path>, options: ServerOptions) -> Result<Self> {
        if let Some(database) = database {
            host.follow(database)?;
        }
        let listener = std::net::TcpListener::bind(options.address)?;
        listener.set_nonblocking(true)?;
        let url = format!("http://{}", listener.local_addr()?);
        let token = options.token.unwrap_or_else(fresh_token);
        let expected = format!("Bearer {token}");
        let graph = GraphServiceServer::new(GraphServer::new(host))
            .max_decoding_message_size(MESSAGE_LIMIT)
            .max_encoding_message_size(MESSAGE_LIMIT);
        let service = tonic::service::interceptor::InterceptedService::new(graph, move |request: Request<()>| {
            let given = request.metadata().get("authorization").map(|value| value.as_bytes()).unwrap_or_default();
            match same(given, expected.as_bytes()) {
                true => Ok(request),
                false => Err(Status::unauthenticated("a valid bearer token is required")),
            }
        });
        let (shutdown, stopped) = oneshot::channel::<()>();
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("kastalia-serve").enable_all().build()?;
        let thread = std::thread::Builder::new().name("kastalia-server".into()).spawn(move || {
            runtime.block_on(async move {
                let incoming = match tokio::net::TcpListener::from_std(listener) {
                    // Without No-Delay, Replies Larger Than One Segment Wait on Delayed Acks.
                    Ok(listener) => TcpIncoming::from(listener).with_nodelay(Some(true)),
                    Err(error) => {
                        tracing::error!(%error, "cannot listen for the graph service");
                        return;
                    }
                };
                // Stopping Drops Open Connections Rather Than Waiting for Clients to Hang Up, and
                // Dropping the Runtime Then Ends Their Tasks.
                let serving = tonic::transport::Server::builder().add_service(service).serve_with_incoming(incoming);
                tokio::select! {
                    served = serving => {
                        if let Err(error) = served {
                            tracing::error!(%error, "the graph service stopped");
                        }
                    }
                    _ = stopped => {}
                }
            });
        })?;
        let endpoint = match (options.endpoint_file, database) {
            (true, Some(database)) => Some(
                Endpoint {
                    url: url.clone(),
                    token: token.clone(),
                    pid: std::process::id(),
                }
                .write(database)?,
            ),
            _ => None,
        };
        tracing::info!(%url, "serving the graph");
        Ok(Self {
            url,
            token,
            endpoint,
            shutdown: Some(shutdown),
            thread: Some(thread),
        })
    }

    /// The address clients connect to, such as `http://127.0.0.1:50211`.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The bearer token clients send.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// Stops serving and waits for the server thread.
    pub fn stop(mut self) {
        self.halt();
    }

    fn halt(&mut self) {
        if let Some(endpoint) = self.endpoint.take() {
            let _ = std::fs::remove_file(endpoint);
        }
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.halt();
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// 256 bits from the operating system's generator, as hexadecimal.
fn fresh_token() -> String {
    format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

/// Compares two byte strings in time that depends only on their lengths.
fn same(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len() && left.iter().zip(right).fold(0, |difference, (a, b)| difference | (a ^ b)) == 0
}

/* === Tests === */
