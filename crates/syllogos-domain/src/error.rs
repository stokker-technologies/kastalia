/* ***
 *
 * Syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Refusals of edits that would leave the graph inconsistent.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use crate::graph::NodeId;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GraphError {
    #[error("node {0} does not exist")]
    UnknownNode(NodeId),

    #[error("node {0} already exists")]
    NodeTaken(NodeId),

    #[error("node {0} is not a block")]
    NotABlock(NodeId),

    #[error("a page named {0:?} already exists")]
    TitleTaken(String),

    #[error("a page needs a title")]
    EmptyTitle,

    #[error("position {index} is outside the {len} children of node {parent}")]
    InvalidIndex { parent: NodeId, index: u32, len: usize },

    #[error("node {block} cannot move under its own descendant {parent}")]
    Cycle { block: NodeId, parent: NodeId },
}

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
