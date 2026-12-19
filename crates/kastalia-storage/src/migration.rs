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

// Third Party Imports
use rusqlite::Transaction;

// Local Imports
use crate::{Envelope, Result, batch, ledger, store};
use kastalia_domain::merge::{Field, Hlc, Merge, Version};
use kastalia_domain::{
    CreateNode, DeleteNode, Graph, Kind, NodeId, Op, PlaceNode, SetFile, SetFold, SetText, SetTitle, SetValue, UndeleteNode,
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
    let originals = ledger::originals(tx, true)?;
    let saved = tx.query_row("SELECT CAST(value AS INTEGER) FROM meta WHERE key='hlc'", [], |r| r.get(0))?;
    let mut clock = Hlc::from_packed(saved)?;
    for (v, _) in &originals {
        clock = clock.max(v.hlc);
    }
    let now = store::now();
    let mut merge = Merge::default();
    merge.merge(originals.clone(), clock.physical_ms().max(now))?;
    let provisional: bool = tx.query_row("SELECT snapshot_cut>0 FROM sync_links WHERE link=1", [], |r| r.get(0))?;
    let hosting: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sync_state WHERE key='role' AND value='host')", [], |r| r.get(0))?;
    // Independently upgraded copies can need different repairs. Mint an identity for
    // this transaction only, never the graph's id or a device that will issue later edits.
    let device = NodeId::generate();
    let mut counter = 0;
    let mut all = originals;
    let mut repairs = missing(&merge, &graph);
    // A partial log can contain an older write and still lack the last materialized value.
    // Preserve the version decision if the competing value actually exists in the log.
    let mut recorded = std::collections::BTreeMap::<_, Vec<_>>::new();
    for (_, op) in &all {
        recorded.entry(Field::target(op)).or_default().push(op);
    }
    repairs.retain(|op| {
        // A replacement birth is newer than the surviving writes. Reassert its
        // non-default fields even if the same payload precedes that new birth.
        if !merge.ledger().contains_key(&Field::Birth(op.node()))
            || matches!(op, Op::Create(_) | Op::Place(_) | Op::Delete(_) | Op::Undelete(_))
        {
            return true;
        }
        !recorded.get(&Field::target(op)).is_some_and(|writes| writes.contains(&op))
    });
    for op in repairs {
        let v = Version::issue(device, &mut counter, &mut clock, now)?;
        batch::append(
            tx,
            &Envelope {
                device,
                counter,
                hlc: v.hlc.packed(),
                at: now,
                actor: "upkeep".into(),
                cause: "edit".into(),
                edit: "migration".into(),
                batch: 1,
                op: store::encode_op(&op),
                server_seq: None,
            },
            hosting,
            provisional,
            Some(&op),
        )?;
        all.push((v, op));
    }
    let mut merge = Merge::default();
    let delta = merge.merge(all, clock.physical_ms().max(now))?;
    ledger::save(tx, &delta)?;
    let projected = merge.projection();
    let mut ids = merge.affected(&delta);
    ids.extend(graph.nodes.keys().chain(graph.tombstones.keys()).copied());
    batch::write_nodes(tx, &projected.graph, &merge, &ids)?;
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
            ops.push(Op::Create(CreateNode {
                id,
                kind: node.kind,
                parent: node.parent,
                order: node.order.clone(),
                title: node.name.clone(),
                content: node.content.clone(),
                journal: node.journal,
            }));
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

fn has_write(merge: &Merge, field: &Field) -> bool {
    merge.ledger().get(field).and_then(|v| merge.operation(*v)).is_some_and(|op| !matches!(op, Op::Create(_)))
}

/* === Tests === */
