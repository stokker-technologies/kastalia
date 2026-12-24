/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Syncing graphs with a server. The [`HostService`] serves the sync service for the graphs a
//! server shares: it sequences the operations of the devices that follow them in the graphs' own
//! logs and streams the log back, admitting callers through a [`Gate`]. A [`Replica`] keeps a
//! joined graph in step with its server: it pushes the outbox, applies what the server sequences and
//! fetches attached files. [`join_server`] builds a replica from pages of the server's original operations.
//!
//! Every graph change still runs on the graph's owner, through a [`crate::Host`] job queue, so a
//! remote operation is an ordinary transaction of the workspace and the edit path gains nothing.

/* === Modules === */

pub mod account;
pub mod convert;
pub mod links;
pub mod login;
pub mod parts;
pub mod replica;
pub mod sealed;
pub mod service;
pub mod sharing;
mod transfer;

/* === Re-Exports === */

pub use account::{Identity, reason, server_url};
pub use kastalia_storage::Role;
pub use kastalia_transport::web::ServerAddress;
pub use links::{Destination, follow_all, pin_at, unsent};
pub use replica::{
    FollowState, Joined, Replica, ReplicaOptions, Stats, Status, follow_state, join_server, publishable, publishable_at, set_follow_state,
};
pub use sealed::Sealer;
pub use service::{Caller, Gate, HostService, Hosted, Presence};
pub use sharing::{ServerGraph, ShareLink, all_graphs, graphs_on};
pub use transfer::Moving;

/* === Constants === */

/// The principal that runs sync jobs on the graph's owner.
pub const PRINCIPAL: &str = kastalia_runtime::SYNC;
