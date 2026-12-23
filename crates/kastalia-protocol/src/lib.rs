/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Protobuf messages for typed properties, the change log, graph and sync services, and plugin operations.
//! The definitions live in `proto/kastalia`. Run `mise run generate` to update the checked-in bindings.

/* === Modules === */

pub mod endpoint;
mod error;
pub mod export;
pub mod graph;
pub mod model;
pub mod plugin;
pub mod server;
pub mod sync;

/* === Re-Exports === */

pub use endpoint::Endpoint;
pub use error::{Error, Result};
pub use prost::Message;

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

/// Decodes one message from its protobuf bytes.
pub fn decode<M: Message + Default>(bytes: &[u8]) -> Result<M> {
    Ok(M::decode(bytes)?)
}

/* === Private Functions === */

/* === Tests === */
