/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! `kastalia-server`: hosts graphs for accounts over gRPC and gRPC-Web.
//!
//! Kastalia keeps no passwords and never sees a key. A person's first device makes the account's
//! keys and a Recovery Phrase, and gets the account with a one-time code: the setup code at first
//! start, or an invite an operator made. Another device joins with a short code typed on one that is
//! signed in, or with the phrase. Each device gets an opaque token, stored hashed and checked on
//! every call. Each account owns its graphs, which are end-to-end encrypted: the server relays
//! sealed, signed operations it cannot open, to whoever the member list the owner signed names.
//! Graphs shared from the app's device go to the sync service that powers Share From This Device
//! instead.

/* === Modules === */

mod accounts;
mod agents;
pub mod backup;
pub mod config;
mod graphs;
mod http;
pub mod login;
pub mod plans;
mod relay;
pub mod secret;
mod server;

/* === Re-Exports === */

pub use config::Config;
pub use graphs::{Attached, GraphOptions, Serving, serve_graph};
pub use kastalia_storage::control::Keys;
pub use server::{Error, LOCAL_OWNER, OWN_DEVICE, Result, Server, Session, SharedGraph, now};
