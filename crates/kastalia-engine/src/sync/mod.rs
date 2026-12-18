/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Sharing a graph from this PC. The [`HostService`] serves the sync service for the graphs this
//! installation hosts: it sequences their peers' operations in the graphs' own logs and streams the
//! log back. A [`Replica`] keeps a joined graph in step with its host: it pushes the outbox, applies
//! what the host sequences and fetches attached files. [`join`] redeems an invite and starts a
//! replica from the host's snapshot. Peers reach each other over `kastalia-transport`.
//!
//! Every graph change still runs on the graph's owner, through a [`crate::Host`] job queue, so a
//! remote operation is an ordinary transaction of the workspace and the edit path gains nothing.

/* === Modules === */

pub mod convert;
pub mod device;
pub mod invite;
pub mod replica;
pub mod service;

/* === Re-Exports === */

pub use device::Device;
pub use invite::{Invite, InviteError, PeerKeys};
pub use kastalia_storage::Role;
pub use kastalia_transport::web::ServerAddress;
pub use kastalia_transport::{EndpointAddr, EndpointId, Options as PeerOptions, Peer, Relays, SecretKey};
pub use replica::{Joined, Replica, ReplicaOptions, Status, Upstream, join, join_server};
pub use service::{Caller, Gate, HostService, Hosted, Presence};

/* === Constants === */

/// The principal that runs sync jobs on the graph's owner.
pub const PRINCIPAL: &str = kastalia_runtime::SYNC;
