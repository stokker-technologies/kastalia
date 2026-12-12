/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Protobuf messages for the evolving parts of the Syllogos storage format: typed property values
//! and the change log. The definitions live in `proto/syllogos`; `mise run generate` rewrites the
//! checked-in bindings below, which are never edited by hand.

/* === Modules === */

/// `syllogos.model.v1`: values stored in SQLite and exchanged with agents and plugins.
pub mod model {
    pub mod v1 {
        #![allow(clippy::all, clippy::pedantic)]
        include!("generated/syllogos.model.v1.rs");
    }
}

/* === Re-Exports === */

pub use prost::Message;
