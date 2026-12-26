/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Syncing graphs with a server, which relays them end-to-end encrypted: `kastalia-server`, on a
//! machine of its own or in the app that shares a graph from its device. A [`Replica`] keeps a graph
//! in step with a server: it pushes the outbox, applies what the server sequences and fetches attached
//! files. [`join_server`] builds a replica from pages of the server's original operations.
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
pub mod sharing;
mod transfer;

/* === Re-Exports === */

pub use account::{Identity, reason, server_url};
pub use kastalia_storage::Role;
pub use kastalia_storage::sync::THIS_DEVICE;
pub use kastalia_transport::web::ServerAddress;
pub use links::{Destination, follow_all, graph_at, pin_at, unsent};
pub use replica::{
    FollowState, Joined, Presence, Replica, ReplicaOptions, Stats, Status, follow_state, join_server, publishable, publishable_at,
    put_online, set_follow_state,
};
pub use sealed::Sealer;
pub use sharing::{ServerGraph, ShareLink, all_graphs, graphs_on};
pub use transfer::Moving;

/* === Constants === */

/// The principal that runs sync jobs on the graph's owner.
pub const PRINCIPAL: &str = kastalia_runtime::SYNC;
