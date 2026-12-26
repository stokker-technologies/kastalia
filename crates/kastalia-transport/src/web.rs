/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Kastalia's gRPC services to a `kastalia-server`: over plain HTTP(S) as gRPC-Web, so they pass
//! proxies and edges that drop HTTP/2 trailers, or through an iroh tunnel to a server on a PC
//! behind NAT, whose address is `iroh:<endpoint id>?relay=<url>&addr=<ip:port>`. Each call carries
//! the device's bearer token. [`Transport`] boxes every kind alike, so a client works over any.

/* === Imports === */

// Standard Library Imports
#[cfg(feature = "tunnel")]
use std::str::FromStr as _;
use std::sync::Arc;

// Third Party Imports
use http::header::{AUTHORIZATION, HeaderValue};
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use tonic::body::Body;
#[cfg(feature = "tunnel")]
use tonic::transport::Channel;
use tonic::transport::Uri;
use tonic_web::GrpcWebClientLayer;
use tower::ServiceExt as _;
use tower::util::BoxCloneSyncService;

// Local Imports
#[cfg(feature = "tunnel")]
use crate::{EndpointAddr, EndpointId, Options, Peer, RelayUrl, TransportAddr};

/* === Constants === */

/// The scheme of a server reached through an iroh tunnel.
pub const TUNNEL: &str = "iroh:";

/// The origin generated clients name for a tunnelled server.
#[cfg(feature = "tunnel")]
const TUNNEL_ORIGIN: &str = "http://kastalia.peer";

/// This process's endpoint for tunnels it dials, bound on first use with a throwaway key: the
/// server knows the device by its token, never by its key.
#[cfg(feature = "tunnel")]
static DIALLER: tokio::sync::OnceCell<Arc<Peer>> = tokio::sync::OnceCell::const_new();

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

/// A transport to `server`: gRPC-Web over HTTPS or plain HTTP, or gRPC through an iroh tunnel, as
/// its URL says. The returned origin is what a generated client's `with_origin` takes.
pub fn server_transport(server: &ServerAddress) -> Result<(Transport, Uri), BoxError> {
    #[cfg(not(feature = "tunnel"))]
    if server.url.starts_with(TUNNEL) {
        return Err(format!("{} is an iroh tunnel, which this build cannot reach", server.url).into());
    }
    #[cfg(feature = "tunnel")]
    if server.url.starts_with(TUNNEL) {
        let addr = parse_tunnel(&server.url).ok_or_else(|| format!("{} is not a tunnel address", server.url))?;
        let dial = || async {
            let bind = || async { Peer::bind(crate::SecretKey::generate(), &Options::from_env()).await.map(Arc::new) };
            DIALLER.get_or_try_init(bind).await.cloned()
        };
        return Ok((tunnel(dial, addr, &server.token)?, Uri::from_static(TUNNEL_ORIGIN)));
    }
    let not_one = || format!("{} is not a server address. One looks like notes.example.com.", server.url);
    let origin: Uri = server.url.trim_end_matches('/').parse().map_err(|_| not_one())?;
    if !matches!(origin.scheme_str(), Some("http" | "https")) || origin.authority().is_none() {
        return Err(not_one().into());
    }
    let connector = HttpsConnectorBuilder::new().with_provider_and_webpki_roots(provider())?.https_or_http().enable_http1().build();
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

#[cfg(feature = "tunnel")]
/// A gRPC transport through an iroh tunnel to the server at `addr`, dialled from the endpoint
/// `peer` gives, with `token` on every call. The tunnel opens on the first call.
pub fn tunnel<F, Fut>(peer: F, addr: EndpointAddr, token: &str) -> Result<Transport, BoxError>
where
    F: Fn() -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = crate::Result<Arc<Peer>>> + Send,
{
    let peer = Arc::new(peer);
    let connector = tower::service_fn(move |_: Uri| {
        let (peer, addr) = (Arc::clone(&peer), addr.clone());
        async move {
            let peer = peer().await.map_err(std::io::Error::other)?;
            peer.open(addr).await
        }
    });
    let channel: Channel = tonic::transport::Endpoint::from_static(TUNNEL_ORIGIN).connect_with_connector_lazy(connector);
    let authorization = match token.is_empty() {
        true => None,
        false => Some(HeaderValue::from_str(&format!("Bearer {token}"))?),
    };
    let service = tower::ServiceBuilder::new()
        .map_request(move |mut request: http::Request<Body>| {
            if let Some(value) = &authorization {
                request.headers_mut().insert(AUTHORIZATION, value.clone());
            }
            request
        })
        .service(channel)
        .map_err(|error| TransportError(Box::new(error)));
    Ok(BoxCloneSyncService::new(service))
}

#[cfg(feature = "tunnel")]
/// The tunnel address of the server at `addr`, which [`server_transport`] dials.
pub fn tunnel_url(addr: &EndpointAddr) -> String {
    let mut url = format!("{TUNNEL}{}", addr.id);
    let mut separator = '?';
    for relay in addr.relay_urls() {
        url.push_str(&format!("{separator}relay={relay}"));
        separator = '&';
    }
    for ip in addr.ip_addrs() {
        url.push_str(&format!("{separator}addr={ip}"));
        separator = '&';
    }
    url
}

#[cfg(feature = "tunnel")]
/// The endpoint a tunnel address names.
pub fn parse_tunnel(url: &str) -> Option<EndpointAddr> {
    let rest = url.trim().strip_prefix(TUNNEL)?.trim_start_matches('/');
    let (id, query) = rest.split_once('?').unwrap_or((rest, ""));
    let id = EndpointId::from_str(id.trim_end_matches('/')).ok()?;
    let addrs = query.split('&').filter_map(|pair| match pair.split_once('=')? {
        ("relay", value) => RelayUrl::from_str(value).ok().map(TransportAddr::Relay),
        ("addr", value) => value.parse().ok().map(TransportAddr::Ip),
        _ => None,
    });
    Some(EndpointAddr::from_parts(id, addrs))
}

/* === Private Functions === */

/// The TLS cryptography of every HTTPS connection. AWS-LC offers X25519 and ML-KEM-768 together
/// first, so what is recorded now stays closed to a later quantum computer, and falls back to
/// X25519 for a server or proxy that does not know the pair.
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::NamedGroup;

    #[test]
    fn https_offers_the_post_quantum_exchange_first_and_x25519_after_it() {
        let offered: Vec<_> = provider().kx_groups.iter().map(|group| group.name()).collect();
        assert_eq!(offered[0], NamedGroup::X25519MLKEM768);
        assert!(offered.contains(&NamedGroup::X25519));
    }

    #[cfg(feature = "tunnel")]
    #[test]
    fn tunnels_offer_the_post_quantum_exchange_first() {
        let offered: Vec<_> = iroh::tls::default_provider().kx_groups.iter().map(|group| group.name()).collect();
        assert_eq!(offered[0], NamedGroup::X25519MLKEM768);
    }
}
