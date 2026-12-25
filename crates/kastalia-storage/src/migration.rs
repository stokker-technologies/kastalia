/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Reconcile legacy graphs with their operation history.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet, HashMap};

// Third Party Imports
use rusqlite::Transaction;

// Local Imports
use crate::{Envelope, Result, batch, ledger, store};
use kastalia_domain::merge::{Field, Hlc, Merge, Version};
use kastalia_domain::{
    CreateNode, DeleteNode, Graph, Kind, Node, NodeId, Op, PlaceNode, SetFile, SetFold, SetText, SetTitle, SetValue, Stamp, UndeleteNode,
};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

pub(crate) fn upgrade(tx: &Transaction<'_>) -> Result<()> {
    let graph = store::read_graph(tx)?;
    let stamps = store::read_stamps(tx)?;
    let mut all = ledger::originals(tx, true)?;
    let logged = all.len();
    let saved = tx.query_row("SELECT CAST(value AS INTEGER) FROM meta WHERE key='hlc'", [], |r| r.get(0))?;
    let mut clock = Hlc::from_packed(saved)?;
    for (v, _) in &all {
        clock = clock.max(v.hlc);
    }
    let now = store::now();
    let overrides = baseline(&mut all, &graph, stamps, clock, now)?;
    for (v, _) in &all[logged..] {
        clock = clock.max(v.hlc);
    }
    let device = NodeId::generate();
    let mut counter = 0;
    for op in overrides {
        let v = Version::issue(device, &mut counter, &mut clock, now)?;
        all.push((v, op));
    }
    // The v7 migration has just created a single row for the legacy remote.
    let migrated = tx.query_row("SELECT link FROM sync_links", [], |r| r.get(0))?;
    let provisional = crate::sync::snapshot_cut(tx, migrated)? > 0;
    let hosting: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sync_state WHERE key='role' AND value='host')", [], |r| r.get(0))?;
    for (v, op) in &all[logged..] {
        batch::append(
            tx,
            &Envelope {
                device: v.device,
                counter: v.counter,
                hlc: v.hlc.packed(),
                at: v.hlc.physical_ms(),
                actor: "upkeep".into(),
                cause: "edit".into(),
                edit: "migration".into(),
                batch: 1,
                op: store::encode_op(op),
                server_seq: None,
            },
            hosting,
            provisional,
            Some(op),
        )?;
    }
    let mut merge = Merge::default();
    let delta = merge.merge(all, clock.physical_ms().max(now))?;
    ledger::save(tx, &delta)?;
    let projected = merge.projection();
    let mut ids = merge.affected(&delta);
    ids.extend(graph.nodes.keys().chain(graph.tombstones.keys()).copied());
    batch::write_rows(tx, &batch::rows(&projected.graph, &merge, &ids))?;
    tx.execute("UPDATE meta SET value=?1 WHERE key='hlc'", [clock.packed().to_string()])?;
    Ok(())
}

/// Pre-log state and gaps have no original to transfer. Supply ordinary operations for missing
/// fields and explicit visibility boundaries, including old creates that revived a tombstone.
pub(crate) fn missing(merge: &Merge, graph: &Graph) -> Vec<Op> {
    let mut ops = Vec::new();

    for (&id, node) in graph.nodes.iter().chain(&graph.tombstones) {
        let row = merge.row(id);
        let prior = row.as_ref().map(|(n, _)| n);
        if prior.is_none() {
            ops.push(create(id, node));
        }
        let hidden = graph.tombstone(id).is_some();
        let explicit =
            hidden && !node.parent.and_then(|parent| graph.tombstone(parent)).is_some_and(|parent| parent.children.contains(&id));
        let deleted = merge.location(id).1 == Some(id);
        if deleted != explicit {
            ops.push(if explicit { Op::Delete(DeleteNode { node: id }) } else { Op::Undelete(UndeleteNode { node: id }) });
        }
        if node.kind == Kind::Block {
            if prior.is_some_and(|old| old.content != node.content) {
                ops.push(Op::Text(SetText { node: id, text: node.content.clone() }));
            }
            if node.collapsed != prior.is_some_and(|old| old.collapsed) {
                ops.push(Op::Fold(SetFold { node: id, collapsed: node.collapsed }));
            }
            if let Some(parent) = node.parent
                && prior.is_some_and(|old| old.parent != node.parent || old.order != node.order)
                && (!has_write(merge, &Field::Place(id)) || merge.location(id).1.is_some() != hidden || merge.location(id).0.is_none())
            {
                ops.push(Op::Place(PlaceNode {
                    node: id,
                    parent,
                    order: node.order.clone(),
                }));
            }
        } else if prior.is_some_and(|old| old.name != node.name) {
            ops.push(Op::Title(SetTitle { node: id, title: node.name.clone() }));
        }
        for (key, value) in &node.properties {
            let write = Op::Value(SetValue {
                node: id,
                key: key.clone(),
                value: Some(value.clone()),
            });
            if prior.and_then(|old| old.properties.get(key)) != Some(value) {
                ops.push(write);
            }
        }
        if let Some(prior) = prior {
            for key in prior.properties.keys().filter(|k| !node.properties.contains_key(*k)) {
                ops.push(Op::Value(SetValue { node: id, key: key.clone(), value: None }));
            }
            for file in prior.files.iter().filter(|file| node.file(file.id).is_none()) {
                ops.push(Op::File(SetFile { node: id, file: file.id, entry: None }));
            }
        }
        for file in &node.files {
            if prior.and_then(|old| old.file(file.id)) != Some(file) {
                ops.push(Op::File(SetFile {
                    node: id,
                    file: file.id,
                    entry: Some(file.clone()),
                }));
            }
        }
    }
    ops
}

/* === Private Functions === */

/// Add historical seeds and return only the corrections that require a fresh clock.
fn baseline(all: &mut Vec<(Version, Op)>, graph: &Graph, mut stamps: HashMap<NodeId, Stamp>, clock: Hlc, now: i64) -> Result<Vec<Op>> {
    let logged = all.len();
    // An invalid legacy date is not evidence of a recent write. Fall back to the
    // epoch for an unknown birth and to the birth for an unknown update.
    for stamp in stamps.values_mut() {
        if !(0..=now).contains(&stamp.created_at) {
            stamp.created_at = 0;
        }
        if !(stamp.created_at..=now).contains(&stamp.updated_at) {
            stamp.updated_at = stamp.created_at;
        }
    }
    // Resolve writes that were waiting on a missing birth before comparing the
    // materialized rows. A surviving fold, for example, needs no replacement.
    let born: BTreeSet<_> = all.iter().filter_map(|(_, op)| matches!(op, Op::Create(_)).then_some(op.node())).collect();
    let mut births = Vec::new();
    for (&id, node) in graph.nodes.iter().chain(&graph.tombstones) {
        if !born.contains(&id) {
            births.push((stamps[&id].created_at, Hlc::default(), create(id, node)));
        }
    }
    seed(all, births)?;
    let mut merge = Merge::default();
    merge.merge(all.iter().cloned(), clock.physical_ms().max(now))?;
    let mut repairs = missing(&merge, graph);
    // If the row is the only evidence of a later edit, its text or title
    // carries that date. Never redate a birth default for a file or fold.
    let changed: BTreeSet<_> = all[..logged].iter().map(|(_, op)| op.node()).chain(repairs.iter().map(Op::node)).collect();
    for (_, op) in &all[logged..] {
        let Op::Create(birth) = op else { continue };
        let stamp = stamps[&birth.id];
        if stamp.updated_at > stamp.created_at && !changed.contains(&birth.id) {
            if birth.kind == Kind::Block {
                repairs.push(Op::Text(SetText {
                    node: birth.id,
                    text: birth.content.clone(),
                }));
            } else if birth.journal.is_none() {
                repairs.push(Op::Title(SetTitle {
                    node: birth.id,
                    title: birth.title.clone(),
                }));
            }
        }
    }
    // A partial log can contain an older write and still lack the last materialized value.
    // Preserve the version decision if the competing value actually exists in the log.
    let mut recorded = BTreeMap::<_, Vec<_>>::new();
    for (_, op) in &all[..logged] {
        recorded.entry(Field::target(op)).or_default().push(op);
    }
    let mut fields = Vec::new();
    let mut overrides = Vec::new();
    for op in repairs {
        let field = Field::target(&op);
        let structural = matches!(op, Op::Place(_) | Op::Delete(_) | Op::Undelete(_));
        if !structural && recorded.get(&field).is_some_and(|writes| writes.contains(&&op)) {
            continue;
        }
        let updated = stamps[&op.node()].updated_at;
        // A structural correction must win. Scalar seeds need only beat the
        // birth's defaults, never a real text, title or fold written later.
        let floor = match op {
            Op::Place(_) | Op::Delete(_) | Op::Undelete(_) => merge.ledger().get(&field),
            Op::Text(_) | Op::Title(_) | Op::Fold(_) => merge.ledger().get(&Field::Birth(op.node())),
            _ => None,
        };
        let prior = floor.map_or(Hlc::default(), |v| v.hlc);
        if prior.physical_ms() > updated || (prior.physical_ms() == updated && prior.logical() == u16::MAX) {
            // The old date cannot supersede the recorded operation (e.g. a redo
            // that must clear a delete). Only these corrections need fresh time.
            overrides.push(op);
        } else {
            fields.push((updated, prior, op));
        }
    }
    seed(all, fields)?;
    Ok(overrides)
}

fn create(id: NodeId, node: &Node) -> Op {
    Op::Create(CreateNode {
        id,
        kind: node.kind,
        parent: node.parent,
        order: node.order.clone(),
        title: node.name.clone(),
        content: node.content.clone(),
        journal: node.journal,
    })
}

/// Issue in historical order on a private device, independent of the graph's
/// high-water mark. Start another device before logical ticks spill into a later date.
fn seed(all: &mut Vec<(Version, Op)>, mut rows: Vec<(i64, Hlc, Op)>) -> Result<()> {
    rows.sort_by_key(|(ms, prior, _)| (*ms, *prior));
    let mut device = NodeId::generate();
    let mut counter = 0;
    let mut clock = Hlc::default();
    for (ms, prior, op) in rows {
        // Leave one tick after even the last birth for a same-date field.
        if clock.physical_ms() == ms && clock.logical() >= u16::MAX - 1 {
            device = NodeId::generate();
            counter = 0;
            clock = Hlc::default();
        }
        clock = clock.max(prior);
        let v = Version::issue(device, &mut counter, &mut clock, ms)?;
        all.push((v, op));
    }
    Ok(())
}

fn has_write(merge: &Merge, field: &Field) -> bool {
    merge.ledger().get(field).and_then(|v| merge.operation(*v)).is_some_and(|op| !matches!(op, Op::Create(_)))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_millisecond_leaves_room_for_a_field_after_birth() {
        let id = NodeId::generate();
        let birth = create(id, &Node::default());
        let mut rows = Vec::new();
        // Start near exhaustion instead of allocating a full millisecond of births.
        seed(&mut rows, vec![(0, Hlc::pack(0, u16::MAX - 2).unwrap(), birth.clone()), (0, Hlc::pack(0, u16::MAX - 2).unwrap(), birth)])
            .unwrap();
        for (v, _) in rows {
            let mut clock = v.hlc;
            assert_eq!(clock.issue(0).unwrap().physical_ms(), 0);
        }
    }
}
