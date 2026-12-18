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
//! A graph is served by the desktop app while it has the graph open, or by `kastalia-serve`
//! without the app. Either writes `graph.db.endpoint` beside the graph with its address and token,
//! so [`Client::connect`] needs only the graph's folder. Edits are made for the client's principal
//! (`agent:sdk` unless [`Connect::principal`] names another): they enter the graph's history and
//! change log under that name, show in the app at once, and [`Client::undo`] takes back only them.
//!
//! ```no_run
//! use kastalia::{Client, Outline, Position};
//!
//! # async fn tour() -> kastalia::Result<()> {
//! let mut graph = Client::builder().principal("agent:reader").connect_to_graph("graphs/default").await?;
//! let page = graph.create_page("Reading List", &[Outline::new("Books").child(Outline::new("The Odyssey"))]).await?;
//! graph.insert_block(&page, Position::Last, "Articles #todo").await?;
//! for hit in graph.search("odyssey", 10).await? {
//!     println!("{}: {}", hit.page, hit.text);
//! }
//! # Ok(())
//! # }
//! ```

/* === Modules === */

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
    AttributeCondition, Backlinks, Block, BlockInfo, Change, ChangeCause, File, GraphInfo, Hit, Metadata, NodeKind, NodeQuery, OpKind,
    Page, PageInfo, QuerySort, Tag, TaskStatus,
};
pub use kastalia_protocol::model::v1::{Clock, Date, PropertyValue};
