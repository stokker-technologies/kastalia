/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Streamable HTTP transport: [`HttpServer`] at `/mcp` on a loopback address of its own, or
//! [`AgentRoutes`] mounted on another server's listener, where each agent's bearer token names it.

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::convert::Infallible;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

// Third Party Imports
use axum::body::Body;
use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use tokio_util::sync::CancellationToken;

// Local Imports
use crate::{GraphTools, NO_GRAPH, Scope, Target};

/* === Traits === */

/// What a server that mounts [`AgentRoutes`] decides: who a bearer token is, and which graph agents
/// reach.
pub trait Gate: Send + Sync + 'static {
    /// The agent `token` belongs to, or `None` for a token the server does not know.
    fn admit(&self, token: &str) -> Option<Agent>;

    /// The graph agents reach now, or `None` while there is none.
    fn target(&self) -> Option<Target>;
}

/* === Structs === */

/// An agent a bearer token stands for: the principal its edits are logged under, and what it may do.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Agent {
    pub principal: String,
    pub scope: Scope,
}

/// MCP over streamable HTTP for a server of another kind, such as the app's own: a request's bearer
/// token picks its agent through the [`Gate`], and each agent gets MCP sessions of its own, so one
/// agent's session id is nothing to another. Requests must name a loopback host and carry no
/// browser `Origin`.
#[derive(Clone)]
pub struct AgentRoutes {
    gate: Arc<dyn Gate>,
    agents: Arc<Mutex<HashMap<Agent, AgentService>>>,
    stop: CancellationToken,
}

type AgentService = StreamableHttpService<GraphTools, LocalSessionManager>;

/// A running HTTP transport.
pub struct HttpServer {
    address: SocketAddr,
    stop: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

/* === Implementations === */

impl HttpServer {
    /// Serves `tools` on `address`. With a `token`, every request needs
    /// `Authorization: Bearer <token>`. Requests must name a loopback host, which stops DNS
    /// rebinding, and browser requests with an `Origin` are refused, so web pages cannot call it.
    pub async fn start(tools: GraphTools, address: SocketAddr, token: Option<String>) -> std::io::Result<Self> {
        let stop = CancellationToken::new();
        let config = StreamableHttpServerConfig::default()
            .with_cancellation_token(stop.child_token())
            .with_json_response(true)
            .enforce_origin_validation();
        let service: StreamableHttpService<GraphTools, LocalSessionManager> =
            StreamableHttpService::new(move || Ok(tools.clone()), Arc::default(), config);
        let mut router = axum::Router::new().route_service("/mcp", service);
        if let Some(token) = token {
            let expected: Arc<str> = format!("Bearer {token}").into();
            router = router.layer(axum::middleware::from_fn(move |request: Request, next: Next| {
                let expected = expected.clone();
                async move { authorize(&expected, request, next).await }
            }));
        }
        let listener = tokio::net::TcpListener::bind(address).await?;
        let address = listener.local_addr()?;
        let stopped = stop.clone();
        let task = tokio::spawn(async move {
            let served = axum::serve(listener, router).with_graceful_shutdown(stopped.cancelled_owned()).await;
            if let Err(error) = served {
                tracing::error!(%error, "the MCP HTTP transport stopped");
            }
        });
        tracing::info!(url = %format!("http://{address}/mcp"), "serving MCP over HTTP");
        Ok(Self { address, stop, task })
    }

    /// The bound address, with the port chosen when it was 0.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// The endpoint URL clients connect to.
    pub fn url(&self) -> String {
        format!("http://{}/mcp", self.address)
    }

    /// Stops accepting requests and ends open sessions.
    pub async fn stop(self) {
        self.stop.cancel();
        let _ = self.task.await;
    }
}

impl AgentRoutes {
    /// Routes for the agents `gate` admits; cancelling `stop` ends their open sessions.
    pub fn new(gate: Arc<dyn Gate>, stop: CancellationToken) -> Self {
        Self { gate, agents: Arc::default(), stop }
    }

    /// The service for `agent`, made on its first request.
    fn service(&self, agent: Agent) -> AgentService {
        let mut agents = self.agents.lock().expect("agent services lock");
        agents
            .entry(agent)
            .or_insert_with_key(|agent| {
                let config = StreamableHttpServerConfig::default()
                    .with_cancellation_token(self.stop.child_token())
                    .with_json_response(true)
                    .enforce_origin_validation();
                let (gate, agent) = (self.gate.clone(), agent.clone());
                let factory = move || {
                    let gate = gate.clone();
                    Ok(GraphTools::following(agent.principal.clone(), agent.scope, move || {
                        gate.target().ok_or_else(|| NO_GRAPH.to_owned())
                    }))
                };
                StreamableHttpService::new(factory, Arc::default(), config)
            })
            .clone()
    }
}

impl tower::Service<Request> for AgentRoutes {
    type Response = Response;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Response, Infallible>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: Request) -> Self::Future {
        let token = request
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .map(str::trim)
            .unwrap_or("");
        let Some(agent) = (!token.is_empty()).then(|| self.gate.admit(token)).flatten() else {
            return Box::pin(async { Ok(unauthorized()) });
        };
        let mut service = self.service(agent);
        Box::pin(async move {
            let response = tower::Service::call(&mut service, request).await?;
            Ok(response.map(Body::new))
        })
    }
}

/* === Private Functions === */

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Bearer")],
        "a valid agent token is required; pair the agent from Kastalia's Agent Edits panel",
    )
        .into_response()
}

async fn authorize(expected: &str, request: Request, next: Next) -> Response {
    let given = request.headers().get(header::AUTHORIZATION).and_then(|value| value.to_str().ok()).unwrap_or("");
    match constant_time_eq(given.as_bytes(), expected.as_bytes()) {
        true => next.run(request).await,
        false => (StatusCode::UNAUTHORIZED, "a valid bearer token is required").into_response(),
    }
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len() && left.iter().zip(right).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}
