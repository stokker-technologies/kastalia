/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Kastalia's gRPC services over plain HTTP(S) to a `kastalia-server`, as gRPC-Web, so they pass
//! proxies and edges that drop HTTP/2 trailers. Each call carries the device's bearer token.
//! [`Transport`] boxes this and the peer [`Channel`] alike, so a client works over either.

/* === Imports === */

// Standard Library Imports
use std::sync::Arc;

// Third Party Imports
use http::header::{AUTHORIZATION, HeaderValue};
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use tonic::body::Body;
use tonic::transport::{Channel, Uri};
use tonic_web::GrpcWebClientLayer;
use tower::ServiceExt as _;
use tower::util::BoxCloneSyncService;

/* === Type Aliases === */

pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// A gRPC connection, to a peer or to a server: what generated clients take.
pub type Transport = BoxCloneSyncService<http::Request<Body>, http::Response<Body>, TransportError>;

/* === Structs === */

/// Why a call could not reach the other side.
#[derive(Debug)]
pub struct TransportError(BoxError);

/// Where a server is and who this device is to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerAddress {
    /// The server's base URL, such as `https://kastalia.example.com`.
    pub url: String,

    /// The device token the server issued; empty before sign-in.
    pub token: String,
}

/* === Implementations === */

impl std::fmt::Display for TransportError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}

impl std::error::Error for TransportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.0)
    }
}

/* === Public Functions === */

/// Boxes a peer channel as a [`Transport`].
pub fn peer_transport(channel: Channel) -> Transport {
    BoxCloneSyncService::new(channel.map_err(|error| TransportError(Box::new(error))))
}

/// A gRPC-Web transport to `server`, over HTTPS or plain HTTP as its URL says. The returned
/// origin is what a generated client's `with_origin` takes.
pub fn server_transport(server: &ServerAddress) -> Result<(Transport, Uri), BoxError> {
    let origin: Uri = server.url.trim_end_matches('/').parse()?;
    if !matches!(origin.scheme_str(), Some("http" | "https")) || origin.authority().is_none() {
        return Err(format!("{} is not an http(s) address", server.url).into());
    }
    // Ring, Like Iroh's Own TLS, So One Crypto Backend Builds Everywhere Without a C Toolchain.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let connector = HttpsConnectorBuilder::new().with_provider_and_webpki_roots(provider)?.https_or_http().enable_http1().build();
    let client = Client::builder(TokioExecutor::new()).build(connector);
    let authorization = match server.token.is_empty() {
        true => None,
        false => Some(HeaderValue::from_str(&format!("Bearer {}", server.token))?),
    };
    let service = tower::ServiceBuilder::new()
        .map_request(move |mut request: http::Request<Body>| {
            if let Some(value) = &authorization {
                request.headers_mut().insert(AUTHORIZATION, value.clone());
            }
            request
        })
        .layer(GrpcWebClientLayer::new())
        .service(client)
        .map_response(|response| response.map(Body::new))
        .map_err(|error| TransportError(Box::new(error)));
    Ok((BoxCloneSyncService::new(service), origin))
}
