/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Rust client for the Kastalia graph service.
//!
//! A graph is served by the desktop app while it has the graph open, or by `kastalia serve`
//! without the app. Either writes `graph.db.endpoint` beside the graph with its address and token,
//! so [`Client::connect`] needs only the graph's folder. Edits are made for the client's principal
//! (`agent:sdk` unless [`Connect::principal`] names another): they enter the graph's history and
//! change log under that name, show in the app at once, and [`Client::undo`] takes back only them.
//!
//! The README's quick start is compiled as a doctest, so it stays true.

/* === Modules === */

/// The README's quick start, compiled by `cargo test --doc`.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeQuickStart;

mod client;
mod error;
mod values;

/* === Re-Exports === */

pub use client::{Client, Connect, DEFAULT_PRINCIPAL, Watch};
pub use error::{Error, Result};
/// The gRPC status code an [`Error::Status`] carries.
pub use tonic::Code;
pub use values::{Outline, Position, Value, properties};

/// The endpoint file a server writes beside a graph's database.
pub use kastalia_protocol::Endpoint;
/// The service's messages, as generated from `proto/kastalia/graph/v1/graph.proto`.
pub use kastalia_protocol::graph::v1 as proto;
pub use kastalia_protocol::graph::v1::{
    AttributeCondition, Backlinks, Block, BlockInfo, Change, ChangeCause, ExportFormat, ExportPagesRequest, ExportSummary, File, GraphInfo,
    Hit, Metadata, NodeKind, NodeQuery, OpKind, Page, PageInfo, QueryCell, QueryColumn, QueryRow, QuerySort, RunQueryResponse, Tag,
    TaskStatus,
};
pub use kastalia_protocol::model::v1::{Clock, Date, PropertyValue};
