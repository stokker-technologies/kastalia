/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Kastalia knowledge graph: nodes, typed properties, links and the undoable edits over them.

/* === Modules === */

pub mod alias;
pub mod edits;
pub mod error;
pub mod file_block;
#[cfg(any(test, feature = "fixtures"))]
pub mod fixture;
pub mod graph;
pub mod highlight;
pub mod index;
pub mod label;
pub mod layout;
pub mod markup;
pub mod merge;
pub mod metadata;
pub mod namespace;
pub mod order;
pub mod outline;
pub mod plugin;
pub mod query;
pub mod reading;
pub mod recording;
pub mod rename;
pub mod restructure;
pub mod tag;
pub mod task;
pub mod template;
pub mod toc;
pub mod website;

/* === Re-Exports === */

pub use edits::{
    ArrangePages, AttachFile, CollapseBlocks, ConvertTags, CreateNode, CreatePage, DeleteBlock, DeleteBlocks, DeleteNode, DeletePage,
    DetachFile, Edit, EditBlock, EditBlocks, EditFileBlock, Entry, ImportPage, ImportedBlock, InsertBlock, InsertFiles, JoinBlock,
    MergeBlock, MoveBlock, MoveBlocks, NestBlock, NewFile, NewPage, Op, PageParent, PageTitle, PasteBlocks, Patch, PlaceFiles, PlaceNode,
    PropertyChange, Publish, Rebase, Relabel, RenamePage, SetCollapsed, SetFile, SetFold, SetProperties, SetProperty, SetText, SetTitle,
    SetValue, Settled, Slot, SplitBlock, UndeleteNode, catalog, invert, snapshot,
};
pub use error::Error;
pub use graph::{File, FileId, Graph, Kind, Node, NodeId, Property, PropertyKind, mime};
pub use index::{Hit, Index};
pub use metadata::{Bounds, Condition, Metadata, Query, Sort, Stamp};
pub use namespace::Hierarchy;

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
