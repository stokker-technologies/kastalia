/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The HTTP side: gRPC and gRPC-Web for the account and sync services on one port, health checks,
// and the middleware that turns a bearer token into the caller the services see.

/* === Imports === */

// Standard Library Imports
use std::future::Future;
use std::net::SocketAddr;
use std::time::Duration;

// Third Party Imports
use axum::Router;
use axum::extract::{Request, State};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::get;
use axum::serve::ListenerExt as _;
use http::header::{AUTHORIZATION, CONTENT_TYPE, HOST};
use kastalia_mcp::AgentRoutes;
use kastalia_protocol::server::v2::account_service_server::AccountServiceServer;
use tokio::net::TcpListener;
use tonic_web::GrpcWebLayer;

// Local Imports
use crate::accounts::Accounts;
use crate::agents;
use crate::graphs::{GraphCalls, PREFIX};
use crate::server::{Result, Server};

/* === Constants === */

/// The version of the account and sync services this server speaks.
pub(crate) const PROTOCOL: u32 = 2;

/// How often a running server deletes what ran out of time.
const DROP_EXPIRED_EVERY: Duration = Duration::from_secs(60 * 60);

/* === Structs === */

/// The host a request was sent to, such as `notes.example.com:8443`.
#[derive(Clone, Debug)]
pub(crate) struct Host(pub String);

/* === Implementations === */

impl Server {
    /// Every route the server answers.
    pub fn router(&self) -> Router {
        let info = serde_json::json!({
            "identifier": self.config().identifier,
            "label": self.config().name,
            "description": self.config().description,
            "version": env!("CARGO_PKG_VERSION"),
            "protocol": PROTOCOL,
        });
        // gRPC-Web Wraps Only the Services: It Refuses Every Other HTTP/1 Request.
        let services = self
            .sync_router()
            .routes()
            .add_service(AccountServiceServer::new(Accounts::new(self.clone())))
            .into_axum_router()
            .layer(GrpcWebLayer::new());
        let backups = self.clone();
        Router::new()
            .route("/healthz", get(|| async { "ok" }))
            // Backup Age for Monitoring; Never Part of /healthz, So a Late Backup Restarts Nothing.
            .route(
                "/backupz",
                get(move || async move { axum::Json(crate::backup::status(backups.config().backup.as_ref(), &backups.config().data)) }),
            )
            .route("/.well-known/kastalia", get(move || async move { axum::Json(info) }))
            .merge(services)
            .layer(middleware::from_fn_with_state(self.clone(), authenticate))
            // The Graph Service Picks Its Graph by Its Own Token, So Device Sign-Ins Never Run for It.
            .route_service(&format!("{PREFIX}{{*method}}"), GraphCalls::new(self.clone()))
            // So Does MCP: Each Agent's Token Names It, and It Reaches Only the Graph Offered to Agents.
            .route_service(agents::PATH, AgentRoutes::new(self.agents().clone(), self.stopping().child_token()))
    }

    /// Serves on the configured address until `shutdown` resolves, then lets open calls finish.
    pub async fn serve(&self, shutdown: impl Future<Output = ()> + Send + 'static) -> Result<()> {
        let listener = TcpListener::bind(self.config().address).await?;
        self.serve_on(listener, shutdown).await
    }

    /// Serves on `listener`; see [`Server::serve`].
    pub async fn serve_on(&self, listener: TcpListener, shutdown: impl Future<Output = ()> + Send + 'static) -> Result<()> {
        let address: SocketAddr = listener.local_addr()?;
        tracing::info!(%address, "kastalia-server listening");
        self.agents().listening(format!("http://{address}"));
        let server = self.clone();
        let signal = async move {
            shutdown.await;
            server.stop_serving();
        };
        let (server, stopping) = (self.clone(), self.stopping().clone());
        tokio::spawn(async move {
            while tokio::time::timeout(DROP_EXPIRED_EVERY, stopping.cancelled()).await.is_err() {
                let server = server.clone();
                drop(tokio::task::spawn_blocking(move || server.drop_expired()).await);
            }
        });
        // Without No-Delay, Replies Larger Than One Segment Wait on Delayed Acks.
        let listener = listener.tap_io(|stream| drop(stream.set_nodelay(true)));
        axum::serve(listener, self.router()).with_graceful_shutdown(signal).await?;
        let server = self.clone();
        tokio::task::spawn_blocking(move || server.close(Duration::from_secs(10))).await.map_err(std::io::Error::other)?;
        Ok(())
    }
}

/* === Private Functions === */

/// Puts the session on a request with a live bearer token. Calls without
/// one go through unchanged, so the services refuse what needs a session.
async fn authenticate(State(server): State<Server>, mut request: Request, next: Next) -> Response {
    let named = request.headers().get(HOST).and_then(|host| host.to_str().ok()).map(str::to_owned);
    if let Some(host) = request.uri().authority().map(ToString::to_string).or(named) {
        request.extensions_mut().insert(Host(host));
    }
    let token = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_owned);
    if let Some(token) = token {
        let found = tokio::task::spawn_blocking({
            let server = server.clone();
            move || server.authenticate(&token)
        })
        .await
        .map_err(|error| error.to_string())
        .and_then(|found| found.map_err(|error| error.to_string()));
        match found {
            Ok(Some(session)) => drop(request.extensions_mut().insert(session)),
            Ok(None) => {}
            // Not "Signed Out": Devices Would Stop Syncing for Good Over a Passing Fault.
            Err(error) => {
                tracing::error!(%error, "cannot check a device token");
                return unavailable(&request);
            }
        }
    }
    next.run(request).await
}

/// A gRPC "unavailable" answer, in the encoding the caller spoke, so clients retry later.
fn unavailable(request: &Request) -> Response {
    let mut response: Response = tonic::Status::unavailable("the server cannot check sign-ins right now; try again shortly").into_http();
    if let Some(kind) = request.headers().get(CONTENT_TYPE) {
        response.headers_mut().insert(CONTENT_TYPE, kind.clone());
    }
    response
}
