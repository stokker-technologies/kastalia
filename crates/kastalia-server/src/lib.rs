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
//! Kastalia keeps no passwords. A person gets an account by redeeming a one-time code (the setup
//! code at first start, or an invite an operator made) and each device they sign in gets an opaque
//! token, stored hashed and checked on every call. More devices join with a pairing code or by
//! approving a sign-in code the new device shows. Each account owns its graphs; the sync service
//! that powers Share from This PC sequences them, with the account as the graph's owner.

/* === Modules === */

mod accounts;
mod agents;
pub mod backup;
pub mod config;
mod graphs;
mod http;
pub mod secret;
mod server;

/* === Re-Exports === */

pub use config::Config;
pub use graphs::{Attached, GraphOptions, Serving, serve_graph};
pub use server::{Error, Result, Server, Session, SharedGraph, now};
