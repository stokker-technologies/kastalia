/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The graph service that SDKs, agents and the MCP server call, on the server's own listener. Each
// open graph is attached with a bearer token of its own, written to the endpoint file beside its
// database, and the token picks the graph a call goes to. `serve_graph` runs a server of its own
// for one graph, for `kastalia serve` and tests.

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::convert::Infallible;
use std::future::Future;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::task::{Context, Poll};
use std::thread::JoinHandle;

// Third Party Imports
use axum::body::Body;
use http::header::AUTHORIZATION;
use kastalia_protocol::Endpoint;
use kastalia_protocol::graph::v1::graph_service_server::GraphServiceServer;
use tokio::sync::oneshot;

// Local Imports
use crate::agents::Agents;
use crate::config::Config;
use crate::secret;
use crate::server::{Result, Server};
use kastalia_engine::Host;
use kastalia_engine::service::{GraphServer, MESSAGE_LIMIT};

/* === Constants === */

/// The path every graph service call starts with.
pub(crate) const PREFIX: &str = "/kastalia.graph.v1.GraphService/";

/// What a call without a graph's token gets.
const NO_TOKEN: &str = "a valid bearer token is required";

/// What a device signed in to this server gets when it asks to read or export a graph here.
const SEALED: &str = "this server keeps graphs encrypted and has no key to read them; do this on one of your devices, where \
                      `kastalia export` fetches the graph and exports it";

/* === Structs === */

/// The attached graphs' services, by the hash of their token.
#[derive(Clone, Default)]
pub(crate) struct GraphRoutes {
    graphs: Arc<RwLock<HashMap<String, GraphServiceServer<GraphServer>>>>,
}

/// The graph service on the server's listener: each call goes to the graph its token names.
#[derive(Clone)]
pub(crate) struct GraphCalls {
    server: Server,
}

/// A graph attached to the server's graph service; dropping it detaches the graph and removes its
/// endpoint file.
pub struct Attached {
    routes: GraphRoutes,
    key: String,
    token: String,
    endpoint: Option<PathBuf>,
    offered: Option<Arc<Agents>>,
}

/// Where and how [`serve_graph`] serves.
#[derive(Clone, Debug)]
pub struct GraphOptions {
    /// The address to listen on; a loopback address with port 0 by default, so the system picks a
    /// free port.
    pub address: SocketAddr,

    /// The bearer token; a fresh random one when `None`.
    pub token: Option<String>,

    /// Whether to write the endpoint file beside the graph's database so local clients find it.
    pub endpoint_file: bool,
}

/// A server of its own for one graph; dropping it stops the server and removes the endpoint file.
pub struct Serving {
    url: String,
    token: String,
    attached: Option<Attached>,
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

/* === Implementations === */

impl GraphRoutes {
    fn insert(&self, key: String, service: GraphServiceServer<GraphServer>) {
        self.graphs.write().expect("graph routes lock").insert(key, service);
    }

    fn remove(&self, key: &str) {
        self.graphs.write().expect("graph routes lock").remove(key);
    }

    fn find(&self, request: &http::Request<Body>) -> Option<GraphServiceServer<GraphServer>> {
        self.graphs.read().expect("graph routes lock").get(&secret::hash(bearer(request)?)).cloned()
    }
}

impl GraphCalls {
    pub(crate) fn new(server: Server) -> Self {
        Self { server }
    }
}

impl tower::Service<http::Request<Body>> for GraphCalls {
    type Response = http::Response<tonic::body::Body>;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Infallible>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: http::Request<Body>) -> Self::Future {
        if let Some(mut service) = self.server.graph_routes().find(&request) {
            return Box::pin(async move { tower::Service::call(&mut service, request).await });
        }
        let server = self.server.clone();
        let token = bearer(&request).map(str::to_owned);
        Box::pin(async move {
            // Someone Signed In Here Is Told Why Their Graph Cannot Be Read, Not to Sign In Again.
            let known = match token.filter(|_| !server.is_in_an_app()) {
                Some(token) => {
                    tokio::task::spawn_blocking(move || matches!(server.authenticate(&token), Ok(Some(_)))).await.unwrap_or(false)
                }
                None => false,
            };
            let refusal = if known { tonic::Status::failed_precondition(SEALED) } else { tonic::Status::unauthenticated(NO_TOKEN) };
            Ok(refusal.into_http())
        })
    }
}

impl Server {
    /// Serves the graph behind `host` on the graph service, reached at `url` with `token` (a fresh
    /// random one when `None`). `database` is the graph's database file, beside which the endpoint
    /// file goes when `endpoint_file` is set, and whose commits by other connections wake change
    /// watches; `None` for a graph in memory.
    pub fn attach(&self, host: Host, database: Option<&Path>, url: &str, token: Option<String>, endpoint_file: bool) -> Result<Attached> {
        if let Some(database) = database {
            host.follow(database)?;
        }
        let token = token.unwrap_or_else(|| secret::token().replacen("kst_", "", 1));
        let service = GraphServiceServer::new(GraphServer::new(host))
            .max_decoding_message_size(MESSAGE_LIMIT)
            .max_encoding_message_size(MESSAGE_LIMIT);
        let key = secret::hash(&token);
        let routes = self.graph_routes().clone();
        routes.insert(key.clone(), service);
        let mut attached = Attached {
            routes,
            key,
            token,
            endpoint: None,
            offered: None,
        };
        if let (true, Some(database)) = (endpoint_file, database) {
            let endpoint = Endpoint {
                url: url.to_owned(),
                token: attached.token.clone(),
                pid: std::process::id(),
            };
            attached.endpoint = Some(endpoint.write(database)?);
        }
        Ok(attached)
    }
}

impl Attached {
    /// The bearer token clients send.
    pub fn token(&self) -> &str {
        &self.token
    }

    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    /// Notes that agents were offered this graph, so dropping it takes the offer back.
    pub(crate) fn offered_to(&mut self, agents: Arc<Agents>) {
        self.offered = Some(agents);
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        if let Some(agents) = self.offered.take() {
            agents.withdraw(&self.key);
        }
        self.routes.remove(&self.key);
        if let Some(endpoint) = self.endpoint.take() {
            let _ = std::fs::remove_file(endpoint);
        }
    }
}

impl Default for GraphOptions {
    fn default() -> Self {
        Self {
            address: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            token: None,
            endpoint_file: true,
        }
    }
}

impl Serving {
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
        self.attached = None;
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.halt();
    }
}

/* === Public Functions === */

/// Serves the graph behind `host` from a server of its own, which keeps nothing on disk, on a
/// thread with its own Tokio runtime, so the caller's thread never runs network code.
pub fn serve_graph(host: Host, database: Option<&Path>, options: GraphOptions) -> Result<Serving> {
    let listener = std::net::TcpListener::bind(options.address)?;
    listener.set_nonblocking(true)?;
    let url = format!("http://{}", listener.local_addr()?);
    let server = Server::open(Config::memory("Kastalia"))?;
    let attached = server.attach(host, database, &url, options.token, options.endpoint_file)?;
    let token = attached.token().to_owned();
    let (shutdown, stopped) = oneshot::channel::<()>();
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("kastalia-serve").enable_all().build()?;
    let thread = std::thread::Builder::new().name("kastalia-server".into()).spawn(move || {
        runtime.block_on(async move {
            let listener = match tokio::net::TcpListener::from_std(listener) {
                Ok(listener) => listener,
                Err(error) => return tracing::error!(%error, "cannot listen for the graph service"),
            };
            // Stopping Drops Open Connections Rather Than Waiting for Clients to Hang Up, and
            // Dropping the Runtime Then Ends Their Tasks.
            tokio::select! {
                served = server.serve_on(listener, std::future::pending()) => {
                    if let Err(error) = served {
                        tracing::error!(%error, "the graph service stopped");
                    }
                }
                _ = stopped => {}
            }
        });
    })?;
    tracing::info!(%url, "serving the graph");
    Ok(Serving {
        url,
        token,
        attached: Some(attached),
        shutdown: Some(shutdown),
        thread: Some(thread),
    })
}

/* === Private Functions === */

fn bearer(request: &http::Request<Body>) -> Option<&str> {
    Some(request.headers().get(AUTHORIZATION)?.to_str().ok()?.strip_prefix("Bearer ")?.trim())
}
