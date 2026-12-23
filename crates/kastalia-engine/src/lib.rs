/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! The Kastalia engine: one implementation of every read and edit on a graph ([`Graph`]), and the
//! gRPC graph service that exposes it to other processes ([`service::GraphServer`]), which
//! `kastalia-server` serves.
//!
//! The graph stays where it lives. In the desktop app it is the app's open workspace, and the
//! service's calls run on the app's thread through a [`Host`] queue, so an SDK edit is an ordinary
//! edit in the app, undoable on its own and shown at once. Headless, `kastalia serve` owns the graph
//! on a thread of its own.

/* === Modules === */

pub mod convert;
pub mod error;
#[cfg(feature = "export")]
pub mod export;
pub mod graph;
pub mod host;
pub mod model;
pub mod service;
pub mod sync;

/* === Re-Exports === */

pub use error::{Error, Result};
pub use graph::{DEFAULT_PRINCIPAL, Graph, OpenOptions, Outline};
pub use host::{Access, Host, Job, Jobs, Outcome};
pub use kastalia_protocol::Endpoint;
pub use kastalia_protocol::plugin::v1 as plugin;
