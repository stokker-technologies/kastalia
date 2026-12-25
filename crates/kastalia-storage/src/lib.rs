/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// SQLite persistence for the Kastalia knowledge graph.

/* === Modules === */

pub mod access;
pub mod backup;
mod batch;
pub mod control;
pub mod error;
pub mod layout;
mod ledger;
mod migration;
pub mod query;
pub mod relay;
pub mod schema;
pub mod store;
pub mod sync;
pub mod writer;

/* === Re-Exports === */

pub use access::Role;
pub use batch::{Batch, Save, Written};
pub use error::{Error, Result};
pub use layout::GraphLayout;
pub use store::{Cause, ChangeRecord, Context, Store};
pub use sync::{Envelope, FileHistory, Log, decode_op};
pub use writer::{Progress, Writer};

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
