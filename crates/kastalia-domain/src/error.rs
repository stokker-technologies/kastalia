/* ***
 *
 * kastalia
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
use crate::graph::{FileId, NodeId};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("plugin properties are reserved for the owning package")]
    ReservedProperty,

    #[error("invalid plugin property: {0}")]
    PluginProperty(&'static str),

    #[error("the Typst project is managed by file reconciliation")]
    Project,

    #[error("node {0} does not exist")]
    UnknownNode(NodeId),

    #[error("node {0} already exists")]
    NodeTaken(NodeId),

    #[error("node {0} is not a block")]
    NotABlock(NodeId),

    /// The block has no readable highlight anchor, colour or source.
    #[error("block {0} is not a highlight")]
    NotAHighlight(NodeId),

    #[error("{0:?} cannot be a label, or another block carries it: a label is letters, digits, '-', '_', '.' and ':', with a letter")]
    InvalidLabel(String),

    #[error("node {0} is not a page")]
    NotAPage(NodeId),

    #[error("page {0} is a journal, whose title is its date")]
    JournalTitle(NodeId),

    #[error("block {0} cannot be merged: it has children or is the target")]
    NotMergeable(NodeId),

    #[error("file {0} is already attached")]
    FileTaken(FileId),

    #[error("file {0} is not attached to the node")]
    MissingFile(FileId),

    #[error("{0:?} is not a SHA-256 in lowercase hexadecimal")]
    InvalidHash(String),

    #[error("a page named {0:?} already exists")]
    TitleTaken(String),

    #[error("a page needs a title")]
    EmptyTitle,

    #[error("{key:?} is not an order key, for node {node}")]
    InvalidOrder { node: NodeId, key: String },

    #[error("node {0} is not deleted")]
    NotDeleted(NodeId),

    #[error("node {block} cannot move under its own descendant {parent}")]
    Cycle { block: NodeId, parent: NodeId },

    #[error("page {page} cannot go under {parent}, which is filed beneath it")]
    PageCycle { page: NodeId, parent: NodeId },

    #[error("node {0} is a journal page, which has no parent page")]
    NotNamespaced(NodeId),

    #[error("the template {0:?} has no blocks to insert")]
    EmptyTemplate(String),

    #[error("page {0} cannot be merged into itself or take a block that is already on it")]
    SamePage(NodeId),
}

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
