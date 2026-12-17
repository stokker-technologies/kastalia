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
use http::header::AUTHORIZATION;
use kastalia_protocol::server::v1::account_service_server::AccountServiceServer;
use kastalia_transport::Caller;
use tokio::net::TcpListener;
use tonic_web::GrpcWebLayer;

// Local Imports
use crate::accounts::Accounts;
use crate::server::{Result, Server};

/* === Implementations === */

impl Server {
    /// Every route the server answers.
    pub fn router(&self) -> Router {
        let info = serde_json::json!({
            "name": self.config().name,
            "version": env!("CARGO_PKG_VERSION"),
            "protocol": 1,
        });
        // gRPC-Web Wraps Only the Services: It Refuses Every Other HTTP/1 Request.
        let services = self
            .sync()
            .routes()
            .add_service(AccountServiceServer::new(Accounts::new(self.clone())))
            .into_axum_router()
            .layer(GrpcWebLayer::new());
        Router::new()
            .route("/healthz", get(|| async { "ok" }))
            .route("/.well-known/kastalia", get(move || async move { axum::Json(info) }))
            .merge(services)
            .layer(middleware::from_fn_with_state(self.clone(), authenticate))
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
        let server = self.clone();
        let signal = async move {
            shutdown.await;
            server.stop_serving();
        };
        axum::serve(listener, self.router()).with_graceful_shutdown(signal).await?;
        let server = self.clone();
        tokio::task::spawn_blocking(move || server.close(Duration::from_secs(10))).await.map_err(std::io::Error::other)?;
        Ok(())
    }
}

/* === Private Functions === */

/// Puts the session and the account's key on a request with a live bearer token. Calls without
/// one go through unchanged, so the services refuse what needs a session.
async fn authenticate(State(server): State<Server>, mut request: Request, next: Next) -> Response {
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
        .ok()
        .flatten();
        if let Some(session) = found {
            request.extensions_mut().insert(Caller(server.account_key(&session.account.id)));
            request.extensions_mut().insert(session);
        }
    }
    next.run(request).await
}
