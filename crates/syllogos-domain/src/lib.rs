/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Syllogos knowledge graph: nodes, typed properties, links and the undoable edits over them.

/* === Modules === */

pub mod edits;
pub mod error;
#[cfg(any(test, feature = "fixtures"))]
pub mod fixture;
pub mod graph;
pub mod index;
pub mod markup;

/* === Re-Exports === */

pub use edits::{CreatePage, DeleteBlock, Edit, EditBlock, InsertBlock, MoveBlock, Restore, SetCollapsed, SetProperty, Slot, catalog};
pub use error::Error;
pub use graph::{Graph, Kind, Node, NodeId, Property, PropertyKind};
pub use index::Index;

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
