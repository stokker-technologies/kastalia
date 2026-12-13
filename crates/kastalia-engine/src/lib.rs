/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! The Kastalia engine: one implementation of every read and edit on a graph ([`Graph`]), and the
//! gRPC graph service that exposes it to other processes ([`Server`]).
//!
//! The graph stays where it lives. In the desktop app it is the app's open workspace, and the
//! service's calls run on the app's thread through a [`Host`] queue, so an SDK edit is an ordinary
//! edit in the app, undoable on its own and shown at once. Headless, `kastalia-serve` owns the graph
//! on a thread of its own.

/* === Modules === */

pub mod convert;
pub mod endpoint;
pub mod error;
pub mod graph;
pub mod host;
pub mod model;
pub mod server;
pub mod service;
pub mod sync;

/* === Re-Exports === */

pub use endpoint::Endpoint;
pub use error::{Error, Result};
pub use graph::{DEFAULT_PRINCIPAL, Graph, OpenOptions, Outline};
pub use host::{Access, Host, Job, Jobs, Outcome};
pub use server::{Server, ServerOptions};
