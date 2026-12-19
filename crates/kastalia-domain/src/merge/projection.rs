/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Materialize a read-only merge result from the winning rows, including recovery and waiting state.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet};

// Third Party Imports

// Local Imports
use super::{Field, Merge, Tree};
use crate::{File, Graph, Index, Kind, Node, NodeId, Op, Stamp};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A proposed state for comparison or publication through a workspace edit.
/// Hidden and waiting blocks retain their effective parent and fractional key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Projection {
    pub graph: Graph,
    pub waiting: BTreeMap<NodeId, Node>,
    pub deleted_with: BTreeMap<NodeId, NodeId>,
    pub stamps: BTreeMap<NodeId, Stamp>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Projection {
    /// Index live nodes in descending id order so the lowest id wins an ambiguous title.
    pub fn index(&self) -> Index {
        let mut index = Index::default();
        index.index(&self.graph, self.graph.nodes.keys().rev().copied());
        index
    }

    pub fn journal(&self, day: u32) -> Option<NodeId> {
        self.graph.nodes.iter().find_map(|(&id, node)| (node.journal == Some(day)).then_some(id))
    }
}

impl Merge {
    /// Materialization is optional. Merging and saving a batch only require the delta.
    pub fn projection(&self) -> Projection {
        let mut nodes = BTreeMap::new();
        let mut stamps = BTreeMap::new();
        let mut deleted = BTreeSet::new();
        for (field, &version) in self.ledger() {
            let op = &self.registers.ops[&version];
            let id = op.node();
            let ms = version.hlc.physical_ms();
            // Birth rows sort first. Owner rows can exist before their node does.
            if let Field::Birth(_) = field {
                let birth = self.registers.birth(id).unwrap();
                let node = match birth.kind {
                    Kind::Page => Node::page(&birth.title, birth.journal),
                    Kind::Block => Node {
                        content: birth.content.clone(),
                        ..Node::default()
                    },
                };
                nodes.insert(id, node);
                stamps.insert(id, Stamp { created_at: ms, updated_at: ms });
                continue;
            }
            if let Field::Owner(_) = field {
                continue;
            }
            let node = nodes.get_mut(&id).unwrap();
            let stamp = stamps.get_mut(&id).unwrap();
            stamp.updated_at = stamp.updated_at.max(ms);
            match (field, op) {
                (Field::Place(_), _) => {
                    let edge = &self.history(Tree::Outline)[&version];
                    node.parent = edge.parent;
                    node.order.clone_from(&edge.order);
                }
                (_, Op::Text(write)) => node.content.clone_from(&write.text),
                (_, Op::Title(write)) => node.name.clone_from(&write.title),
                (_, Op::Fold(write)) => node.collapsed = write.collapsed,
                (_, Op::Delete(_)) => {
                    deleted.insert(id);
                }
                (Field::Value(_, key, member), Op::Value(write)) => {
                    if let Some(value) = &write.value {
                        let name = if member.is_empty() { key.clone() } else { format!("{key}/{member}") };
                        node.properties.insert(name, value.clone());
                    }
                }
                (_, Op::File(write)) => {
                    if let Some(file) = &write.entry {
                        node.put_file(File { id: write.file, ..file.clone() });
                    }
                }
                _ => {}
            }
        }
        materialize(nodes, deleted, stamps)
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn materialize(mut nodes: BTreeMap<NodeId, Node>, deleted: BTreeSet<NodeId>, mut stamps: BTreeMap<NodeId, Stamp>) -> Projection {
    let mut children = BTreeMap::<NodeId, Vec<NodeId>>::new();
    let mut stack = Vec::new();
    for (&id, node) in &nodes {
        if let Some(parent) = node.parent {
            children.entry(parent).or_default().push(id);
        } else {
            stack.push((id, (node.kind == Kind::Page).then_some(id), None));
        }
    }
    for siblings in children.values_mut() {
        siblings.sort_by(|a, b| nodes[a].order.cmp(&nodes[b].order).then(a.cmp(b)));
    }

    let mut live = BTreeMap::new();
    let mut tombstones = BTreeMap::new();
    let mut waiting = BTreeMap::new();
    let mut deleted_with = BTreeMap::new();
    while let Some((id, page, ancestor)) = stack.pop() {
        let mut node = nodes.remove(&id).unwrap();
        let hidden = if deleted.contains(&id) { Some(id) } else { ancestor };
        for child in children.remove(&id).unwrap_or_default() {
            stack.push((child, page, hidden));
            if !deleted.contains(&child) {
                node.children.push(child);
            }
        }
        if let Some(page) = page {
            let updated = stamps[&page].updated_at.max(stamps[&id].updated_at);
            stamps.get_mut(&page).unwrap().updated_at = updated;
        }
        if let Some(root) = hidden {
            deleted_with.insert(id, root);
            tombstones.insert(id, node);
        } else if page.is_some() {
            live.insert(id, node);
        } else {
            waiting.insert(id, node);
        }
    }
    Projection {
        graph: Graph { nodes: live, tombstones },
        waiting,
        deleted_with,
        stamps,
    }
}

/* === Tests === */
