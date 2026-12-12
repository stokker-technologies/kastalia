/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Every change to the graph is one of these Harmos transactions. Each captures the nodes it touches,
// so its inverse is a `Restore` of their previous values and Harmos can undo and redo any edit.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use harmos_runtime::state::{CatalogCodec, Invertible, StateCatalog, Transaction, TransactionEntry};
use serde::{Deserialize, Serialize};

// Local Imports
use crate::error::Error;
use crate::graph::{Graph, Node, NodeId, Property};

/* === Constants === */

/* === Macros === */

/// Declares the `Edit` sum type over every edit, with its conversions and dispatch.
macro_rules! edits {
    ($($variant:ident),* $(,)?) => {
        /// Any edit to the graph, as Harmos records it. Harmos pairs a transaction with an inverse that
        /// names it back, so the whole sum is one cataloged transaction whose inverse is a `Restore` edit.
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

            /// The nodes this edit changes when applied to `graph`.
            pub fn touched(&self, graph: &Graph) -> Vec<NodeId> {
                match self {
                    $(Self::$variant(value) => value.touched(graph),)*
                }
            }
        }

        impl Transaction<Graph> for Edit {
            type Error = Error;

            fn check(&self, graph: &Graph) -> Result<(), Error> {
                match self {
                    $(Self::$variant(value) => value.check(graph),)*
                }
            }

            fn apply(&self, graph: &mut Graph) {
                match self {
                    $(Self::$variant(value) => value.apply(graph),)*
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
    DeleteBlock,
    SetCollapsed,
    SetProperty,
    Restore,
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

/// Inserts a block under `parent` at `index` among its children.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct InsertBlock {
    pub block: NodeId,
    pub parent: NodeId,
    pub index: u32,
    pub content: String,
}

/// Replaces a block's text.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct EditBlock {
    pub block: NodeId,
    pub content: String,
}

/// Moves a block with its children to `index` under `parent`; indent, outdent and reorder are moves.
/// The index counts the new parent's children with the block already removed.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct MoveBlock {
    pub block: NodeId,
    pub parent: NodeId,
    pub index: u32,
}

/// Deletes a block and everything beneath it.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct DeleteBlock {
    pub block: NodeId,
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

/// Puts nodes back to captured values; absent values delete the node. The inverse of every edit.
#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Restore {
    pub nodes: Vec<Slot>,
}

#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Slot {
    pub id: NodeId,
    pub node: Option<Node>,
}

/* === Enums === */

/* === Traits === */

/// The nodes an edit changes, so its inverse can restore them.
trait Touches {
    fn touched(&self, before: &Graph) -> Vec<NodeId>;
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
}

impl Invertible<Graph> for Edit {
    type Inverse = Self;

    fn inverse(&self, before: &Graph) -> Self {
        Self::Restore(Restore::capture(before, self.touched(before)))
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

impl Restore {
    pub fn capture(graph: &Graph, ids: impl IntoIterator<Item = NodeId>) -> Self {
        let mut nodes: Vec<Slot> = Vec::new();
        for id in ids {
            if !nodes.iter().any(|slot| slot.id == id) {
                nodes.push(Slot { id, node: graph.nodes.get(&id).cloned() });
            }
        }
        Self { nodes }
    }
}

impl Transaction<Graph> for CreatePage {
    type Error = Error;

    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require_free(self.page)?;
        graph.require_free(self.block)?;
        if self.page == self.block {
            return Err(Error::NodeTaken(self.block));
        }
        if self.title.trim().is_empty() {
            return Err(Error::EmptyTitle);
        }
        match graph.find_page(&self.title) {
            Some(_) => Err(Error::TitleTaken(self.title.clone())),
            None => Ok(()),
        }
    }

    fn apply(&self, graph: &mut Graph) {
        let page = Node {
            children: vec![self.block],
            ..Node::page(self.title.trim(), self.journal)
        };
        graph.nodes.insert(self.page, page);
        graph.nodes.insert(self.block, Node::block(self.page, ""));
    }
}

impl Touches for CreatePage {
    fn touched(&self, _: &Graph) -> Vec<NodeId> {
        vec![self.page, self.block]
    }
}

impl Transaction<Graph> for InsertBlock {
    type Error = Error;

    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require_free(self.block)?;
        let parent = graph.require(self.parent)?;
        check_index(self.parent, self.index, parent.children.len())
    }

    fn apply(&self, graph: &mut Graph) {
        graph.nodes.insert(self.block, Node::block(self.parent, self.content.clone()));
        if let Some(parent) = graph.nodes.get_mut(&self.parent) {
            parent.children.insert(self.index as usize, self.block);
        }
    }
}

impl Touches for InsertBlock {
    fn touched(&self, _: &Graph) -> Vec<NodeId> {
        vec![self.block, self.parent]
    }
}

impl Transaction<Graph> for EditBlock {
    type Error = Error;

    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require_block(self.block).map(|_| ())
    }

    fn apply(&self, graph: &mut Graph) {
        if let Some(block) = graph.nodes.get_mut(&self.block) {
            block.content.clone_from(&self.content);
        }
    }
}

impl Touches for EditBlock {
    fn touched(&self, _: &Graph) -> Vec<NodeId> {
        vec![self.block]
    }
}

impl Transaction<Graph> for MoveBlock {
    type Error = Error;

    fn check(&self, graph: &Graph) -> Result<(), Error> {
        let block = graph.require_block(self.block)?;
        let parent = graph.require(self.parent)?;
        if graph.is_within(self.parent, self.block) {
            return Err(Error::Cycle { block: self.block, parent: self.parent });
        }
        let len = parent.children.len() - usize::from(block.parent == Some(self.parent));
        check_index(self.parent, self.index, len)
    }

    fn apply(&self, graph: &mut Graph) {
        detach(graph, self.block);
        if let Some(block) = graph.nodes.get_mut(&self.block) {
            block.parent = Some(self.parent);
        }
        if let Some(parent) = graph.nodes.get_mut(&self.parent) {
            parent.children.insert(self.index as usize, self.block);
        }
    }
}

impl Touches for MoveBlock {
    fn touched(&self, graph: &Graph) -> Vec<NodeId> {
        let old = graph.node(self.block).and_then(|block| block.parent);
        [Some(self.block), old, Some(self.parent)].into_iter().flatten().collect()
    }
}

impl Transaction<Graph> for DeleteBlock {
    type Error = Error;

    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require_block(self.block).map(|_| ())
    }

    fn apply(&self, graph: &mut Graph) {
        detach(graph, self.block);
        for id in graph.subtree(self.block) {
            graph.nodes.remove(&id);
        }
    }
}

impl Touches for DeleteBlock {
    fn touched(&self, graph: &Graph) -> Vec<NodeId> {
        let mut ids = graph.subtree(self.block);
        ids.extend(graph.node(self.block).and_then(|block| block.parent));
        ids
    }
}

impl Transaction<Graph> for SetCollapsed {
    type Error = Error;

    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require_block(self.block).map(|_| ())
    }

    fn apply(&self, graph: &mut Graph) {
        if let Some(block) = graph.nodes.get_mut(&self.block) {
            block.collapsed = self.collapsed;
        }
    }
}

impl Touches for SetCollapsed {
    fn touched(&self, _: &Graph) -> Vec<NodeId> {
        vec![self.block]
    }
}

impl Transaction<Graph> for SetProperty {
    type Error = Error;

    fn check(&self, graph: &Graph) -> Result<(), Error> {
        graph.require(self.node).map(|_| ())
    }

    fn apply(&self, graph: &mut Graph) {
        if let Some(node) = graph.nodes.get_mut(&self.node) {
            match &self.value {
                Some(value) => node.properties.insert(self.key.clone(), value.clone()),
                None => node.properties.remove(&self.key),
            };
        }
    }
}

impl Touches for SetProperty {
    fn touched(&self, _: &Graph) -> Vec<NodeId> {
        vec![self.node]
    }
}

impl Transaction<Graph> for Restore {
    type Error = Error;

    fn check(&self, _: &Graph) -> Result<(), Error> {
        Ok(())
    }

    fn apply(&self, graph: &mut Graph) {
        for slot in &self.nodes {
            match &slot.node {
                Some(node) => graph.nodes.insert(slot.id, node.clone()),
                None => graph.nodes.remove(&slot.id),
            };
        }
    }
}

impl Touches for Restore {
    fn touched(&self, _: &Graph) -> Vec<NodeId> {
        self.nodes.iter().map(|slot| slot.id).collect()
    }
}

/* === Public Functions === */

/// The Harmos state catalog: one reversible transaction carrying any edit.
pub fn catalog() -> StateCatalog<Graph, Edit> {
    StateCatalog::new().transaction(Edit::ENTRY, wrap, project)
}

/* === Private Functions === */

fn wrap(edit: Edit) -> Edit {
    edit
}

fn project(edit: &Edit) -> Option<&Edit> {
    Some(edit)
}

fn check_index(parent: NodeId, index: u32, len: usize) -> Result<(), Error> {
    if index as usize <= len { Ok(()) } else { Err(Error::InvalidIndex { parent, index, len }) }
}

fn detach(graph: &mut Graph, id: NodeId) {
    let parent = graph.nodes.get(&id).and_then(|node| node.parent);
    if let Some(parent) = parent.and_then(|parent| graph.nodes.get_mut(&parent)) {
        parent.children.retain(|child| *child != id);
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(graph: &mut Graph, edit: impl Into<Edit>) -> Restore {
        let edit = edit.into();
        edit.check(graph).unwrap();
        let undo = Restore::capture(graph, edit.touched(graph));
        edit.apply(graph);
        undo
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
        commit(
            &mut graph,
            InsertBlock {
                block: NodeId(3),
                parent: NodeId(1),
                index: 1,
                content: "second".into(),
            },
        );
        graph
    }

    #[test]
    fn indent_then_undo_restores_the_outline() {
        let mut graph = page();
        let before = graph.clone();

        let undo = commit(
            &mut graph,
            MoveBlock {
                block: NodeId(3),
                parent: NodeId(2),
                index: 0,
            },
        );
        assert_eq!(graph.visible(NodeId(1)), vec![(NodeId(2), 0), (NodeId(3), 1)]);

        commit(&mut graph, undo);
        assert_eq!(graph, before);
    }

    #[test]
    fn delete_removes_the_subtree_and_undo_brings_it_back() {
        let mut graph = page();
        commit(
            &mut graph,
            MoveBlock {
                block: NodeId(3),
                parent: NodeId(2),
                index: 0,
            },
        );
        let before = graph.clone();

        let undo = commit(&mut graph, DeleteBlock { block: NodeId(2) });
        assert!(graph.node(NodeId(3)).is_none());
        assert!(graph.node(NodeId(1)).unwrap().children.is_empty());

        commit(&mut graph, undo);
        assert_eq!(graph, before);
    }

    #[test]
    fn moves_refuse_cycles_and_reorders_within_a_parent() {
        let mut graph = page();
        commit(
            &mut graph,
            MoveBlock {
                block: NodeId(3),
                parent: NodeId(2),
                index: 0,
            },
        );
        assert_eq!(
            Edit::from(MoveBlock {
                block: NodeId(2),
                parent: NodeId(3),
                index: 0
            })
            .check(&graph),
            Err(Error::Cycle { block: NodeId(2), parent: NodeId(3) })
        );

        commit(
            &mut graph,
            MoveBlock {
                block: NodeId(3),
                parent: NodeId(1),
                index: 0,
            },
        );
        assert_eq!(graph.node(NodeId(1)).unwrap().children, vec![NodeId(3), NodeId(2)]);
    }

    #[test]
    fn page_titles_are_unique() {
        let graph = page();
        let duplicate = CreatePage {
            page: NodeId(9),
            title: "inbox".into(),
            journal: None,
            block: NodeId(10),
        };
        assert_eq!(Edit::from(duplicate).check(&graph), Err(Error::TitleTaken("inbox".into())));
    }
}
