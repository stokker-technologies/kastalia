/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Prepare and store a batch of original envelopes.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet};

// Third Party Imports
use prost::Message;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

// Local Imports
use crate::store::{self, encode_op};
use crate::{Context, Envelope, Error, Result, Store, decode_op, ledger, sync};
use kastalia_domain::merge::{ClockError, Delta, FUTURE_ALLOWANCE_MS, Hlc, Merge, Version};
use kastalia_domain::{Graph, Kind, Node, NodeId, Op, Stamp};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Clone, Default)]
pub struct Batch {
    pub originals: Vec<Envelope>,
    pub deferred: Vec<Envelope>,
    pub ids: BTreeSet<NodeId>,
    pub delta: Delta,
    pub duplicates: usize,
    pub acknowledged: usize,
    link: Option<i64>,
    receipts: BTreeMap<i64, (NodeId, i64)>,
    cursor: Option<i64>,
    reset: bool,
    local: bool,
    pub(crate) single: Option<(NodeId, NodeId)>,
}

/// Everything one batch writes, copied out of the graph, so another thread can write it.
pub struct Save {
    batch: Batch,
    rows: Rows,
    counter: i64,
    clock: i64,
    hosting: bool,
}

/// What SQLite worked out while writing a [`Save`].
pub struct Written {
    stamps: BTreeMap<NodeId, Option<Stamp>>,
    head: Option<i64>,
}

/// A node as its rows hold it.
pub(crate) struct Row {
    node: Node,
    page: Option<NodeId>,
    deleted: Option<NodeId>,
    stamp: Stamp,
}

/* === Enums === */

/// The graph rows a batch writes.
enum Rows {
    /// One scalar of a visible node, or its move within its page, with the times of both.
    Single { node: NodeId, page: NodeId, op: Box<Op>, stamps: [Stamp; 2] },
    /// Whole nodes; `None` for one the graph no longer holds.
    Whole(BTreeMap<NodeId, Option<Row>>),
}

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

impl Envelope {
    pub fn blob_superseded(&self, merge: &Merge, incoming: &[(Version, Op)]) -> bool {
        let (Some(op), Ok(hlc)) = (decode_op(&self.op), Hlc::from_packed(self.hlc)) else { return false };
        merge.blob_superseded(
            Version {
                hlc,
                device: self.device,
                counter: self.counter,
            },
            &op,
            incoming,
        )
    }
}

impl Batch {
    /// A single visible scalar or an effective move within its page has the
    /// same result as publishing the resolved slots. Skipped moves never qualify.
    pub fn direct_patch(&self) -> bool {
        self.single.is_some()
    }
}

impl Store {
    pub fn merge(&self) -> &Merge {
        &self.merge
    }

    pub fn clock_problem(&self) -> Option<ClockError> {
        self.merge.clock().check(store::now()).err()
    }

    pub fn reload_merge(&mut self) -> Result<()> {
        let hlc: i64 = self.connection.query_row("SELECT CAST(value AS INTEGER) FROM meta WHERE key='hlc'", [], |r| r.get(0))?;
        self.merge = ledger::restore(&self.connection, Hlc::from_packed(hlc)?, store::now())?;
        Ok(())
    }

    pub fn prepare_local(&mut self, context: Context<'_>, at: i64) -> Result<Batch> {
        let mut batch = Batch { local: true, ..Batch::default() };
        let mut clock = self.merge.clock();
        let mut counter = self.counter;
        let mut ops = Vec::new();
        for op in context.ops {
            let version = Version::issue(self.device, &mut counter, &mut clock, at)?;
            ops.push((version, op.clone()));
            batch.originals.push(Envelope {
                device: self.device,
                counter,
                hlc: clock.packed(),
                at,
                actor: context.actor.into(),
                cause: context.cause.as_str().into(),
                // A clock orders concurrent writes but cannot tell which version the author saw.
                edit: match op {
                    Op::File(set) if context.edit == "typst" && set.node == NodeId::project(self.graph_id) => self
                        .merge
                        .ledger()
                        .get(&kastalia_domain::merge::Field::File(set.file))
                        .map_or_else(|| "typst".into(), |v| format!("typst/{}/{}", v.device, v.counter)),
                    _ => context.edit.into(),
                },
                batch: self.counter + 1,
                op: encode_op(op),
                server_seq: None,
            });
        }
        // A rolled-back device can still issue monotone local stamps.
        let movement = match context.ops {
            [Op::Place(place)] => Some((place.node, self.merge.location(place.node))),
            _ => None,
        };
        batch.delta = self.merge.merge(ops, at.max(clock.physical_ms()))?;
        if let Some((node, before)) = movement
            && before.0.is_some()
            && before.1.is_none()
            && before == self.merge.location(node)
            && self.merge.ledger().get(&kastalia_domain::merge::Field::Place(node)) == batch.delta.accepted.first()
        {
            // A move within the same visible page changes the two child lists in memory,
            // but only the moved block has a different SQLite row.
            batch.delta.subtrees.remove(&node);
            batch.single = before.0.map(|page| (node, page));
        } else if let [op @ (Op::Text(_) | Op::Title(_) | Op::Fold(_))] = context.ops
            && let (Some(page), None) = self.merge.location(op.node())
        {
            batch.single = Some((op.node(), page));
        }
        if batch.delta.fields.is_empty() {
            batch.single = None;
        }
        batch.ids = self.merge.affected(&batch.delta);
        if let Some((node, _)) = batch.single
            && matches!(context.ops, [Op::Place(_)])
        {
            // Patch maintains both child lists. Neither parent's indexed content changes.
            batch.ids = BTreeSet::from([node]);
        }
        Ok(batch)
    }

    pub fn prepare_remote(&mut self, link: Option<i64>, envelopes: &[Envelope], now: i64) -> Result<Batch> {
        self.prepare_with_missing(link, envelopes, now, &BTreeSet::new())
    }

    pub fn prepare_with_missing(
        &mut self, link: Option<i64>, envelopes: &[Envelope], now: i64, missing: &BTreeSet<String>,
    ) -> Result<Batch> {
        let mut batch = Batch { link, ..Batch::default() };
        let limit = Hlc::pack(now.saturating_add(FUTURE_ALLOWANCE_MS), u16::MAX).map_or(i64::MAX, Hlc::packed);
        let ready = sync::due(&self.connection, limit)?;
        let mut seen = BTreeMap::new();
        let mut ops = Vec::new();
        for e in envelopes.iter().chain(&ready) {
            let id = (e.device, e.counter);
            if link.is_some()
                && let Some(seq) = e.server_seq.filter(|s| *s > 0)
                && let Some(old) = batch.receipts.insert(seq, id)
                && old != id
            {
                return Err(Error::Conflict(e.device, e.counter));
            }
            if let Some(prev) = seen.insert(id, e) {
                if prev.hlc != e.hlc || prev.op != e.op {
                    return Err(Error::Conflict(e.device, e.counter));
                }
                batch.duplicates += 1;
                continue;
            }
            let hlc = Hlc::from_packed(e.hlc)?;
            let version = Version {
                device: e.device,
                counter: e.counter,
                hlc,
            };
            if e.counter <= 0 {
                return Err(kastalia_domain::merge::MergeError::Counter(version).into());
            }
            let stored = self
                .connection
                .prepare(
                    "SELECT hlc,payload,0 FROM changes WHERE device=?1 AND counter=?2
                UNION ALL SELECT hlc,payload,1 FROM deferred WHERE device=?1 AND counter=?2",
                )?
                .query_row(params![e.device.to_string(), e.counter], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, bool>(2)?))
                })
                .optional()?;
            if let Some((stamp, payload, deferred)) = stored {
                if stamp != e.hlc || payload != e.op.encode_to_vec() {
                    return Err(Error::Conflict(e.device, e.counter));
                }
                if !deferred {
                    if link.is_some() && e.server_seq.is_some() && self.sequence_of(link, e.device, e.counter)?.is_none() {
                        batch.acknowledged += 1;
                    } else {
                        batch.duplicates += 1;
                    }
                    continue;
                }
            }
            if let Err(err) = hlc.check(now) {
                eprintln!("deferring {}:{}: {err}", e.device, e.counter);
                batch.deferred.push(e.clone());
                continue;
            }
            if let Some(op) = decode_op(&e.op) {
                ops.push((version, op));
            }
            batch.originals.push(e.clone());
        }
        // Only decoded, admitted writes may supersede a reference in this push.
        // Check the entire batch before changing the merge or persisting a receipt.
        if !missing.is_empty() {
            for e in envelopes {
                if let Some(hash) = sync::blob_hashes(&e.op).into_iter().find(|h| missing.contains(h))
                    && !e.blob_superseded(&self.merge, &ops)
                {
                    return Err(Error::MissingBlob(hash));
                }
            }
        }
        // Superseded scalars need not be resident after reopen. The version index still
        // detects reuse of their stamps, even if the payload has left the merge cache.
        let mut reused = BTreeSet::new();
        if !ops.is_empty() {
            let mut known = self.connection.prepare("SELECT EXISTS(SELECT 1 FROM changes WHERE hlc=?1 AND device=?2 AND counter<>?3)")?;
            for (v, _) in &ops {
                if known.query_row(params![v.hlc.packed(), v.device.to_string(), v.counter], |r| r.get::<_, bool>(0))? {
                    reused.insert((v.device, v.hlc));
                }
            }
        }
        if let Some(link) = link
            && !batch.receipts.is_empty()
        {
            // Invalid input must fail before publication, never enter the disk retry queue.
            let mut identities = BTreeSet::new();
            for (&seq, &(device, counter)) in &batch.receipts {
                if !identities.insert((device, counter)) {
                    return Err(Error::Conflict(device, counter));
                }
                sync::validate_receipt(&self.connection, link, device, counter, seq)?;
            }
            let cursor = sync::contiguous(&self.connection, link, &batch.receipts.keys().copied().collect())?;
            batch.cursor = Some(cursor);
            let cut = sync::snapshot_cut(&self.connection, link)?;
            if cut > 0 && cursor >= cut {
                // Retire invented snapshot identities only once their originals are durable.
                let mut merge = Merge::restore(self.merge.clock(), now, [], [], [])?;
                let mut originals = ledger::originals(&self.connection, false)?;
                originals.extend(ops);
                batch.delta = merge.merge(originals, now.max(self.merge.clock().physical_ms()))?;
                batch.ids.extend(self.merge.ledger().keys().filter_map(|f| match f {
                    kastalia_domain::merge::Field::Birth(id) => Some(*id),
                    _ => None,
                }));
                self.merge = merge;
                batch.reset = true;
                ops = Vec::new();
            }
        }
        if !batch.reset {
            batch.delta = self.merge.merge(ops, now)?;
        }
        batch.ids.extend(self.merge.affected(&batch.delta));
        for id in &batch.delta.conflicting_births {
            eprintln!("conflicting creates for {id}");
        }
        batch.delta.reused_stamps.extend(reused);
        for (device, stamp) in &batch.delta.reused_stamps {
            eprintln!("device {device} reused clock {}", stamp.packed());
        }
        Ok(batch)
    }

    /// Copies out what `batch` writes, as `graph` now holds it. Nothing is read from the database.
    pub fn detach(&self, graph: &Graph, batch: Batch) -> Save {
        let rows = match batch.single {
            Some((node, page)) => {
                let version = batch.delta.accepted[0];
                let at = version.hlc.physical_ms();
                Rows::Single {
                    node,
                    page,
                    op: Box::new(self.merge.operation(version).expect("accepted local operation").clone()),
                    stamps: [node, page].map(|id| Stamp { updated_at: at, ..self.stamps[&id] }),
                }
            }
            None => Rows::Whole(rows(graph, &self.merge, &batch.ids)),
        };
        let own = batch.originals.iter().filter(|e| e.device == self.device).map(|e| e.counter);
        Save {
            rows,
            counter: own.fold(self.counter, i64::max),
            clock: self.merge.clock().packed(),
            hosting: self.hosting,
            batch,
        }
    }

    /// Takes a save as done: the next edit counts on from it and sees its times, even while another
    /// thread still writes it.
    pub fn accept(&mut self, save: &Save) {
        self.counter = save.counter;
        match &save.rows {
            Rows::Single { node, page, stamps, .. } => self.stamps.extend([*node, *page].into_iter().zip(*stamps)),
            Rows::Whole(rows) => {
                for (&id, row) in rows {
                    let Some(row) = row else {
                        self.stamps.remove(&id);
                        continue;
                    };
                    // A Page Counts Its Blocks' Changes. The Write Reports the Time a Page Falls Back
                    // to When Its Newest Block Leaves It.
                    let known = self.stamps.get(&id).filter(|_| row.node.kind == Kind::Page).map_or(0, |known| known.updated_at);
                    self.stamps.insert(
                        id,
                        Stamp {
                            updated_at: row.stamp.updated_at.max(known),
                            ..row.stamp
                        },
                    );
                }
                for row in rows.values().flatten() {
                    if let Some(page) = row.page.and_then(|page| self.stamps.get_mut(&page)) {
                        page.updated_at = page.updated_at.max(row.stamp.updated_at);
                    }
                }
            }
        }
    }

    /// Takes in what writing the latest accepted save found.
    pub fn settle(&mut self, written: Written) {
        self.head = written.head.unwrap_or(self.head);
        for (id, stamp) in written.stamps {
            match stamp {
                Some(stamp) => self.stamps.insert(id, stamp),
                None => self.stamps.remove(&id),
            };
        }
    }

    /// Writes a save here and now, and accepts it once it is on disk.
    pub fn write(&mut self, save: &Save) -> Result<()> {
        let written = save.write(&mut self.connection)?;
        self.accept(save);
        self.settle(written);
        Ok(())
    }

    /// Retry with exactly the same prepared originals and delta after any SQLite failure.
    pub fn persist(&mut self, graph: &Graph, batch: &Batch) -> Result<()> {
        let save = self.detach(graph, batch.clone());
        self.write(&save)
    }
}

impl Save {
    /// Writes everything in one transaction. After a failure the same save can be written again.
    pub fn write(&self, connection: &mut Connection) -> Result<Written> {
        let batch = &self.batch;
        // Another Connection to the Graph May Write a Sync Setting; This One Waits Its Turn.
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if batch.reset {
            tx.execute_batch("DELETE FROM ledger; DELETE FROM movements; DELETE FROM changes WHERE provisional=1;")?;
            tx.execute("UPDATE sync_links SET snapshot_cut=0 WHERE link=?1", [batch.link])?;
        }
        for e in &batch.originals {
            append(&tx, e, self.hosting, false, None)?;
            if !batch.local {
                tx.execute("DELETE FROM deferred WHERE device=?1 AND counter=?2", params![e.device.to_string(), e.counter])?;
            }
        }
        for e in &batch.deferred {
            tx.execute(
                "INSERT OR IGNORE INTO deferred VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![e.device.to_string(), e.counter, e.hlc, e.at, e.actor, e.cause, e.edit, e.batch, e.op.encode_to_vec()],
            )?;
        }
        if let (Some(link), Some(cursor)) = (batch.link, batch.cursor) {
            for (&seq, &(device, counter)) in &batch.receipts {
                sync::receipt(&tx, link, device, counter, seq)?;
            }
            tx.execute("UPDATE sync_links SET cursor=?1 WHERE link=?2", [cursor, link])?;
        }
        ledger::save(&tx, &batch.delta)?;
        let stamps = match &self.rows {
            Rows::Single { node, page, op, stamps } => {
                write_single(&tx, *node, *page, op, stamps[0].updated_at)?;
                [(*node, Some(stamps[0])), (*page, Some(stamps[1]))].into()
            }
            Rows::Whole(rows) => write_rows(&tx, rows)?,
        };
        tx.execute(
            "UPDATE meta SET value=CASE key WHEN 'counter' THEN ?1 ELSE ?2 END WHERE key IN ('counter','hlc')",
            params![self.counter.to_string(), self.clock.to_string()],
        )?;
        let head = if self.hosting && !batch.originals.is_empty() { Some(sync::host_head(&tx)?) } else { None };
        tx.commit()?;
        Ok(Written { stamps, head })
    }
}

pub(crate) fn append(tx: &Transaction<'_>, e: &Envelope, host: bool, provisional: bool, known: Option<&Op>) -> Result<()> {
    let decoded;
    let op = if known.is_some() {
        known
    } else {
        decoded = decode_op(&e.op);
        decoded.as_ref()
    };
    let (node, name) = op.map_or((String::new(), "unknown"), |op| (op.node().to_string(), op.name()));
    tx.prepare(
        "INSERT INTO changes(device,counter,hlc,at,actor,cause,edit,batch,node,op,payload,provisional)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
    )?
    .execute(params![
        e.device.to_string(),
        e.counter,
        e.hlc,
        e.at,
        e.actor,
        e.cause,
        e.edit,
        e.batch,
        node,
        name,
        e.op.encode_to_vec(),
        provisional
    ])?;
    if host && !provisional {
        tx.execute("INSERT INTO host_receipts(device,counter) VALUES(?1,?2)", params![e.device.to_string(), e.counter])?;
    }
    Ok(())
}

/// One winning local register on a visible node whose page did not change.
/// Its freshly issued clock dominates every contribution, including the page's previous maximum.
fn write_single(tx: &Transaction<'_>, node: NodeId, page: NodeId, op: &Op, at: i64) -> Result<()> {
    let key = node.to_string();
    match op {
        Op::Text(t) => {
            tx.execute("UPDATE blocks SET content=?2 WHERE id=?1", params![key, t.text])?;
            store::write_refs(tx, &key, &t.text, false)?;
        }
        Op::Fold(f) => {
            tx.execute("UPDATE blocks SET collapsed=?2 WHERE id=?1", params![key, f.collapsed])?;
        }
        Op::Title(t) => {
            tx.execute(
                "UPDATE pages SET title=?2,name=?3 WHERE id=?1",
                params![key, t.title, kastalia_domain::markup::normalize(&t.title)],
            )?;
        }
        Op::Place(p) => {
            tx.execute("UPDATE blocks SET parent=?2,order_key=?3 WHERE id=?1", params![key, p.parent.to_string(), p.order])?;
        }
        _ => unreachable!("only local scalar edits and moves on the same page"),
    }
    tx.execute("UPDATE contributions SET updated_at=?2 WHERE node=?1 AND updated_at<>?2", params![key, at])?;
    tx.execute("UPDATE nodes SET updated_at=?3 WHERE id IN (?1,?2) AND updated_at<>?3", params![key, page.to_string(), at])?;
    Ok(())
}

/// Copies out the rows of `ids`, `None` for a node `graph` no longer holds.
pub(crate) fn rows(graph: &Graph, merge: &Merge, ids: &BTreeSet<NodeId>) -> BTreeMap<NodeId, Option<Row>> {
    ids.iter()
        .map(|&id| {
            let row = graph.node(id).or_else(|| graph.tombstone(id)).map(|node| {
                let (page, deleted) = merge.location(id);
                Row {
                    node: node.clone(),
                    page,
                    deleted,
                    stamp: merge.stamp(id).unwrap_or_default(),
                }
            });
            (id, row)
        })
        .collect()
}

/// Keep a separate indexed maximum so a cross-page move can lower the old page's time.
pub(crate) fn write_rows(tx: &Transaction<'_>, rows: &BTreeMap<NodeId, Option<Row>>) -> Result<BTreeMap<NodeId, Option<Stamp>>> {
    let mut pages = BTreeSet::new();
    let mut stamps = BTreeMap::new();
    for (&id, row) in rows {
        let key = id.to_string();
        let old: Option<String> =
            tx.prepare("SELECT page FROM contributions WHERE node=?1")?.query_row([&key], |r| r.get(0)).optional()?.flatten();
        if let Some(old) = old {
            pages.insert(store::parse_id(&old)?);
        }
        let Some(row) = row else {
            tx.execute("DELETE FROM nodes WHERE id=?1", [key])?;
            stamps.insert(id, None);
            continue;
        };
        store::write(tx, row.page, id, &row.node, row.deleted, row.stamp)?;
        stamps.insert(id, Some(row.stamp));
        pages.extend(row.page);
        tx.prepare("INSERT OR REPLACE INTO contributions VALUES(?1,?2,?3)")?.execute(params![
            key,
            row.page.map(|p| p.to_string()),
            row.stamp.updated_at
        ])?;
    }
    for page in pages {
        let key = page.to_string();
        let updated = tx
            .prepare(
                "UPDATE nodes SET updated_at=(SELECT MAX(updated_at) FROM contributions WHERE page=?1)
                WHERE id=?1 AND kind='page' RETURNING created_at,updated_at",
            )?
            .query_row([key], |r| {
                Ok(Stamp {
                    created_at: r.get(0)?,
                    updated_at: r.get(1)?,
                })
            })
            .optional()?;
        if let Some(stamp) = updated {
            stamps.insert(page, Some(stamp));
        }
    }
    Ok(stamps)
}

/* === Private Functions === */

/* === Tests === */
