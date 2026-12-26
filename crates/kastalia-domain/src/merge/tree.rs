/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Ordered structural history and the bounded undo suffix for one tree.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet, VecDeque};

// Third Party Imports

// Local Imports
use super::{Field, Registers, Version};
use crate::namespace::PARENT;
use crate::{Kind, NodeId, Op, PropertyKind, order};

/* === Constants === */

pub const WINDOW: usize = 4096;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A namespace clear has no parent. Only outline edges have an order key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Movement {
    pub node: NodeId,
    pub parent: Option<NodeId>,
    pub order: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Replay {
    /// Invalidate checkpoints from this version, including the version itself.
    pub from: Option<Version>,
    pub rebuilt: bool,
    pub visited: usize,
}

#[derive(Default)]
pub(super) struct History {
    pub rows: BTreeMap<Version, Movement>,
    first: BTreeMap<NodeId, Version>,
    pub edges: BTreeMap<NodeId, Version>,
    window: VecDeque<Inverse>,
    through: Option<Version>,
}

struct Inverse {
    version: Version,
    // None records a skipped move. The previous version names the entire old edge, including its key.
    applied: Option<(NodeId, Option<Version>)>,
}

/* === Enums === */

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tree {
    Outline,
    Namespace,
}

/* === Traits === */

/* === Implementations === */

impl Tree {
    pub(super) fn field(self, node: NodeId) -> Field {
        match self {
            Self::Outline => Field::Place(node),
            Self::Namespace => Field::Value(node, PARENT.into(), String::new()),
        }
    }
}

impl Movement {
    pub(super) fn of(op: &Op) -> Option<(Tree, Self)> {
        match op {
            Op::Create(birth) if birth.kind == Kind::Block => Some((
                Tree::Outline,
                Self {
                    node: birth.id,
                    parent: birth.parent,
                    order: birth.order.clone(),
                },
            )),
            Op::Place(place) => Some((
                Tree::Outline,
                Self {
                    node: place.node,
                    parent: Some(place.parent),
                    order: place.order.clone(),
                },
            )),
            Op::Value(write) if super::property_parts(write) == (PARENT, "") => {
                let parent = match &write.value {
                    None => None,
                    Some(value) if value.kind == PropertyKind::Node => Some(NodeId::parse(&value.value)?),
                    _ => return None,
                };
                Some((
                    Tree::Namespace,
                    Self {
                        node: write.node,
                        parent,
                        order: String::new(),
                    },
                ))
            }
            _ => None,
        }
    }

    fn fits(&self, tree: Tree, registers: &Registers) -> bool {
        let named = |id| registers.birth(id).is_some_and(|node| node.kind == Kind::Page && node.journal.is_none());
        match tree {
            Tree::Outline => {
                registers.birth(self.node).is_some_and(|node| node.kind == Kind::Block)
                    && self.parent.is_some_and(|id| registers.birth(id).is_some())
                    && order::is_valid(&self.order)
            }
            Tree::Namespace => named(self.node) && self.parent.is_none_or(named),
        }
    }
}

impl History {
    pub fn insert(&mut self, version: Version, movement: Movement) {
        for id in Some(movement.node).into_iter().chain(movement.parent) {
            let first = self.first.entry(id).or_insert(version);
            *first = (*first).min(version);
        }
        self.rows.insert(version, movement);
    }

    pub fn affected(&self, id: NodeId) -> Option<Version> {
        self.first.get(&id).copied()
    }

    pub fn window_len(&self) -> usize {
        self.window.len()
    }

    // A restored ledger already has the effective edges. A late insertion before the first
    // warm inverse rebuilds from the common baseline, just as after an eviction.
    pub fn resume(&mut self) {
        self.through = self.rows.keys().next_back().copied();
    }

    pub fn warm(&mut self, entries: Vec<(Version, Option<Option<Version>>)>) {
        if let Some((first, _)) = entries.first() {
            self.through = self.rows.range(..*first).next_back().map(|(v, _)| *v);
        }
        for (version, previous) in entries {
            self.window.push_back(Inverse {
                version,
                applied: previous.map(|old| (self.rows[&version].node, old)),
            });
        }
    }

    pub fn replay(&mut self, tree: Tree, registers: &Registers, replay: &mut Replay, inverses: &mut super::Inverses) -> BTreeSet<NodeId> {
        let mut touched = BTreeSet::new();
        let Some(mut from) = replay.from else { return touched };
        if self.through.is_some_and(|last| from <= last) {
            replay.rebuilt = true;
            touched.extend(self.edges.keys().copied());
            self.edges.clear();
            self.window.clear();
            self.through = None;
            if let Some(first) = self.rows.keys().next() {
                from = *first;
            }
        } else {
            while self.window.back().is_some_and(|entry| entry.version >= from) {
                let inverse = self.window.pop_back().unwrap();
                if let Some((node, previous)) = inverse.applied {
                    touched.insert(node);
                    if let Some(old) = previous {
                        self.edges.insert(node, old);
                    } else {
                        self.edges.remove(&node);
                    }
                }
            }
        }

        for (&version, movement) in self.rows.range(from..) {
            replay.visited += 1;
            let applied = if movement.fits(tree, registers) && !self.cycle(movement) {
                touched.insert(movement.node);
                Some((movement.node, self.edges.insert(movement.node, version)))
            } else {
                None
            };
            if self.window.len() == WINDOW {
                self.through = self.window.pop_front().map(|entry| entry.version);
            }
            inverses.insert((tree, version), applied.map(|(_, old)| old));
            self.window.push_back(Inverse { version, applied });
        }
        touched
    }

    fn cycle(&self, movement: &Movement) -> bool {
        let mut next = movement.parent;
        while let Some(id) = next {
            if id == movement.node {
                return true;
            }
            next = self.edges.get(&id).and_then(|version| self.rows[version].parent);
        }
        false
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
