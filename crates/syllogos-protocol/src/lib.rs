/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Protobuf messages for the evolving parts of the Syllogos storage format, typed property values
//! and the change log, and the graph service that the app and `syllogos-serve` expose to SDKs. The definitions live in `proto/syllogos`; `mise run generate` rewrites the
//! checked-in bindings below, which are never edited by hand.

/* === Modules === */

mod error;
pub mod graph;
pub mod model;

/* === Re-Exports === */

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
