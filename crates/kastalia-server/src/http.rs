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
use axum::response::{Html, IntoResponse as _, Redirect, Response};
use axum::routing::get;
use axum::serve::ListenerExt as _;
use http::header::{AUTHORIZATION, CONTENT_TYPE, HOST};
use http::{StatusCode, Uri};
use kastalia_mcp::AgentRoutes;
use kastalia_protocol::server::v2::account_service_server::AccountServiceServer;
use tokio::net::TcpListener;
use tonic_web::GrpcWebLayer;

// Local Imports
use crate::accounts::Accounts;
use crate::agents;
use crate::graphs::{GraphCalls, PREFIX};
use crate::login;
use crate::server::{Result, Server};

/* === Constants === */

/// The version of the account and sync services this server speaks.
pub(crate) const PROTOCOL: u32 = 2;

/// How often a running server deletes what ran out of time.
const DROP_EXPIRED_EVERY: Duration = Duration::from_secs(60 * 60);

/// What the browser shows when it comes back too late.
const LOGIN_GONE: &str = "<!doctype html><meta charset=utf-8><title>Kastalia</title>\
    <body style='font:16px system-ui;margin:20vh auto;max-width:26em;text-align:center'>\
    <h1>This Login Expired</h1><p>Go back to Kastalia and log in again.</p>";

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
            .relays()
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
            .route(login::CALLBACK, get(come_back).with_state(self.clone()))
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
            // At the Start Too: an App Seldom Runs for as Long as the First Round Takes.
            let sweeping = server.clone();
            drop(tokio::task::spawn_blocking(move || sweeping.sweep()).await);
            while tokio::time::timeout(DROP_EXPIRED_EVERY, stopping.cancelled()).await.is_err() {
                // First, So a Plan That Goes On Is Known Before Anything Is Deleted for Lack of One.
                server.check_logins().await;
                let server = server.clone();
                let clean = move || {
                    server.drop_expired();
                    server.sweep();
                };
                drop(tokio::task::spawn_blocking(clean).await);
            }
        });
        // Without No-Delay, Replies Larger Than One Segment Wait on Delayed Acks.
        let listener = listener.tap_io(|stream| drop(stream.set_nodelay(true)));
        axum::serve(listener, self.router()).with_graceful_shutdown(signal).await?;
        Ok(())
    }
}

/* === Private Functions === */

/// Takes the browser back from the login service and sends it on to the app that waits for it.
async fn come_back(State(server): State<Server>, uri: Uri) -> Response {
    let Some(logins) = server.logins() else { return StatusCode::NOT_FOUND.into_response() };
    match logins.come_back(uri.query().unwrap_or_default()).await {
        Ok(next) => Redirect::to(&next).into_response(),
        Err(error) => {
            tracing::info!(%error, "a browser came back from a login that is gone");
            (StatusCode::GONE, Html(LOGIN_GONE)).into_response()
        }
    }
}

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
