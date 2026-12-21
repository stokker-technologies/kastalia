/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Every change to the graph is one of these Harmos transactions. Each lowers to field-level
// operations, so its inverse is a `Patch` of forward operations that put back only what it changed,
// which is what the change log records and what sync will exchange.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;

// Third Party Imports
use harmos_runtime::state::{CatalogCodec, Invertible, StateCatalog, Transaction, TransactionEntry};
use serde::{Deserialize, Serialize};

// Local Imports
use crate::error::Error;
use crate::graph::{File, FileId, Graph, Kind, Node, NodeId, Property};
use crate::markup::normalize;
use crate::namespace::{PARENT, check_names, parent_property};
use crate::order;

/* === Constants === */

/* === Macros === */

/// Declares the `Edit` sum type over every edit, with its conversions and dispatch.
macro_rules! edits {
    ($($variant:ident),* $(,)?) => {
        /// Any edit to the graph, as Harmos records it. Harmos pairs a transaction with an inverse that
        /// names it back, so the whole sum is one cataloged transaction whose inverse is a `Patch`.
        #[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
        pub enum Edit {
            $($variant($variant),)*
        }

        $(
            impl From<$variant> for Edit {
                fn from(value: $variant) -> Self {
                    Self::$variant(value)
                }
            }
        )*

        impl Edit {
            /// The edit's type name, such as `InsertBlock`.
            pub fn name(&self) -> &'static str {
                match self {
                    $(Self::$variant(_) => stringify!($variant),)*
                }
            }

            /// The field-level operations this edit performs, in order.
            pub fn ops(&self) -> Vec<Op> {
                match self {
                    $(Self::$variant(value) => value.ops(),)*
                }
            }
        }

        impl Transaction<Graph> for Edit {
            type Error = Error;

            fn check(&self, graph: &Graph) -> Result<(), Error> {
                match self {
                    $(Self::$variant(value) => value.check(graph),)*
                }?;
                graph.check_user_ops(&self.ops())
            }

            fn apply(&self, graph: &mut Graph) {
                match self {
                    $(Self::$variant(value) => value.apply_to(graph),)*
                }
            }
        }
    };
}

edits! {
    CreatePage,
    InsertBlock,
    EditBlock,
    MoveBlock,
    NestBlock,
    SplitBlock,
    MergeBlock,
    DeleteBlock,
    SetCollapsed,
    SetProperty,
    AttachFile,
    DetachFile,
    ImportPage,
    Patch,
    Rebase,
    // New Edits Go Last, So Recorded Variants Keep Their Positions.
    DeletePage,
    SetProperties,
    PasteBlocks,
    ArrangePages,
    RenamePage,
    DeleteBlocks,
    MoveBlocks,
    ConvertTags,
    EditBlocks,
    CollapseBlocks,
    InsertFiles,
    Publish,
    Relabel,
    PlaceFiles,
    JoinBlock,
    EditFileBlock,
}

/* === Type Aliases === */

/* === Structs === */

/// Creates a page with one empty block, so it can be typed into immediately.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct CreatePage {
    pub page: NodeId,
    pub title: String,
    pub journal: Option<u32>,
    pub block: NodeId,
}

/// Inserts a block under `parent` at the place its order key gives it.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct InsertBlock {
    pub block: NodeId,
    pub parent: NodeId,
    pub order: String,
    pub content: String,
}

/// Replaces a block's text.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct EditBlock {
    pub block: NodeId,
    pub content: String,
}

/// Moves a block with its children under `parent` with a new order key; indent, outdent and
/// reorder are moves.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct MoveBlock {
    pub block: NodeId,
    pub parent: NodeId,
    pub order: String,
}

/// Moves a block under another block and unfolds that block, so the moved block stays in view; what
/// indenting under a folded sibling does, as one step.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct NestBlock {
    pub block: NodeId,
    pub parent: NodeId,
    pub order: String,
}

/// Splits a block at the caret as one step: the block keeps `head`, and a new block `next` with `tail`
/// goes under `parent` at `order`.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct SplitBlock {
    pub block: NodeId,
    pub head: String,
    pub next: NodeId,
    pub parent: NodeId,
    pub order: String,
    pub tail: String,
}

/// Joins a childless block into another as one step: `into` takes `content` and `block` is deleted.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct MergeBlock {
    pub block: NodeId,
    pub into: NodeId,
    pub content: String,
}

/// Deletes a block and everything beneath it, leaving tombstones.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct DeleteBlock {
    pub block: NodeId,
}

/// Deletes several blocks and everything beneath them as one step, as deleting a selection does.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct DeleteBlocks {
    pub blocks: Vec<NodeId>,
}

/// Makes pages into tags and rewrites blocks, as one step: see [`crate::tag::adopt`].
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct ConvertTags {
    pub tags: Vec<SetProperty>,
    pub blocks: Vec<EditBlock>,
}

/// Gives blocks labels and rewrites the blocks that reference them, as one step: see
/// [`crate::label::to_labels`] and [`crate::label::rename`]. Each change in `labels` sets a block's
/// `label` property.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Relabel {
    pub labels: Vec<SetProperty>,
    pub blocks: Vec<EditBlock>,
}

/// Adds a file block for each file beside other blocks as one step, as pasting or picking files in a
/// block does: like [`InsertFiles`], under `parent` at the given orders, and when `remove` names an
/// empty block, the files take its place and it is deleted. See [`crate::file_block::place`].
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct PlaceFiles {
    pub parent: NodeId,
    pub blocks: Vec<NewFile>,
    pub remove: Option<NodeId>,
}

/// Joins a block into another as one step, as Backspace at the start of a block does: `into` takes
/// `content`, the block's children move as `moves` say, and the block is deleted. Every child must
/// move, so nothing is deleted with it. See [`crate::outline::join`].
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct JoinBlock {
    pub block: NodeId,
    pub into: NodeId,
    pub content: String,
    pub moves: Vec<MoveBlock>,
}

/// Changes a file block's text and its file's row as one step, as renaming a file or editing its
/// caption does. See [`crate::file_block::describe`].
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct EditFileBlock {
    pub block: NodeId,
    pub content: String,
    pub file: File,
}

/// Replaces the text of several blocks as one step, as Replace All does.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct EditBlocks {
    pub blocks: Vec<EditBlock>,
}

/// Folds or unfolds several blocks as one step, as Collapse All and Expand All do.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct CollapseBlocks {
    pub blocks: Vec<NodeId>,
    pub collapsed: bool,
}

/// Moves several blocks as one step, as indenting, outdenting or dragging a selection does. Each move
/// is checked against the graph as it was before the edit, so the moves must not depend on each other.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct MoveBlocks {
    pub moves: Vec<MoveBlock>,
}

/// Deletes a page and its whole outline, leaving tombstones, so an undo brings it back. References to
/// its title on other pages are text and stay as they are; following one creates a new, empty page.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct DeletePage {
    pub page: NodeId,
}

/// Files pages under parent pages as one step: creates the pages listed in `create`, each with one
/// empty block, then sets or, with no parent, clears each `parents` link. Opening `Projects/Acme/Q1`
/// is one of these, creating whichever of `Projects`, `Projects/Acme` and the page itself are missing
/// and linking each to the one before.
#[derive(harmos_runtime::Described, Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct ArrangePages {
    pub create: Vec<CreatePage>,
    pub parents: Vec<PageParent>,

    /// Pages whose own name changes as they are filed, as a page still named by its whole
    /// `Projects/Acme` title takes the name `Acme` under `Projects`.
    #[serde(default)]
    pub titles: Vec<PageTitle>,
}

/// Renames pages and rewrites what names them as one step, so references keep pointing at the page
/// and one undo restores every title and text. [`crate::rename::rename`] builds it: the page, the
/// namespace pages under it, each block whose links or tags named an old title, and `tags` property
/// members that did.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct RenamePage {
    pub titles: Vec<PageTitle>,
    pub blocks: Vec<EditBlock>,
    pub values: Vec<SetProperty>,
}

/// One new title of a [`RenamePage`] edit.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct PageTitle {
    pub page: NodeId,
    pub title: String,
}

/// One link of an [`ArrangePages`] edit: `page` goes under `parent`, or to the top level with none.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct PageParent {
    pub page: NodeId,
    pub parent: Option<NodeId>,
}

/// Folds or unfolds a block's children.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct SetCollapsed {
    pub block: NodeId,
    pub collapsed: bool,
}

/// Sets or, with no value, removes a typed property on any node.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct SetProperty {
    pub node: NodeId,
    pub key: String,
    pub value: Option<Property>,
}

/// Sets or removes several properties of one node as one step, such as a task's status together with
/// the time log entry the status starts or stops.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct SetProperties {
    pub node: NodeId,
    pub changes: Vec<PropertyChange>,
}

/// One property of a [`SetProperties`] edit; no value removes it.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct PropertyChange {
    pub key: String,
    pub value: Option<Property>,
}

/// Adds a file block for each file under `parent` as one step, as pasting or dropping files does:
/// each block's text is the `file` fence naming its blob, and it holds that file's row. See
/// [`crate::file_block`].
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct InsertFiles {
    pub parent: NodeId,
    pub blocks: Vec<NewFile>,
}

/// One file block `InsertFiles` adds.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct NewFile {
    pub block: NodeId,
    pub order: String,
    pub file: File,
}

/// Attaches a file whose bytes are already in the blob store to a live node.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct AttachFile {
    pub node: NodeId,
    pub file: File,
}

/// Detaches a file from its node. The blob stays, so an undo brings the file back.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct DetachFile {
    pub node: NodeId,
    pub file: FileId,
}

/// Imports one page and its outline as a single edit, so an import is checked like any other edit and
/// undoes a page at a time. The page is created when `create` is given; otherwise the blocks are added
/// to the live page `page`. Blocks are listed parents first.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct ImportPage {
    pub page: NodeId,
    pub create: Option<NewPage>,
    pub properties: Vec<Entry>,
    pub blocks: Vec<ImportedBlock>,
}

/// Fills a block and inserts an outline beside and beneath it as one step, as inserting a template
/// does: `block` takes `content` and `properties`, and each of `blocks` goes under a live node or
/// under a block listed before it. Blocks are listed parents first.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct PasteBlocks {
    pub block: NodeId,
    pub content: String,
    pub properties: Vec<Entry>,
    pub blocks: Vec<ImportedBlock>,
}

/// The title and journal day of a page an import creates.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct NewPage {
    pub title: String,
    pub journal: Option<u32>,
}

/// One imported block, placed under the page or a block listed before it.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct ImportedBlock {
    pub id: NodeId,
    pub parent: NodeId,
    pub order: String,
    pub content: String,
    pub collapsed: bool,
    pub properties: Vec<Entry>,
}

/// One property of an imported page or block.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub key: String,
    pub value: Property,
}

/// Applies operations as they are; the inverse of every edit, and what undo and redo commit.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Patch {
    pub ops: Vec<Op>,
}

/// Atomically publish the affected slots of a resolved merge, including changes of visibility.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Publish {
    #[serde(skip)]
    pub project: Option<NodeId>,
    pub nodes: Vec<Settled>,
}

/// Retained for previously recorded Harmos transactions.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Rebase {
    pub nodes: Vec<Settled>,
}

/// One node of a [`Rebase`] and the state it ends in.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Settled {
    pub id: NodeId,
    pub slot: Slot,
}

/// Supplies the identity and defaults for a new node.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct CreateNode {
    pub id: NodeId,
    pub kind: Kind,
    pub parent: Option<NodeId>,
    pub order: String,
    pub title: String,
    pub content: String,
    pub journal: Option<u32>,
}

/// Puts a node under `parent` with an order key.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct PlaceNode {
    pub node: NodeId,
    pub parent: NodeId,
    pub order: String,
}

#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct SetText {
    pub node: NodeId,
    pub text: String,
}

#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct SetTitle {
    pub node: NodeId,
    pub title: String,
}

#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct SetFold {
    pub node: NodeId,
    pub collapsed: bool,
}

/// Sets one property key; `None` is a tombstone.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct SetValue {
    pub node: NodeId,
    pub key: String,
    pub value: Option<Property>,
}

/// Puts one file row on a node; `None` is a tombstone.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct SetFile {
    pub node: NodeId,
    pub file: FileId,
    pub entry: Option<File>,
}

/// Tombstones a node and its live subtree.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct DeleteNode {
    pub node: NodeId,
}

/// Brings a tombstoned node and the subtree deleted with it back.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct UndeleteNode {
    pub node: NodeId,
}

/* === Enums === */

/// The state a [`Rebase`] puts one node into.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub enum Slot {
    Live(Node),
    Deleted(Node),
    Absent,
}

/// One field-level operation: the unit the change log stores and sync will exchange.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub enum Op {
    Create(CreateNode),
    Place(PlaceNode),
    Text(SetText),
    Title(SetTitle),
    Fold(SetFold),
    Value(SetValue),
    Delete(DeleteNode),
    Undelete(UndeleteNode),
    File(SetFile),
}

/* === Traits === */

/// What an edit checks and how it lowers to operations.
trait Lower {
    fn check(&self, graph: &Graph) -> Result<(), Error>;
    fn ops(&self) -> Vec<Op>;

    /// Applies the edit, which is applying its operations in order for every edit but [`Rebase`].
    fn apply_to(&self, graph: &mut Graph) {
        for op in self.ops() {
            op.apply(graph);
        }
    }
}

/* === Implementations === */

impl Edit {
    pub const ENTRY: TransactionEntry<Graph, Self> = TransactionEntry::new("graph.edit").reversible::<Self>();

    /// Checks and applies this edit outside Harmos, for tools and tests that hold the graph directly.
    pub fn commit_to(&self, graph: &mut Graph) -> Result<(), Error> {
        self.check(graph)?;
        self.apply(graph);
        Ok(())
    }

    /// The nodes whose stored rows this edit changed, read from `after`, the graph it left: each
    /// node an operation names, the whole subtree a delete or undelete moved, and every node a
    /// rebase settled. A parent whose children changed is not among them, as children are no row.
    pub fn touched(&self, after: &Graph) -> Vec<NodeId> {
        if let Self::Publish(publish) = self {
            return publish.nodes.iter().map(|s| s.id).collect();
        }
        if let Self::Rebase(rebase) = self {
            return rebase.nodes.iter().map(|settled| settled.id).collect();
        }
        let mut seen = std::collections::BTreeSet::new();
        self.ops().iter().flat_map(|op| op.touched(after)).filter(|id| seen.insert(*id)).collect()
    }
}

impl Invertible<Graph> for Edit {
    type Inverse = Self;

    fn inverse(&self, before: &Graph) -> Self {
        Self::Patch(Patch { ops: invert(&self.ops(), before) })
    }
}

impl CatalogCodec for Edit {
    fn identify(&self) -> (harmos_runtime::DefinitionId, u32) {
        Self::ENTRY.definition()
    }

    fn encode<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.serialize(serializer)
    }
}

impl Graph {
    /// Reject direct writes, moves into the carrier and attempts to create the reserved id.
    pub fn check_user_ops(&self, ops: &[Op]) -> Result<(), Error> {
        for op in ops {
            let parent = match op {
                Op::Value(set) if crate::plugin::reserved(&set.key) => return Err(Error::ReservedProperty),
                Op::Create(create) => create.parent,
                Op::Place(place) => Some(place.parent),
                Op::Value(set) if set.key == crate::namespace::PARENT => set.value.as_ref().and_then(|p| NodeId::parse(&p.value)),
                _ => None,
            };
            if self.is_project(op.node()) || parent.is_some_and(|id| self.is_project(id)) {
                return Err(Error::Project);
            }
        }
        Ok(())
    }
}

impl Lower for CreatePage {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require_free(self.page)?;
        graph.require_free(self.block)?;
        if self.page == self.block {
            return Err(Error::NodeTaken(self.block));
        }
        if self.title.trim().is_empty() {
            return Err(Error::EmptyTitle);
        }
        // A New Page Starts at the Top Level, Where No Page May Have Its Name Already.
        match graph.name_taken(None, &self.title, &[]) {
            true => Err(Error::TitleTaken(self.title.clone())),
            false => Ok(()),
        }
    }

    fn ops(&self) -> Vec<Op> {
        vec![
            Op::Create(CreateNode {
                id: self.page,
                kind: Kind::Page,
                parent: None,
                order: String::new(),
                title: self.title.trim().to_owned(),
                content: String::new(),
                journal: self.journal,
            }),
            Op::Create(CreateNode {
                id: self.block,
                kind: Kind::Block,
                parent: Some(self.page),
                order: order::between(None, None),
                title: String::new(),
                content: String::new(),
                journal: None,
            }),
        ]
    }
}

impl Lower for InsertBlock {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require_free(self.block)?;
        graph.require(self.parent)?;
        check_order(self.block, &self.order)
    }

    fn ops(&self) -> Vec<Op> {
        vec![Op::Create(CreateNode {
            id: self.block,
            kind: Kind::Block,
            parent: Some(self.parent),
            order: self.order.clone(),
            title: String::new(),
            content: self.content.clone(),
            journal: None,
        })]
    }
}

impl Lower for EditBlock {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require_block(self.block).map(|_| ())
    }

    fn ops(&self) -> Vec<Op> {
        vec![Op::Text(SetText {
            node: self.block,
            text: self.content.clone(),
        })]
    }
}

impl Lower for MoveBlock {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require_block(self.block)?;
        graph.require(self.parent)?;
        if graph.is_within(self.parent, self.block) {
            return Err(Error::Cycle { block: self.block, parent: self.parent });
        }
        check_order(self.block, &self.order)
    }

    fn ops(&self) -> Vec<Op> {
        vec![Op::Place(PlaceNode {
            node: self.block,
            parent: self.parent,
            order: self.order.clone(),
        })]
    }
}

impl NestBlock {
    fn movement(&self) -> MoveBlock {
        MoveBlock {
            block: self.block,
            parent: self.parent,
            order: self.order.clone(),
        }
    }
}

impl Lower for NestBlock {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require_block(self.parent)?;
        self.movement().check(graph)
    }

    fn ops(&self) -> Vec<Op> {
        let mut ops = vec![Op::Fold(SetFold { node: self.parent, collapsed: false })];
        ops.extend(self.movement().ops());
        ops
    }
}

impl SplitBlock {
    fn parts(&self) -> (EditBlock, InsertBlock) {
        let head = EditBlock {
            block: self.block,
            content: self.head.clone(),
        };
        let tail = InsertBlock {
            block: self.next,
            parent: self.parent,
            order: self.order.clone(),
            content: self.tail.clone(),
        };
        (head, tail)
    }
}

impl Lower for SplitBlock {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        let (head, tail) = self.parts();
        head.check(graph)?;
        tail.check(graph)
    }

    fn ops(&self) -> Vec<Op> {
        let (head, tail) = self.parts();
        [head.ops(), tail.ops()].concat()
    }
}

impl Lower for MergeBlock {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require_block(self.into)?;
        let node = graph.require_block(self.block)?;
        if self.block == self.into || !node.children.is_empty() {
            return Err(Error::NotMergeable(self.block));
        }
        Ok(())
    }

    fn ops(&self) -> Vec<Op> {
        vec![
            Op::Text(SetText {
                node: self.into,
                text: self.content.clone(),
            }),
            Op::Delete(DeleteNode { node: self.block }),
        ]
    }
}

impl Lower for DeleteBlock {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require_block(self.block).map(|_| ())
    }

    fn ops(&self) -> Vec<Op> {
        vec![Op::Delete(DeleteNode { node: self.block })]
    }
}

impl Lower for DeleteBlocks {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        let mut seen = std::collections::HashSet::new();
        for block in &self.blocks {
            graph.require_block(*block)?;
            if !seen.insert(*block) {
                return Err(Error::NodeTaken(*block));
            }
        }
        Ok(())
    }

    fn ops(&self) -> Vec<Op> {
        self.blocks.iter().map(|block| Op::Delete(DeleteNode { node: *block })).collect()
    }
}

impl Lower for MoveBlocks {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        let mut seen = std::collections::HashSet::new();
        for movement in &self.moves {
            movement.check(graph)?;
            if !seen.insert(movement.block) {
                return Err(Error::NodeTaken(movement.block));
            }
            // Two Blocks May Not Each Move Under the Other's Outline.
            if let Some(other) = self.moves.iter().find(|other| {
                other.block != movement.block
                    && graph.is_within(movement.parent, other.block)
                    && graph.is_within(other.parent, movement.block)
            }) {
                return Err(Error::Cycle {
                    block: movement.block,
                    parent: other.block,
                });
            }
        }
        Ok(())
    }

    fn ops(&self) -> Vec<Op> {
        self.moves.iter().flat_map(Lower::ops).collect()
    }
}

impl Lower for DeletePage {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        let node = graph.require(self.page)?;
        if node.kind == Kind::Page { Ok(()) } else { Err(Error::NotAPage(self.page)) }
    }

    fn ops(&self) -> Vec<Op> {
        vec![Op::Delete(DeleteNode { node: self.page })]
    }
}

impl Lower for SetCollapsed {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require_block(self.block).map(|_| ())
    }

    fn ops(&self) -> Vec<Op> {
        vec![Op::Fold(SetFold {
            node: self.block,
            collapsed: self.collapsed,
        })]
    }
}

impl Lower for SetProperty {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require(self.node).map(|_| ())
    }

    fn ops(&self) -> Vec<Op> {
        vec![Op::Value(SetValue {
            node: self.node,
            key: self.key.clone(),
            value: self.value.clone(),
        })]
    }
}

impl Lower for SetProperties {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require(self.node).map(|_| ())
    }

    fn ops(&self) -> Vec<Op> {
        self.changes
            .iter()
            .map(|change| {
                Op::Value(SetValue {
                    node: self.node,
                    key: change.key.clone(),
                    value: change.value.clone(),
                })
            })
            .collect()
    }
}

impl Lower for AttachFile {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require(self.node)?;
        if graph.file_owner(self.file.id).is_some() {
            return Err(Error::FileTaken(self.file.id));
        }
        if self.file.hash.len() != 64 || !self.file.hash.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(Error::InvalidHash(self.file.hash.clone()));
        }
        Ok(())
    }

    fn ops(&self) -> Vec<Op> {
        vec![Op::File(SetFile {
            node: self.node,
            file: self.file.id,
            entry: Some(self.file.clone()),
        })]
    }
}

impl Lower for InsertFiles {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require(self.parent)?;
        let mut blocks = std::collections::HashSet::new();
        let mut files = std::collections::HashSet::new();
        for new in &self.blocks {
            graph.require_free(new.block)?;
            check_order(new.block, &new.order)?;
            if !blocks.insert(new.block) {
                return Err(Error::NodeTaken(new.block));
            }
            if !files.insert(new.file.id) {
                return Err(Error::FileTaken(new.file.id));
            }
            AttachFile {
                node: self.parent,
                file: new.file.clone(),
            }
            .check(graph)?;
        }
        Ok(())
    }

    fn ops(&self) -> Vec<Op> {
        self.blocks
            .iter()
            .flat_map(|new| {
                [
                    Op::Create(CreateNode {
                        id: new.block,
                        kind: Kind::Block,
                        parent: Some(self.parent),
                        order: new.order.clone(),
                        title: String::new(),
                        content: crate::file_block::fence(&new.file.hash),
                        journal: None,
                    }),
                    Op::File(SetFile {
                        node: new.block,
                        file: new.file.id,
                        entry: Some(new.file.clone()),
                    }),
                ]
            })
            .collect()
    }
}

impl Lower for PlaceFiles {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        InsertFiles {
            parent: self.parent,
            blocks: self.blocks.clone(),
        }
        .check(graph)?;
        if let Some(remove) = self.remove {
            // Only an Empty Leaf Gives Way, So Nothing Is Lost With It.
            let node = graph.require_block(remove)?;
            if remove == self.parent || !node.children.is_empty() {
                return Err(Error::NotMergeable(remove));
            }
        }
        Ok(())
    }

    fn ops(&self) -> Vec<Op> {
        let mut ops = InsertFiles {
            parent: self.parent,
            blocks: self.blocks.clone(),
        }
        .ops();
        ops.extend(self.remove.map(|node| Op::Delete(DeleteNode { node })));
        ops
    }
}

impl Lower for JoinBlock {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require_block(self.into)?;
        let node = graph.require_block(self.block)?;
        if self.block == self.into || graph.is_within(self.into, self.block) {
            return Err(Error::NotMergeable(self.block));
        }
        let mut moved = std::collections::HashSet::new();
        for movement in &self.moves {
            if !node.children.contains(&movement.block) || !moved.insert(movement.block) || graph.is_within(movement.parent, self.block) {
                return Err(Error::NotMergeable(self.block));
            }
            movement.check(graph)?;
        }
        if moved.len() != node.children.len() {
            return Err(Error::NotMergeable(self.block));
        }
        Ok(())
    }

    fn ops(&self) -> Vec<Op> {
        let mut ops = vec![Op::Text(SetText {
            node: self.into,
            text: self.content.clone(),
        })];
        ops.extend(self.moves.iter().flat_map(Lower::ops));
        ops.push(Op::Delete(DeleteNode { node: self.block }));
        ops
    }
}

impl Lower for EditFileBlock {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        let node = graph.require_block(self.block)?;
        match node.file(self.file.id).is_some() {
            true => Ok(()),
            false => Err(Error::MissingFile(self.file.id)),
        }
    }

    fn ops(&self) -> Vec<Op> {
        vec![
            Op::Text(SetText {
                node: self.block,
                text: self.content.clone(),
            }),
            Op::File(SetFile {
                node: self.block,
                file: self.file.id,
                entry: Some(self.file.clone()),
            }),
        ]
    }
}

impl Lower for DetachFile {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        match graph.require(self.node)?.file(self.file).is_some() {
            true => Ok(()),
            false => Err(Error::MissingFile(self.file)),
        }
    }

    fn ops(&self) -> Vec<Op> {
        vec![Op::File(SetFile {
            node: self.node,
            file: self.file,
            entry: None,
        })]
    }
}

impl Lower for ArrangePages {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        let mut created: HashMap<NodeId, String> = HashMap::new();
        for page in &self.create {
            if page.journal.is_some() {
                return Err(Error::NotNamespaced(page.page));
            }
            graph.require_free(page.page)?;
            graph.require_free(page.block)?;
            if page.page == page.block {
                return Err(Error::NodeTaken(page.block));
            }
            if page.title.trim().is_empty() {
                return Err(Error::EmptyTitle);
            }
            for id in [page.page, page.block] {
                if created.contains_key(&id) || self.create.iter().filter(|other| other.page == id || other.block == id).count() > 1 {
                    return Err(Error::NodeTaken(id));
                }
            }
            created.insert(page.page, page.title.clone());
        }
        let mut names: HashMap<NodeId, String> = HashMap::new();
        for entry in &self.titles {
            let node = graph.require(entry.page)?;
            if node.kind != Kind::Page {
                return Err(Error::NotAPage(entry.page));
            }
            if node.journal.is_some() {
                return Err(Error::JournalTitle(entry.page));
            }
            if entry.title.trim().is_empty() {
                return Err(Error::EmptyTitle);
            }
            names.insert(entry.page, entry.title.clone());
        }
        // A Page Can Be Filed Only Among Named Pages, Live or Created Here.
        let named = |id: NodeId| match graph.node(id) {
            Some(node) if node.kind == Kind::Page && node.journal.is_none() => Ok(()),
            Some(node) if node.kind == Kind::Page => Err(Error::NotNamespaced(id)),
            Some(_) => Err(Error::NotAPage(id)),
            None if created.contains_key(&id) => Ok(()),
            None => Err(Error::UnknownNode(id)),
        };
        let mut links: HashMap<NodeId, Option<NodeId>> = HashMap::new();
        for link in &self.parents {
            named(link.page)?;
            if let Some(parent) = link.parent {
                named(parent)?;
            }
            links.insert(link.page, link.parent);
        }
        // The Links After This Edit May Not Loop Back to a Page They Start From.
        let parent_of = |page: NodeId| match links.get(&page) {
            Some(parent) => *parent,
            None => graph.node(page).and_then(|_| graph.page_parent(page)),
        };
        for link in &self.parents {
            let mut current = link.parent;
            let mut steps = 0;
            while let Some(parent) = current {
                if parent == link.page {
                    return Err(Error::PageCycle {
                        page: link.page,
                        parent: link.parent.unwrap_or(parent),
                    });
                }
                steps += 1;
                if steps > graph.nodes.len() + self.create.len() {
                    break;
                }
                current = parent_of(parent);
            }
        }
        let created: Vec<(NodeId, &str)> = self.create.iter().map(|page| (page.page, page.title.as_str())).collect();
        check_names(graph, &created, &names, &links)
    }

    fn ops(&self) -> Vec<Op> {
        let mut ops: Vec<Op> = self.create.iter().flat_map(Lower::ops).collect();
        ops.extend(self.titles.iter().map(|entry| {
            Op::Title(SetTitle {
                node: entry.page,
                title: entry.title.trim().to_owned(),
            })
        }));
        ops.extend(self.parents.iter().map(|link| {
            Op::Value(SetValue {
                node: link.page,
                key: PARENT.to_owned(),
                value: link.parent.map(parent_property),
            })
        }));
        ops
    }
}

impl Lower for RenamePage {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        let mut renamed: HashMap<NodeId, String> = HashMap::new();
        for entry in &self.titles {
            let node = graph.require(entry.page)?;
            if node.kind != Kind::Page {
                return Err(Error::NotAPage(entry.page));
            }
            if node.journal.is_some() {
                return Err(Error::JournalTitle(entry.page));
            }
            if entry.title.trim().is_empty() {
                return Err(Error::EmptyTitle);
            }
            if renamed.insert(entry.page, normalize(&entry.title)).is_some() {
                return Err(Error::NodeTaken(entry.page));
            }
        }
        // No Two Pages Under One Parent Share a Name After the Edit, Moves Included.
        let names: HashMap<NodeId, String> = self.titles.iter().map(|entry| (entry.page, entry.title.clone())).collect();
        let mut parents: HashMap<NodeId, Option<NodeId>> = HashMap::new();
        for value in self.values.iter().filter(|value| value.key == PARENT) {
            let parent = value.value.as_ref().and_then(|property| NodeId::parse(&property.value));
            if parent == Some(value.node) || parent.is_some_and(|parent| graph.is_page_within(parent, value.node)) {
                return Err(Error::PageCycle {
                    page: value.node,
                    parent: parent.unwrap_or(value.node),
                });
            }
            parents.insert(value.node, parent);
        }
        check_names(graph, &[], &names, &parents)?;
        for block in &self.blocks {
            block.check(graph)?;
        }
        for value in &self.values {
            value.check(graph)?;
        }
        Ok(())
    }

    fn ops(&self) -> Vec<Op> {
        let mut ops: Vec<Op> = self
            .titles
            .iter()
            .map(|entry| {
                Op::Title(SetTitle {
                    node: entry.page,
                    title: entry.title.trim().to_owned(),
                })
            })
            .collect();
        ops.extend(self.blocks.iter().flat_map(Lower::ops));
        ops.extend(self.values.iter().flat_map(Lower::ops));
        ops
    }
}

impl Lower for ConvertTags {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        for mark in &self.tags {
            if graph.require(mark.node)?.kind != Kind::Page {
                return Err(Error::NotAPage(mark.node));
            }
            mark.check(graph)?;
        }
        for block in &self.blocks {
            block.check(graph)?;
        }
        Ok(())
    }

    fn ops(&self) -> Vec<Op> {
        let mut ops: Vec<Op> = self.tags.iter().flat_map(Lower::ops).collect();
        ops.extend(self.blocks.iter().flat_map(Lower::ops));
        ops
    }
}

impl Lower for Relabel {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        for label in &self.labels {
            graph.require_block(label.node)?;
            if label.key != crate::label::LABEL {
                return Err(Error::InvalidLabel(label.key.clone()));
            }
            label.check(graph)?;
        }
        self.blocks.iter().try_for_each(|block| block.check(graph))
    }

    fn ops(&self) -> Vec<Op> {
        let mut ops: Vec<Op> = self.labels.iter().flat_map(Lower::ops).collect();
        ops.extend(self.blocks.iter().flat_map(Lower::ops));
        ops
    }
}

impl Lower for EditBlocks {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        self.blocks.iter().try_for_each(|block| block.check(graph))
    }

    fn ops(&self) -> Vec<Op> {
        self.blocks.iter().flat_map(Lower::ops).collect()
    }
}

impl Lower for CollapseBlocks {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        self.blocks.iter().try_for_each(|block| graph.require_block(*block).map(|_| ()))
    }

    fn ops(&self) -> Vec<Op> {
        self.blocks.iter().map(|block| Op::Fold(SetFold { node: *block, collapsed: self.collapsed })).collect()
    }
}

impl Lower for ImportPage {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        match &self.create {
            Some(page) => {
                graph.require_free(self.page)?;
                if page.title.trim().is_empty() {
                    return Err(Error::EmptyTitle);
                }
                // The Page Goes Where Its `parent` Entry Files It, or to the Top Level.
                let parent = self
                    .properties
                    .iter()
                    .find(|entry| entry.key == PARENT)
                    .and_then(|entry| NodeId::parse(&entry.value.value))
                    .filter(|parent| graph.node(*parent).is_some_and(|node| node.kind == Kind::Page && node.journal.is_none()));
                if graph.name_taken(parent, &page.title, &[]) {
                    return Err(Error::TitleTaken(page.title.clone()));
                }
            }
            None => {
                if graph.require(self.page)?.kind != Kind::Page {
                    return Err(Error::NotAPage(self.page));
                }
            }
        }
        let mut placed = std::collections::HashSet::from([self.page]);
        for block in &self.blocks {
            graph.require_free(block.id)?;
            if !placed.contains(&block.parent) {
                return Err(Error::UnknownNode(block.parent));
            }
            check_order(block.id, &block.order)?;
            if !placed.insert(block.id) {
                return Err(Error::NodeTaken(block.id));
            }
        }
        Ok(())
    }

    fn ops(&self) -> Vec<Op> {
        let value = |node: NodeId, entry: &Entry| {
            Op::Value(SetValue {
                node,
                key: entry.key.clone(),
                value: Some(entry.value.clone()),
            })
        };
        let mut ops = Vec::new();
        if let Some(page) = &self.create {
            ops.push(Op::Create(CreateNode {
                id: self.page,
                kind: Kind::Page,
                parent: None,
                order: String::new(),
                title: page.title.trim().to_owned(),
                content: String::new(),
                journal: page.journal,
            }));
        }
        ops.extend(self.properties.iter().map(|entry| value(self.page, entry)));
        create_blocks(&self.blocks, &mut ops);
        ops
    }
}

impl Lower for PasteBlocks {
    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require_block(self.block)?;
        let mut placed = std::collections::HashSet::new();
        for block in &self.blocks {
            graph.require_free(block.id)?;
            if !placed.contains(&block.parent) {
                graph.require(block.parent)?;
            }
            check_order(block.id, &block.order)?;
            if !placed.insert(block.id) {
                return Err(Error::NodeTaken(block.id));
            }
        }
        Ok(())
    }

    fn ops(&self) -> Vec<Op> {
        let mut ops = vec![Op::Text(SetText {
            node: self.block,
            text: self.content.clone(),
        })];
        ops.extend(self.properties.iter().map(|entry| {
            Op::Value(SetValue {
                node: self.block,
                key: entry.key.clone(),
                value: Some(entry.value.clone()),
            })
        }));
        create_blocks(&self.blocks, &mut ops);
        ops
    }
}

impl Lower for Publish {
    fn check(&self, _: &Graph) -> Result<(), Error> {
        Ok(())
    }
    fn ops(&self) -> Vec<Op> {
        Vec::new()
    }
    fn apply_to(&self, graph: &mut Graph) {
        if let Some(project) = self.project {
            graph.project = Some(project);
        }
        publish(&self.nodes, graph);
    }
}

impl Lower for Rebase {
    fn check(&self, _: &Graph) -> Result<(), Error> {
        Ok(())
    }

    fn ops(&self) -> Vec<Op> {
        Vec::new()
    }

    fn apply_to(&self, graph: &mut Graph) {
        publish(&self.nodes, graph);
    }
}

fn publish(nodes: &[Settled], graph: &mut Graph) {
    for Settled { id, slot } in nodes {
        graph.nodes.remove(id);
        graph.tombstones.remove(id);
        match slot {
            Slot::Live(node) => graph.nodes.insert(*id, node.clone()),
            Slot::Deleted(node) => graph.tombstones.insert(*id, node.clone()),
            Slot::Absent => None,
        };
    }
}

impl Lower for Patch {
    /// A patch is made by inverting an accepted edit, so it applies to the graph it was made for.
    fn check(&self, _: &Graph) -> Result<(), Error> {
        Ok(())
    }

    fn ops(&self) -> Vec<Op> {
        self.ops.clone()
    }
}

impl Op {
    /// The node the operation is about.
    pub fn node(&self) -> NodeId {
        match self {
            Self::Create(op) => op.id,
            Self::Place(op) => op.node,
            Self::Text(op) => op.node,
            Self::Title(op) => op.node,
            Self::Fold(op) => op.node,
            Self::Value(op) => op.node,
            Self::Delete(op) => op.node,
            Self::Undelete(op) => op.node,
            Self::File(op) => op.node,
        }
    }

    /// The operation's name in snake case, as the change log stores it.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Create(_) => "create",
            Self::Place(_) => "place",
            Self::Text(_) => "text",
            Self::Title(_) => "title",
            Self::Fold(_) => "fold",
            Self::Value(_) => "value",
            Self::Delete(_) => "delete",
            Self::Undelete(_) => "undelete",
            Self::File(_) => "file",
        }
    }

    /// Applies the operation, skipping one that no longer fits, such as a place under a missing node.
    pub fn apply(&self, graph: &mut Graph) {
        match self {
            Self::Create(op) => {
                if graph.require_free(op.id).is_err() {
                    return;
                }
                let node = Node {
                    kind: op.kind,
                    name: op.title.clone(),
                    content: op.content.clone(),
                    parent: op.parent,
                    order: op.order.clone(),
                    journal: op.journal,
                    ..Node::default()
                };
                graph.nodes.insert(op.id, node);
                if let Some(parent) = op.parent {
                    graph.attach(parent, op.id);
                }
            }
            Self::Place(op) => {
                if !graph.nodes.contains_key(&op.parent) || graph.is_within(op.parent, op.node) {
                    return;
                }
                graph.detach(op.node);
                if let Some(node) = graph.nodes.get_mut(&op.node) {
                    node.parent = Some(op.parent);
                    node.order.clone_from(&op.order);
                    graph.attach(op.parent, op.node);
                }
            }
            Self::Text(op) => {
                if let Some(node) = graph.node_or_tombstone_mut(op.node) {
                    node.content.clone_from(&op.text);
                }
            }
            Self::Title(op) => {
                if let Some(node) = graph.node_or_tombstone_mut(op.node) {
                    node.name.clone_from(&op.title);
                }
            }
            Self::Fold(op) => {
                if let Some(node) = graph.node_or_tombstone_mut(op.node) {
                    node.collapsed = op.collapsed;
                }
            }
            Self::Value(op) => {
                if let Some(node) = graph.node_or_tombstone_mut(op.node) {
                    match &op.value {
                        Some(value) => node.properties.insert(op.key.clone(), value.clone()),
                        None => node.properties.remove(&op.key),
                    };
                }
            }
            Self::File(op) => {
                if let Some(node) = graph.node_or_tombstone_mut(op.node) {
                    match &op.entry {
                        Some(entry) => node.put_file(File { id: op.file, ..entry.clone() }),
                        None => node.remove_file(op.file),
                    }
                }
            }
            Self::Delete(op) => {
                if !graph.nodes.contains_key(&op.node) {
                    return;
                }
                graph.detach(op.node);
                for id in graph.subtree(op.node) {
                    if let Some(node) = graph.nodes.remove(&id) {
                        graph.tombstones.insert(id, node);
                    }
                }
            }
            Self::Undelete(op) => {
                let parent = graph.tombstones.get(&op.node).map(|node| node.parent);
                let Some(parent) = parent else { return };
                if parent.is_some_and(|parent| !graph.nodes.contains_key(&parent)) {
                    return;
                }
                let mut stack = vec![op.node];
                while let Some(id) = stack.pop() {
                    if let Some(node) = graph.tombstones.remove(&id) {
                        stack.extend(node.children.iter().copied());
                        graph.nodes.insert(id, node);
                    }
                }
                if let Some(parent) = parent {
                    graph.attach(parent, op.node);
                }
            }
        }
    }

    /// The nodes whose stored rows this operation changed, read from `after`, the graph it left: a
    /// deleted or undeleted node takes its subtree along, and any other operation writes its node.
    pub fn touched(&self, after: &Graph) -> Vec<NodeId> {
        match self {
            Self::Delete(op) => tombstoned_subtree(after, op.node),
            Self::Undelete(op) if after.node(op.node).is_some() => after.subtree(op.node),
            _ => vec![self.node()],
        }
    }
}

/* === Public Functions === */

/// The Harmos state catalog: one reversible transaction carrying any edit.
pub fn catalog() -> StateCatalog<Graph, Edit> {
    StateCatalog::new().transaction(Edit::ENTRY, wrap, project)
}

/// Operations that describe `graph` from nothing, tombstones included, for export: every live node in tree order with its fold, properties and files, then every deleted
/// subtree, created and deleted again so it keeps its shape and the root it was deleted with.
pub fn snapshot(graph: &Graph) -> Vec<Op> {
    fn emit(graph: &Graph, id: NodeId, node: &Node, ops: &mut Vec<Op>) {
        ops.push(Op::Create(CreateNode {
            id,
            kind: node.kind,
            parent: node.parent,
            order: node.order.clone(),
            title: node.name.clone(),
            content: node.content.clone(),
            journal: node.journal,
        }));
        if node.collapsed {
            ops.push(Op::Fold(SetFold { node: id, collapsed: true }));
        }
        for (key, value) in &node.properties {
            ops.push(Op::Value(SetValue {
                node: id,
                key: key.clone(),
                value: Some(value.clone()),
            }));
        }
        for file in &node.files {
            ops.push(Op::File(SetFile {
                node: id,
                file: file.id,
                entry: Some(file.clone()),
            }));
        }
        for child in &node.children {
            if let Some(found) = graph.nodes.get(child).or_else(|| graph.tombstones.get(child)) {
                emit(graph, *child, found, ops);
            }
        }
    }
    let mut ops = Vec::new();
    for (id, node) in graph.nodes.iter().filter(|(_, node)| node.parent.is_none()) {
        emit(graph, *id, node, &mut ops);
    }
    // A Deletion's Root Is a Tombstone Its Parent No Longer Lists; Parents Come First, Deletes Deepest First.
    let depth = |mut id: NodeId| {
        let mut depth = 0_usize;
        while let Some(parent) = graph.node(id).or_else(|| graph.tombstone(id)).and_then(|node| node.parent) {
            depth += 1;
            id = parent;
            if depth > graph.nodes.len() + graph.tombstones.len() {
                break;
            }
        }
        depth
    };
    let mut roots: Vec<(usize, NodeId)> = graph
        .tombstones
        .iter()
        .filter(|(id, node)| {
            node.parent.is_none_or(|parent| {
                graph.node(parent).or_else(|| graph.tombstone(parent)).is_none_or(|parent| !parent.children.contains(id))
            })
        })
        .map(|(id, _)| (depth(*id), *id))
        .collect();
    roots.sort();
    for (_, id) in &roots {
        emit(graph, *id, &graph.tombstones[id], &mut ops);
    }
    for (_, id) in roots.iter().rev() {
        ops.push(Op::Delete(DeleteNode { node: *id }));
    }
    ops
}

/// The operations that undo `ops` applied to `before`, in the order to apply them.
pub fn invert(ops: &[Op], before: &Graph) -> Vec<Op> {
    // Later Operations May Change What Earlier Ones Wrote; Track the Fields They Leave Behind.
    let mut changed: HashMap<NodeId, Node> = HashMap::new();
    let mut inverse = Vec::with_capacity(ops.len());
    for op in ops {
        let node = changed.get(&op.node()).or_else(|| before.node(op.node())).or_else(|| before.tombstone(op.node())).cloned();
        let undo = match (op, node) {
            (Op::Create(op), _) => Op::Delete(DeleteNode { node: op.id }),
            (Op::Delete(op), _) => Op::Undelete(UndeleteNode { node: op.node }),
            (Op::Undelete(op), _) => Op::Delete(DeleteNode { node: op.node }),
            (Op::Place(op), Some(node)) => Op::Place(PlaceNode {
                node: op.node,
                parent: node.parent.unwrap_or(op.parent),
                order: node.order.clone(),
            }),
            (Op::Text(op), Some(node)) => Op::Text(SetText {
                node: op.node,
                text: node.content.clone(),
            }),
            (Op::Title(op), Some(node)) => Op::Title(SetTitle { node: op.node, title: node.name.clone() }),
            (Op::Fold(op), Some(node)) => Op::Fold(SetFold { node: op.node, collapsed: node.collapsed }),
            (Op::Value(op), Some(node)) => Op::Value(SetValue {
                node: op.node,
                key: op.key.clone(),
                value: node.properties.get(&op.key).cloned(),
            }),
            (Op::File(op), Some(node)) => Op::File(SetFile {
                node: op.node,
                file: op.file,
                entry: node.file(op.file).cloned(),
            }),
            // A Field Change on a Node That Does Not Exist Changes Nothing, So Nothing Undoes It.
            (_, None) => continue,
        };
        inverse.push(undo);
        let mut node = changed.get(&op.node()).or_else(|| before.node(op.node())).cloned().unwrap_or_default();
        match op {
            Op::Place(op) => {
                node.parent = Some(op.parent);
                node.order.clone_from(&op.order);
            }
            Op::Text(op) => node.content.clone_from(&op.text),
            Op::Title(op) => node.name.clone_from(&op.title),
            Op::Fold(op) => node.collapsed = op.collapsed,
            Op::Value(op) => match &op.value {
                Some(value) => drop(node.properties.insert(op.key.clone(), value.clone())),
                None => drop(node.properties.remove(&op.key)),
            },
            Op::File(op) => match &op.entry {
                Some(entry) => node.put_file(File { id: op.file, ..entry.clone() }),
                None => node.remove_file(op.file),
            },
            _ => {}
        }
        changed.insert(op.node(), node);
    }
    inverse.reverse();
    inverse
}

/* === Private Functions === */

fn wrap(edit: Edit) -> Edit {
    edit
}

fn project(edit: &Edit) -> Option<&Edit> {
    Some(edit)
}

/// The operations that create `blocks`, listed parents first, with their folds and properties.
fn create_blocks(blocks: &[ImportedBlock], ops: &mut Vec<Op>) {
    for block in blocks {
        ops.push(Op::Create(CreateNode {
            id: block.id,
            kind: Kind::Block,
            parent: Some(block.parent),
            order: block.order.clone(),
            title: String::new(),
            content: block.content.clone(),
            journal: None,
        }));
        if block.collapsed {
            ops.push(Op::Fold(SetFold { node: block.id, collapsed: true }));
        }
        ops.extend(block.properties.iter().map(|entry| {
            Op::Value(SetValue {
                node: block.id,
                key: entry.key.clone(),
                value: Some(entry.value.clone()),
            })
        }));
    }
}

fn check_order(node: NodeId, key: &str) -> Result<(), Error> {
    if order::is_valid(key) { Ok(()) } else { Err(Error::InvalidOrder { node, key: key.to_owned() }) }
}

/// A tombstoned node and the nodes deleted with it.
fn tombstoned_subtree(graph: &Graph, id: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack = vec![id];
    while let Some(next) = stack.pop() {
        if let Some(node) = graph.tombstone(next) {
            out.push(next);
            stack.extend(node.children.iter().copied());
        }
    }
    out
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_rebuilds_the_graph_with_its_tombstones() {
        let mut graph = crate::fixture::generate(crate::fixture::Shape::SMALL).graph;
        let blocks: Vec<NodeId> = graph
            .nodes
            .iter()
            .filter(|(_, node)| node.kind == Kind::Block && !node.children.is_empty())
            .map(|(id, _)| *id)
            .take(2)
            .collect();
        let inner = graph.nodes[&blocks[0]].children[0];
        Op::Delete(DeleteNode { node: inner }).apply(&mut graph);
        Op::Delete(DeleteNode { node: blocks[0] }).apply(&mut graph);
        Op::Fold(SetFold { node: blocks[1], collapsed: true }).apply(&mut graph);
        let mut copy = Graph::default();
        for op in snapshot(&graph) {
            op.apply(&mut copy);
        }
        assert_eq!(copy, graph);
    }

    #[test]
    fn arranging_pages_creates_links_and_undoes() {
        let mut graph = Graph::default();
        let page = |id: u128, title: &str| CreatePage {
            page: NodeId(id),
            title: title.to_owned(),
            journal: None,
            block: NodeId(id + 100),
        };
        let arrange = ArrangePages {
            create: vec![page(1, "Projects"), page(2, "Acme")],
            parents: vec![PageParent { page: NodeId(2), parent: Some(NodeId(1)) }],
            titles: vec![],
        };
        let before = graph.clone();
        let undo = commit(&mut graph, arrange);
        assert_eq!(graph.page_parent(NodeId(2)), Some(NodeId(1)));
        assert_eq!(graph.page_children(NodeId(1)), vec![NodeId(2)]);
        commit(&mut graph, undo);
        assert_eq!(graph.nodes, before.nodes);
    }

    #[test]
    fn arranging_pages_refuses_cycles_journals_and_duplicates() {
        let mut graph = Graph::default();
        let page = |id: u128, title: &str| CreatePage {
            page: NodeId(id),
            title: title.to_owned(),
            journal: None,
            block: NodeId(id + 100),
        };
        commit(
            &mut graph,
            ArrangePages {
                create: vec![page(1, "A"), page(2, "B")],
                parents: vec![PageParent { page: NodeId(2), parent: Some(NodeId(1)) }],
                titles: vec![],
            },
        );
        let cycle = Edit::from(ArrangePages {
            create: vec![],
            parents: vec![PageParent { page: NodeId(1), parent: Some(NodeId(2)) }],
            titles: vec![],
        });
        assert!(matches!(cycle.check(&graph), Err(Error::PageCycle { .. })));
        let itself = Edit::from(ArrangePages {
            create: vec![],
            parents: vec![PageParent { page: NodeId(1), parent: Some(NodeId(1)) }],
            titles: vec![],
        });
        assert!(matches!(itself.check(&graph), Err(Error::PageCycle { .. })));
        let twice = Edit::from(ArrangePages {
            create: vec![page(3, "C"), page(4, "c")],
            parents: vec![],
            titles: vec![],
        });
        assert!(matches!(twice.check(&graph), Err(Error::TitleTaken(_))));
        commit(
            &mut graph,
            CreatePage {
                page: NodeId(5),
                title: "Dec 16th, 2026".into(),
                journal: Some(20_261_216),
                block: NodeId(6),
            },
        );
        let journal = Edit::from(ArrangePages {
            create: vec![],
            parents: vec![PageParent { page: NodeId(5), parent: Some(NodeId(1)) }],
            titles: vec![],
        });
        assert!(matches!(journal.check(&graph), Err(Error::NotNamespaced(_))));
        // Moving B Back to the Top Is Allowed, and Then A Can Go Under B.
        commit(
            &mut graph,
            ArrangePages {
                create: vec![],
                parents: vec![PageParent { page: NodeId(2), parent: None }],
                titles: vec![],
            },
        );
        commit(
            &mut graph,
            ArrangePages {
                create: vec![],
                parents: vec![PageParent { page: NodeId(1), parent: Some(NodeId(2)) }],
                titles: vec![],
            },
        );
        assert_eq!(graph.page_ancestors(NodeId(1)), vec![NodeId(2)]);
    }

    /// Checks and applies an edit and returns the edit that undoes it.
    fn commit(graph: &mut Graph, edit: impl Into<Edit>) -> Edit {
        let edit = edit.into();
        edit.check(graph).unwrap();
        let undo = edit.inverse(graph);
        edit.apply(graph);
        undo
    }

    fn after(graph: &Graph, parent: NodeId) -> String {
        graph.order_at(parent, graph.node(parent).unwrap().children.len(), None)
    }

    fn page() -> Graph {
        let mut graph = Graph::default();
        commit(
            &mut graph,
            CreatePage {
                page: NodeId(1),
                title: "Inbox".into(),
                journal: None,
                block: NodeId(2),
            },
        );
        let order = after(&graph, NodeId(1));
        commit(
            &mut graph,
            InsertBlock {
                block: NodeId(3),
                parent: NodeId(1),
                order,
                content: "second".into(),
            },
        );
        graph
    }

    #[test]
    fn indent_then_undo_restores_the_outline() {
        let mut graph = page();
        let before = graph.clone();

        let order = graph.order_at(NodeId(2), 0, None);
        let undo = commit(
            &mut graph,
            MoveBlock {
                block: NodeId(3),
                parent: NodeId(2),
                order,
            },
        );
        assert_eq!(graph.visible(NodeId(1)), vec![(NodeId(2), 0), (NodeId(3), 1)]);

        let redo = commit(&mut graph, undo);
        assert_eq!(graph, before);
        commit(&mut graph, redo);
        assert_eq!(graph.visible(NodeId(1)), vec![(NodeId(2), 0), (NodeId(3), 1)]);
    }

    #[test]
    fn files_attach_detach_and_ride_along_with_their_block() {
        let mut graph = page();
        let file = File {
            id: FileId(7),
            hash: "ab".repeat(32),
            name: "diagram.png".into(),
            mime: "image/png".into(),
            size: 42,
        };
        let before = graph.clone();
        let undo = commit(&mut graph, AttachFile { node: NodeId(3), file: file.clone() });
        assert_eq!(graph.node(NodeId(3)).unwrap().file(FileId(7)), Some(&file));
        assert_eq!(graph.file_owner(FileId(7)), Some(NodeId(3)));
        let again = AttachFile { node: NodeId(2), file: file.clone() };
        assert_eq!(Edit::from(again).check(&graph), Err(Error::FileTaken(FileId(7))), "a file has one owner");
        let bad = AttachFile {
            node: NodeId(2),
            file: File {
                id: FileId(8),
                hash: "nope".into(),
                ..file.clone()
            },
        };
        assert!(matches!(Edit::from(bad).check(&graph), Err(Error::InvalidHash(_))));

        let attached = graph.clone();
        commit(&mut graph, DeleteBlock { block: NodeId(3) });
        assert_eq!(graph.file_owner(FileId(7)), None, "a deleted block's files are gone with it");
        assert_eq!(graph.tombstone(NodeId(3)).unwrap().files, vec![file.clone()]);
        let detach = DetachFile { node: NodeId(3), file: FileId(7) };
        assert_eq!(Edit::from(detach.clone()).check(&graph), Err(Error::UnknownNode(NodeId(3))));
        graph = attached;

        let reattach = commit(&mut graph, detach);
        assert!(graph.node(NodeId(3)).unwrap().files.is_empty());
        commit(&mut graph, reattach);
        assert_eq!(graph.node(NodeId(3)).unwrap().file(FileId(7)), Some(&file), "undoing a detach brings the row back");
        commit(&mut graph, undo);
        assert_eq!(graph, before);
    }

    #[test]
    fn dropped_files_become_child_file_blocks_in_one_step() {
        let mut graph = page();
        let file = |id: u128, name: &str| File {
            id: FileId(id),
            hash: format!("{:064x}", id),
            name: name.into(),
            mime: "image/png".into(),
            size: 42,
        };
        let before = graph.clone();
        let edit = crate::file_block::insert(&graph, NodeId(3), vec![file(7, "a.png"), file(8, "b.png")]).unwrap();
        let blocks: Vec<NodeId> = edit.blocks.iter().map(|new| new.block).collect();
        let undo = commit(&mut graph, edit);
        assert_eq!(graph.node(NodeId(3)).unwrap().children, blocks, "the files come in order, under the block");
        let first = graph.node(blocks[0]).unwrap();
        assert_eq!(crate::file_block::file_of(first), Some(&file(7, "a.png")));
        assert_eq!(graph.file_owner(FileId(8)), Some(blocks[1]));
        let taken = crate::file_block::insert(&graph, NodeId(3), vec![file(7, "a.png")]).unwrap();
        assert_eq!(Edit::from(taken).check(&graph), Err(Error::FileTaken(FileId(7))));
        commit(&mut graph, undo);
        assert_eq!(graph.nodes, before.nodes, "one undo takes all the files back");
        assert!(blocks.iter().all(|block| graph.tombstone(*block).is_some()));
    }

    #[test]
    fn delete_leaves_tombstones_and_undo_brings_the_subtree_back() {
        let mut graph = page();
        let order = graph.order_at(NodeId(2), 0, None);
        commit(
            &mut graph,
            MoveBlock {
                block: NodeId(3),
                parent: NodeId(2),
                order,
            },
        );
        let before = graph.clone();

        let undo = commit(&mut graph, DeleteBlock { block: NodeId(2) });
        assert!(graph.node(NodeId(3)).is_none());
        assert!(graph.tombstone(NodeId(3)).is_some());
        assert!(graph.node(NodeId(1)).unwrap().children.is_empty());
        assert_eq!(graph.require_free(NodeId(3)), Err(Error::NodeTaken(NodeId(3))));

        commit(&mut graph, undo);
        assert_eq!(graph, before);
    }

    #[test]
    fn deleting_a_page_tombstones_its_outline_and_undo_restores_it() {
        let mut graph = page();
        let before = graph.clone();
        assert_eq!(Edit::from(DeletePage { page: NodeId(2) }).check(&graph), Err(Error::NotAPage(NodeId(2))));

        let undo = commit(&mut graph, DeletePage { page: NodeId(1) });
        assert!(graph.node(NodeId(1)).is_none() && graph.node(NodeId(3)).is_none());
        assert!(graph.tombstone(NodeId(1)).is_some() && graph.tombstone(NodeId(3)).is_some());
        assert!(graph.pages().is_empty() && graph.find_page("Inbox").is_none());
        assert_eq!(Edit::from(DeletePage { page: NodeId(1) }).check(&graph), Err(Error::UnknownNode(NodeId(1))));

        commit(&mut graph, undo);
        assert_eq!(graph, before);
    }

    #[test]
    fn moves_refuse_cycles_and_reorder_by_key() {
        let mut graph = page();
        let order = graph.order_at(NodeId(2), 0, None);
        commit(
            &mut graph,
            MoveBlock {
                block: NodeId(3),
                parent: NodeId(2),
                order,
            },
        );
        let order = graph.order_at(NodeId(3), 0, None);
        assert_eq!(
            Edit::from(MoveBlock {
                block: NodeId(2),
                parent: NodeId(3),
                order
            })
            .check(&graph),
            Err(Error::Cycle { block: NodeId(2), parent: NodeId(3) })
        );

        let order = graph.order_at(NodeId(1), 0, None);
        commit(
            &mut graph,
            MoveBlock {
                block: NodeId(3),
                parent: NodeId(1),
                order,
            },
        );
        assert_eq!(graph.node(NodeId(1)).unwrap().children, vec![NodeId(3), NodeId(2)]);
    }

    #[test]
    fn an_undo_patch_reverts_only_the_fields_the_edit_changed() {
        let mut graph = page();
        let undo = commit(
            &mut graph,
            EditBlock {
                block: NodeId(3),
                content: "changed".into(),
            },
        );
        assert_eq!(
            undo,
            Edit::Patch(Patch {
                ops: vec![Op::Text(SetText { node: NodeId(3), text: "second".into() })]
            })
        );
        let undo = commit(
            &mut graph,
            CreatePage {
                page: NodeId(7),
                title: "Rust".into(),
                journal: None,
                block: NodeId(8),
            },
        );
        assert_eq!(undo.ops(), vec![Op::Delete(DeleteNode { node: NodeId(8) }), Op::Delete(DeleteNode { node: NodeId(7) })]);
    }

    #[test]
    fn page_titles_are_unique_and_keys_are_checked() {
        let graph = page();
        let duplicate = CreatePage {
            page: NodeId(9),
            title: "inbox".into(),
            journal: None,
            block: NodeId(10),
        };
        assert_eq!(Edit::from(duplicate).check(&graph), Err(Error::TitleTaken("inbox".into())));
        let unordered = InsertBlock {
            block: NodeId(9),
            parent: NodeId(1),
            order: "a0".into(),
            content: String::new(),
        };
        assert!(matches!(Edit::from(unordered).check(&graph), Err(Error::InvalidOrder { .. })));
    }

    #[test]
    fn an_import_creates_a_page_with_its_outline_and_undoes_in_one_step() {
        let mut graph = page();
        let before = graph.clone();
        let first = order::between(None, None);
        let keys = [first.clone(), order::between(Some(&first), None)];
        let block = |id: u128, parent: u128, order: &str, content: &str| ImportedBlock {
            id: NodeId(id),
            parent: NodeId(parent),
            order: order.to_owned(),
            content: content.to_owned(),
            collapsed: id == 11,
            properties: vec![Entry {
                key: "source".into(),
                value: Property {
                    kind: crate::graph::PropertyKind::Text,
                    value: "logseq".into(),
                },
            }],
        };
        let import = ImportPage {
            page: NodeId(10),
            create: Some(NewPage { title: "Imported".into(), journal: None }),
            properties: Vec::new(),
            blocks: vec![block(11, 10, &keys[0], "parent"), block(12, 11, &keys[0], "child"), block(13, 10, &keys[1], "sibling")],
        };
        let undo = commit(&mut graph, import.clone());
        assert_eq!(graph.visible(NodeId(10)), vec![(NodeId(11), 0), (NodeId(13), 0)], "the folded block hides its child");
        assert_eq!(graph.node(NodeId(12)).unwrap().properties["source"].value, "logseq");
        commit(&mut graph, undo);
        assert_eq!(graph.nodes.len(), before.nodes.len(), "undo removes the whole page");
        assert!(graph.find_page("Imported").is_none());

        let mut orphan = import;
        orphan.blocks[1].parent = NodeId(99);
        assert_eq!(Edit::from(orphan).check(&page()), Err(Error::UnknownNode(NodeId(99))));
    }
}
