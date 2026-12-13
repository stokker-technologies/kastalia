/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Streamable HTTP transport, at `/mcp` on a loopback address by default.

/* === Imports === */

// Standard Library Imports
use std::net::SocketAddr;
use std::sync::Arc;

// Third Party Imports
use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use tokio_util::sync::CancellationToken;

// Local Imports
use crate::GraphTools;

/* === Structs === */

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

/* === Private Functions === */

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
