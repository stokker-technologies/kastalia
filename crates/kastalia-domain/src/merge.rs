/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Order-independent merge planning for one graph.

/* === Modules === */

mod clock;
mod projection;
mod tree;

/* === Re-Exports === */

pub use clock::{ClockError, FUTURE_ALLOWANCE_MS, Hlc, Version};
pub use projection::Projection;
pub use tree::{Movement, Replay, Tree, WINDOW};

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet};

// Third Party Imports

// Local Imports
use crate::namespace::PARENT;
use crate::{CreateNode, FileId, Kind, NodeId, Op, SetValue};
use tree::History;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/// None is a skipped movement. Some(None) applied to a previously unplaced node.
pub type Inverses = BTreeMap<(Tree, Version), Option<Option<Version>>>;
pub type Ledger = BTreeMap<Field, Version>;

/* === Structs === */

/// Merge state for one graph. This plans field and edge changes without applying edits to a workspace.
#[derive(Default)]
pub struct Merge {
    clock: Hlc,
    ids: BTreeMap<(NodeId, i64), Version>,
    registers: Registers,
    trees: [History; 2],
}

#[derive(Default)]
struct Registers {
    ops: BTreeMap<Version, Op>,
    ledger: Ledger,
    // Keep explicit writes separate from birth defaults. An earlier birth can expose a
    // previously masked write or change which fields are legal for the node.
    candidates: BTreeMap<NodeId, Ledger>,
    children: BTreeMap<NodeId, BTreeSet<NodeId>>,
    owners: BTreeMap<FileId, Version>,
}

/// Net row changes for one batch. None removes a row. Accepted originals include losers,
/// waiting writes and skipped moves, and can be read by version with Merge::operation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Delta {
    pub nodes: BTreeSet<NodeId>,
    pub subtrees: BTreeSet<NodeId>,
    pub accepted: Vec<Version>,
    pub fields: BTreeMap<Field, Option<Version>>,
    pub inverses: Inverses,
    pub history: BTreeMap<(Tree, Version), Option<Movement>>,
    pub replay: BTreeMap<Tree, Replay>,
    pub conflicting_births: BTreeSet<NodeId>,
    pub reused_stamps: BTreeSet<(NodeId, Hlc)>,
}

/* === Enums === */

/// A row names its winner by version, which includes the original operation id.
/// A file's owner is fixed by its first put, independently of the current file row.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Field {
    Birth(NodeId),
    Title(NodeId),
    Text(NodeId),
    Fold(NodeId),
    Deleted(NodeId),
    Place(NodeId),
    Value(NodeId, String, String),
    Owner(FileId),
    File(FileId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MergeError {
    #[error("invalid counter for {0:?}")]
    Counter(Version),

    #[error("operation id reused with different contents for {0:?}")]
    Conflict(Version),

    #[error("cannot observe {version:?}: {source}")]
    Clock { version: Version, source: ClockError },
}

/* === Traits === */

/* === Implementations === */

impl Field {
    /// The register checked by a personal compensation. A birth is undone by deleting.
    pub fn target(op: &Op) -> Self {
        let id = op.node();
        match op {
            Op::Create(_) | Op::Delete(_) | Op::Undelete(_) => Self::Deleted(id),
            Op::Place(_) => Self::Place(id),
            Op::Text(_) => Self::Text(id),
            Op::Title(_) => Self::Title(id),
            Op::Fold(_) => Self::Fold(id),
            Op::File(write) => Self::File(write.file),
            Op::Value(write) => {
                let (key, member) = property_parts(write);
                Self::Value(id, key.into(), member.into())
            }
        }
    }

    fn property(write: &SetValue) -> Option<Self> {
        let (key, member) = property_parts(write);
        if key == PARENT && member.is_empty() {
            return None;
        }
        Some(Self::Value(write.node, key.into(), member.into()))
    }
}

impl Registers {
    fn birth(&self, id: NodeId) -> Option<&CreateNode> {
        let version = self.ledger.get(&Field::Birth(id))?;
        match &self.ops[version] {
            Op::Create(birth) => Some(birth),
            _ => unreachable!(),
        }
    }

    // Index the best candidate even if the identity needed to interpret it is still missing.
    fn index(&mut self, version: Version, op: Op) -> Option<Field> {
        let node = op.node();
        let field = match &op {
            Op::Create(_) => Some(Field::Birth(node)),
            Op::Place(_) => None,
            Op::Text(_) => Some(Field::Text(node)),
            Op::Title(_) => Some(Field::Title(node)),
            Op::Fold(_) => Some(Field::Fold(node)),
            Op::Delete(_) | Op::Undelete(_) => Some(Field::Deleted(node)),
            Op::Value(write) => Field::property(write),
            Op::File(write) => {
                if write.entry.is_some() {
                    let owner = self.owners.entry(write.file).or_insert(version);
                    *owner = (*owner).min(version);
                }
                Some(Field::File(write.file))
            }
        };
        self.ops.insert(version, op);
        if let Some(key) = &field {
            let best = self.candidates.entry(node).or_default().entry(key.clone()).or_insert(version);
            *best = if matches!(key, Field::Birth(_)) { (*best).min(version) } else { (*best).max(version) };
        }
        field
    }

    fn winner(&self, field: &Field) -> Option<Version> {
        let node = match *field {
            Field::Title(id) | Field::Text(id) | Field::Fold(id) | Field::Deleted(id) | Field::Value(id, ..) => id,
            Field::File(file) => self.ops[self.owners.get(&file)?].node(),
            Field::Owner(file) => return self.owners.get(&file).copied(),
            Field::Birth(_) | Field::Place(_) => unreachable!(),
        };
        let birth = self.birth(node)?;
        let initial = self.ledger[&Field::Birth(node)];
        let explicit = self.candidates[&node].get(field).copied();
        match field {
            Field::Title(_) if birth.kind != Kind::Page || birth.journal.is_some() => None,
            Field::Text(_) | Field::Fold(_) if birth.kind != Kind::Block => None,
            Field::Title(_) | Field::Text(_) | Field::Fold(_) => Some(explicit.unwrap_or(initial).max(initial)),
            // A create supplies the initial live state only. It can never undo a delete.
            Field::Deleted(_) => explicit.or(Some(initial)),
            _ => explicit,
        }
    }

    fn set(&mut self, field: Field, winner: Option<Version>, delta: &mut Delta) {
        if self.ledger.get(&field).copied() == winner {
            return;
        }
        let old = self.ledger.get(&field).copied();
        for v in old.into_iter().chain(winner) {
            let op = &self.ops[&v];
            let node = op.node();
            delta.nodes.insert(node);
            if matches!(field, Field::Birth(_) | Field::Place(_) | Field::Deleted(_)) {
                delta.subtrees.insert(node);
            }
            if matches!(field, Field::Place(_))
                && let Some((_, movement)) = Movement::of(op)
                && let Some(parent) = movement.parent
            {
                delta.nodes.insert(parent);
                let children = self.children.entry(parent).or_default();
                if Some(v) == winner {
                    children.insert(node);
                } else {
                    children.remove(&node);
                }
            }
        }
        if let Some(version) = winner {
            self.ledger.insert(field.clone(), version);
        } else {
            self.ledger.remove(&field);
        }
        delta.fields.insert(field, winner);
    }
}

impl Delta {
    fn invalidate(&mut self, tree: Tree, version: Version) {
        let replay = self.replay.entry(tree).or_default();
        replay.from = Some(replay.from.map_or(version, |old| old.min(version)));
    }
}

impl Merge {
    pub fn clock(&self) -> Hlc {
        self.clock
    }

    pub fn ledger(&self) -> &Ledger {
        &self.registers.ledger
    }

    pub fn operation(&self, version: Version) -> Option<&Op> {
        self.registers.ops.get(&version)
    }

    /// Latest explicit property write, including one still waiting for its node's birth.
    pub fn value_candidate(&self, write: &SetValue) -> Option<&SetValue> {
        let field = Field::property(write)?;
        let version = self.registers.candidates.get(&write.node)?.get(&field)?;
        match self.operation(*version)? {
            Op::Value(candidate) => Some(candidate),
            _ => None,
        }
    }

    /// An explicit write stays indexed even before the birth or first file put
    /// arrives. Only a newer write to the same register can retire its bytes.
    pub fn blob_superseded(&self, version: Version, op: &Op, incoming: &[(Version, Op)]) -> bool {
        let node = op.node();
        let field = match op {
            Op::Text(_) | Op::Create(_) => Field::Text(node),
            Op::File(put) => Field::File(put.file),
            _ => return false,
        };
        self.registers.candidates.get(&node).and_then(|fields| fields.get(&field)).is_some_and(|v| *v > version)
            || incoming.iter().any(|(v, write)| *v > version && write.node() == node && Field::target(write) == field)
    }

    pub fn history(&self, tree: Tree) -> &BTreeMap<Version, Movement> {
        &self.trees[tree as usize].rows
    }

    /// Restore the most recent contiguous suffix of inverses in version order.
    pub fn warm(&mut self, tree: Tree, entries: Vec<(Version, Option<Option<Version>>)>) {
        self.trees[tree as usize].warm(entries);
    }

    pub fn window_len(&self, tree: Tree) -> usize {
        self.trees[tree as usize].window_len()
    }

    /// Load trusted rows from the same durable revision, without replaying the structural log.
    /// Original operations include deferred dependencies. Future envelopes stay outside this set.
    pub fn restore(
        clock: Hlc, now_ms: i64, operations: impl IntoIterator<Item = (Version, Op)>, fields: impl IntoIterator<Item = (Field, Version)>,
        history: impl IntoIterator<Item = ((Tree, Version), Movement)>,
    ) -> Result<Self, ClockError> {
        // Durable, already accepted operations remain valid after a wall-clock correction.
        if now_ms < 0 {
            return Err(ClockError::Negative(now_ms));
        }
        let mut merge = Self { clock, ..Self::default() };
        for (version, op) in operations {
            merge.clock = merge.clock.max(version.hlc);
            merge.ids.insert((version.device, version.counter), version);
            merge.registers.index(version, op);
        }
        for ((tree, version), movement) in history {
            merge.trees[tree as usize].insert(version, movement);
        }
        for (field, version) in fields {
            match &field {
                Field::Place(node) => {
                    merge.trees[Tree::Outline as usize].edges.insert(*node, version);
                    if let Some(parent) = merge.history(Tree::Outline)[&version].parent {
                        merge.registers.children.entry(parent).or_default().insert(*node);
                    }
                }
                Field::Value(node, key, member) if key == PARENT && member.is_empty() => {
                    merge.trees[Tree::Namespace as usize].edges.insert(*node, version);
                }
                _ => {}
            }
            merge.registers.ledger.insert(field, version);
        }
        for tree in &mut merge.trees {
            tree.resume();
        }
        if let Err(problem) = merge.clock.check(now_ms) {
            eprintln!("restored graph clock: {problem}");
        }
        Ok(merge)
    }

    /// Validate the whole batch before changing anything. On a future stamp the caller can
    /// set that original aside and retry the rest. Duplicates need no clock observation.
    pub fn merge(&mut self, operations: impl IntoIterator<Item = (Version, Op)>, now_ms: i64) -> Result<Delta, MergeError> {
        let mut pending = BTreeMap::new();
        let mut clock = self.clock;
        for (version, op) in operations {
            if version.counter <= 0 {
                return Err(MergeError::Counter(version));
            }
            let id = (version.device, version.counter);
            if let Some(&old) = self.ids.get(&id) {
                if old != version || self.registers.ops[&old] != op {
                    return Err(MergeError::Conflict(version));
                }
            } else if let Some((old, value)) = pending.get(&id) {
                if *old != version || *value != op {
                    return Err(MergeError::Conflict(version));
                }
            } else {
                clock.observe(version.hlc, now_ms).map_err(|source| MergeError::Clock { version, source })?;
                pending.insert(id, (version, op));
            }
        }

        self.clock = clock;
        let mut delta = Delta::default();
        let mut births = BTreeSet::new();
        let mut dirty = BTreeSet::new();
        for (id, (version, op)) in pending {
            self.ids.insert(id, version);
            delta.accepted.push(version);
            let range = Version { counter: i64::MIN, ..version }..=Version { counter: i64::MAX, ..version };
            if self.registers.ops.range(range).next().is_some() {
                delta.reused_stamps.insert((version.device, version.hlc));
            }

            let node = op.node();
            if matches!(op, Op::Create(_)) {
                births.insert(node);
                if let Some(previous) = self.registers.candidates.get(&node).and_then(|rows| rows.get(&Field::Birth(node)))
                    && self.registers.ops[previous] != op
                {
                    delta.conflicting_births.insert(node);
                }
            } else if let Some((tree, movement)) = Movement::of(&op) {
                self.insert(tree, version, movement, &mut delta);
            }
            match self.registers.index(version, op) {
                Some(Field::File(file)) => dirty.extend([Field::File(file), Field::Owner(file)]),
                Some(Field::Birth(_)) | None => {}
                Some(field) => {
                    dirty.insert(field);
                }
            }
        }

        for node in births {
            self.resolve_birth(node, &mut dirty, &mut delta);
        }
        for field in dirty {
            let winner = self.registers.winner(&field);
            self.registers.set(field, winner, &mut delta);
        }
        for tree in [Tree::Outline, Tree::Namespace] {
            if let Some(replay) = delta.replay.get_mut(&tree) {
                let history = &mut self.trees[tree as usize];
                for node in history.replay(tree, &self.registers, replay, &mut delta.inverses) {
                    self.registers.set(tree.field(node), history.edges.get(&node).copied(), &mut delta);
                }
            }
        }
        Ok(delta)
    }

    fn insert(&mut self, tree: Tree, version: Version, movement: Movement, delta: &mut Delta) {
        self.trees[tree as usize].insert(version, movement.clone());
        delta.history.insert((tree, version), Some(movement));
        delta.invalidate(tree, version);
    }

    fn resolve_birth(&mut self, node: NodeId, dirty: &mut BTreeSet<Field>, delta: &mut Delta) {
        let field = Field::Birth(node);
        let candidates = &self.registers.candidates[&node];
        let version = candidates[&field];
        if let Some(&old) = self.ledger().get(&field) {
            if old == version {
                return;
            }
            if self.trees[Tree::Outline as usize].rows.remove(&old).is_some() {
                delta.history.insert((Tree::Outline, old), None);
                delta.invalidate(Tree::Outline, old);
            }
        }

        dirty.extend(candidates.keys().filter(|key| **key != field).cloned());
        dirty.extend([Field::Text(node), Field::Title(node), Field::Fold(node), Field::Deleted(node)]);
        self.registers.set(field, Some(version), delta);
        if let Some((tree, movement)) = Movement::of(&self.registers.ops[&version]) {
            self.insert(tree, version, movement, delta);
        }
        // Earlier moves may have been waiting on either endpoint, in either tree.
        for tree in [Tree::Outline, Tree::Namespace] {
            if let Some(first) = self.trees[tree as usize].affected(node) {
                delta.invalidate(tree, first);
            }
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn property_parts(write: &SetValue) -> (&str, &str) {
    write.key.split_once('/').unwrap_or((&write.key, ""))
}

/* === Tests === */
