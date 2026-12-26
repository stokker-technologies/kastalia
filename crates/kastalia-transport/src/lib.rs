/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Carries Kastalia's gRPC services to a `kastalia-server`: over HTTP(S) as gRPC-Web, or, with the
//! `tunnel` feature, through an iroh tunnel to a server on a PC behind NAT. The tunnel is only a
//! way to reach the server: devices sign in with the same bearer tokens either way. No graph logic
//! lives here.

/* === Modules === */

#[cfg(feature = "tunnel")]
mod tunnel;
pub mod web;

/* === Re-Exports === */

#[cfg(feature = "tunnel")]
pub use tunnel::{
    EndpointAddr, EndpointId, Error, Options, Peer, PeerStream, RelayUrl, Relays, Result, SecretKey, Serving, TransportAddr, load_key,
};

/* === Constants === */

/// The largest gRPC message either side accepts, enough for a large snapshot or attached file.
pub const MAX_MESSAGE: usize = 256 * 1024 * 1024;
