/* ***
 *
 * Syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Syllogos knowledge graph: nodes, typed properties, links and the undoable edits over them.

/* === Modules === */

pub mod edits;
pub mod error;
pub mod graph;
pub mod links;

/* === Re-Exports === */

pub use edits::{CreatePage, DeleteBlock, Edit, EditBlock, InsertBlock, MoveBlock, Restore, SetCollapsed, SetProperty, Slot, catalog};
pub use error::GraphError;
pub use graph::{Graph, Kind, Node, NodeId, Property, PropertyKind};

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
