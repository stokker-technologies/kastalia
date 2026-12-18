/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The change log as sync sees it: operations with their ids, clocks and sequence numbers, the
// host's sequencing, a replica's cursor and acknowledgements, and a light reader that serves the
// sequenced log beside the writer without loading the graph. `docs/sync.md` is the model.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::Path;

// Third Party Imports
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params};

// Local Imports
use crate::error::Result;
use crate::store::{ChangeRecord, Store, decode_property, parse_id};
use kastalia_domain::{
    CreateNode, DeleteNode, File, FileId, Kind, NodeId, Op, PlaceNode, SetFile, SetFold, SetText, SetTitle, SetValue, UndeleteNode,
};
use kastalia_protocol::model::v1 as proto;

/* === Constants === */

/// The columns [`envelope`] reads, in its order.
const COLUMNS: &str = "device, counter, hlc, at, actor, cause, edit, batch, payload, server_seq";

/* === Structs === */

/// One operation as it travels between replicas: its id (`device`, `counter`), its clock, who made
/// it and why, the operation, and the host's sequence number once it has one.
#[derive(Clone, Debug, PartialEq)]
pub struct Envelope {
    pub device: NodeId,
    pub counter: i64,
    pub hlc: i64,
    pub at: i64,
    pub actor: String,
    pub cause: String,
    pub edit: String,
    pub batch: i64,
    pub op: proto::Op,
    pub server_seq: Option<i64>,
}

/// A read-only view of a graph's change log beside its writer, for serving the sequenced log off
/// the writer's thread. It never loads the graph.
pub struct Log {
    connection: Connection,
}

/* === Implementations === */

impl From<ChangeRecord> for Envelope {
    fn from(record: ChangeRecord) -> Self {
        Self {
            device: record.device,
            counter: record.counter,
            hlc: record.hlc,
            at: record.at,
            actor: record.actor,
            cause: record.cause,
            edit: record.edit,
            batch: record.batch,
            op: record.op,
            server_seq: record.server_seq,
        }
    }
}

impl Store {
    /// Whether this store sequences its graph for peers.
    pub fn is_hosting(&self) -> bool {
        self.hosting
    }

    /// The latest sequence number in the log: what a host has given out, or the newest a replica has
    /// seen, including acknowledgements of its own operations.
    pub fn head(&self) -> i64 {
        self.head
    }

    /// Makes this store the graph's sequencer: every operation logged from now on gets the next
    /// sequence number in the transaction that logs it, and the operations logged before are
    /// sequenced now, in log order. Returns the head.
    pub fn start_hosting(&mut self) -> Result<i64> {
        let transaction = self.connection.transaction()?;
        let mut head = self.head;
        let unsent: Vec<i64> = {
            let mut statement = transaction.prepare("SELECT seq FROM changes WHERE server_seq IS NULL ORDER BY seq")?;
            statement.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        for seq in unsent {
            head += 1;
            transaction.execute("UPDATE changes SET server_seq = ?2 WHERE seq = ?1", params![seq, head])?;
        }
        transaction
            .execute("INSERT INTO sync_state (key, value) VALUES ('role', 'host') ON CONFLICT (key) DO UPDATE SET value = 'host'", [])?;
        transaction.commit()?;
        (self.hosting, self.head) = (true, head);
        Ok(head)
    }

    /// Stops sequencing. The sequenced log and the sharing tables stay, so hosting can start again.
    pub fn stop_hosting(&mut self) -> Result<()> {
        self.connection.execute("DELETE FROM sync_state WHERE key = 'role'", [])?;
        self.hosting = false;
        Ok(())
    }

    /// A replica's cursor: every sequenced operation up to it is in the log.
    pub fn cursor(&self) -> Result<i64> {
        Ok(self.sync_value("cursor")?.and_then(|value| value.parse().ok()).unwrap_or(0))
    }

    /// Moves the cursor forward to `cursor`; it never goes back.
    pub fn advance(&mut self, cursor: i64) -> Result<()> {
        let transaction = self.connection.transaction()?;
        advance(&transaction, cursor)?;
        transaction.commit()?;
        self.head = self.head.max(cursor);
        Ok(())
    }

    /// This replica's operations the host has not sequenced yet, oldest first: the outbox.
    pub fn unsent(&self, limit: usize) -> Result<Vec<Envelope>> {
        let mut statement =
            self.connection.prepare(&format!("SELECT {COLUMNS} FROM changes WHERE server_seq IS NULL ORDER BY seq LIMIT ?1"))?;
        let rows = statement.query_map([i64::try_from(limit).unwrap_or(i64::MAX)], envelope)?;
        collect(rows)
    }

    /// The operations that are pending relative to sequence number `seq`: unsent, or sequenced after
    /// it. A remote write at `seq` to a field one of them writes loses to it once both are applied
    /// in sequence order.
    pub fn pending_after(&self, seq: i64) -> Result<Vec<Envelope>> {
        let mut statement =
            self.connection.prepare(&format!("SELECT {COLUMNS} FROM changes WHERE server_seq IS NULL OR server_seq > ?1 ORDER BY seq"))?;
        let rows = statement.query_map([seq], envelope)?;
        collect(rows)
    }

    /// Every logged operation in the order that defines a replica's graph: the snapshot it started
    /// from, then the sequenced log, then its unsent operations in the order it made them.
    pub fn replay_order(&self) -> Result<Vec<Envelope>> {
        let mut statement =
            self.connection.prepare(&format!("SELECT {COLUMNS} FROM changes ORDER BY server_seq IS NULL, server_seq, seq"))?;
        let rows = statement.query_map([], envelope)?;
        collect(rows)
    }

    /// Records the sequence numbers the host gave this replica's operations.
    pub fn acknowledge(&mut self, acks: &[(NodeId, i64, i64)]) -> Result<()> {
        let transaction = self.connection.transaction()?;
        for (device, counter, seq) in acks {
            transaction.execute(
                "UPDATE changes SET server_seq = ?3 WHERE device = ?1 AND counter = ?2",
                params![device.to_string(), counter, seq],
            )?;
        }
        transaction.commit()?;
        // The Head Moves Only Once the Acknowledgements Are Stored.
        self.head = acks.iter().fold(self.head, |head, (_, _, seq)| head.max(*seq));
        Ok(())
    }

    /// Sequenced operations after `after`, in sequence order, at most `limit`.
    pub fn sequenced_after(&self, after: i64, limit: usize) -> Result<Vec<Envelope>> {
        sequenced_after(&self.connection, after, limit)
    }

    /// The sequence number of the operation `(device, counter)`, if it has one.
    pub fn sequence_of(&self, device: NodeId, counter: i64) -> Result<Option<i64>> {
        Ok(self
            .connection
            .query_row("SELECT server_seq FROM changes WHERE device = ?1 AND counter = ?2", params![device.to_string(), counter], |row| {
                row.get(0)
            })
            .optional()?
            .flatten())
    }

    /// Whether the log holds the operation `(device, counter)` and the host has not sequenced it yet:
    /// one of this replica's own, in its outbox.
    pub fn is_unsent(&self, device: NodeId, counter: i64) -> Result<bool> {
        Ok(self
            .connection
            .query_row(
                "SELECT 1 FROM changes WHERE device = ?1 AND counter = ?2 AND server_seq IS NULL",
                params![device.to_string(), counter],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Whether the log already holds the operation `(device, counter)`.
    pub fn contains(&self, device: NodeId, counter: i64) -> Result<bool> {
        Ok(self
            .connection
            .query_row("SELECT 1 FROM changes WHERE device = ?1 AND counter = ?2", params![device.to_string(), counter], |_| Ok(()))
            .optional()?
            .is_some())
    }

    /// Logs remote operations that change nothing in the graph, such as writes that lose to pending
    /// local ones, so the log stays complete.
    pub fn record(&mut self, remote: &[Envelope]) -> Result<()> {
        self.log_only(remote)
    }

    /// Gives an empty graph the id of the graph it is about to replicate, so derived ids such as
    /// journal pages match the host's. Refused once the graph has content or a log.
    pub fn adopt_graph_id(&mut self, id: NodeId) -> Result<()> {
        if self.graph_id == id {
            return Ok(());
        }
        let content: bool = self.connection.query_row("SELECT EXISTS (SELECT 1 FROM nodes)", [], |row| row.get(0))?;
        if content || self.last_change()? > 0 {
            return Err(crate::Error::NotEmpty);
        }
        self.connection.execute("UPDATE meta SET value = ?1 WHERE key = 'graph_id'", [id.to_string()])?;
        self.graph_id = id;
        Ok(())
    }

    /// Where the sequenced log last put `node`: the parent and order key of its latest sequenced
    /// create or place, which is where it stands once its pending moves are taken back.
    pub fn sequenced_place(&self, node: NodeId) -> Result<Option<(NodeId, String)>> {
        let payload: Option<Vec<u8>> = self
            .connection
            .query_row(
                "SELECT payload FROM changes WHERE node = ?1 AND op IN ('create', 'place') AND server_seq IS NOT NULL
                 ORDER BY server_seq DESC, seq DESC LIMIT 1",
                [node.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(payload) = payload else { return Ok(None) };
        Ok(match decode_op(&kastalia_protocol::decode(&payload)?) {
            Some(Op::Create(op)) => op.parent.map(|parent| (parent, op.order)),
            Some(Op::Place(op)) => Some((op.parent, op.order)),
            _ => None,
        })
    }

    /// One value of the sync state, such as the remote a replica follows.
    pub fn sync_value(&self, key: &str) -> Result<Option<String>> {
        Ok(self.connection.query_row("SELECT value FROM sync_state WHERE key = ?1", [key], |row| row.get(0)).optional()?)
    }

    pub fn set_sync_value(&mut self, key: &str, value: &str) -> Result<()> {
        self.connection.execute(
            "INSERT INTO sync_state (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}

impl Log {
    /// Opens the log of the graph database at `path` for reading beside its writer.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        Ok(Self { connection })
    }

    /// The latest sequence number.
    pub fn head(&self) -> Result<i64> {
        Ok(self.connection.query_row("SELECT COALESCE(MAX(server_seq), 0) FROM changes", [], |row| row.get(0))?)
    }

    /// A number that changes whenever the writer commits; cheap enough to poll.
    pub fn data_version(&self) -> Result<i64> {
        Ok(self.connection.pragma_query_value(None, "data_version", |row| row.get(0))?)
    }

    /// Sequenced operations after `after`, in sequence order, at most `limit`.
    pub fn sequenced_after(&self, after: i64, limit: usize) -> Result<Vec<Envelope>> {
        sequenced_after(&self.connection, after, limit)
    }

    /// Whether the log holds operations the host has not sequenced: a replica's outbox.
    pub fn has_unsent(&self) -> Result<bool> {
        Ok(self.connection.query_row("SELECT EXISTS (SELECT 1 FROM changes WHERE server_seq IS NULL)", [], |row| row.get(0))?)
    }
}

/* === Public Functions === */

/// Decodes a change-log payload into a domain operation; `None` for a variant this build does not
/// know or a malformed id.
pub fn decode_op(op: &proto::Op) -> Option<Op> {
    use proto::op::Op as Variant;
    let id = |text: &str| NodeId::parse(text);
    Some(match op.op.as_ref()? {
        Variant::Create(op) => Op::Create(CreateNode {
            id: id(&op.id)?,
            kind: match proto::NodeKind::try_from(op.kind).ok()? {
                proto::NodeKind::Page => Kind::Page,
                proto::NodeKind::Block => Kind::Block,
                proto::NodeKind::Unspecified => return None,
            },
            parent: match op.parent.as_str() {
                "" => None,
                parent => Some(id(parent)?),
            },
            order: op.order.clone(),
            title: op.title.clone(),
            content: op.content.clone(),
            journal: (op.journal != 0).then_some(op.journal),
        }),
        Variant::Place(op) => Op::Place(PlaceNode {
            node: id(&op.node)?,
            parent: id(&op.parent)?,
            order: op.order.clone(),
        }),
        Variant::Text(op) => Op::Text(SetText {
            node: id(&op.node)?,
            text: op.text.clone(),
        }),
        Variant::Title(op) => Op::Title(SetTitle {
            node: id(&op.node)?,
            title: op.title.clone(),
        }),
        Variant::Fold(op) => Op::Fold(SetFold {
            node: id(&op.node)?,
            collapsed: op.collapsed,
        }),
        Variant::Value(op) => Op::Value(SetValue {
            node: id(&op.node)?,
            key: op.key.clone(),
            value: match &op.value {
                Some(value) => Some(decode_property(value)?),
                None => None,
            },
        }),
        Variant::Delete(op) => Op::Delete(DeleteNode { node: id(&op.node)? }),
        Variant::Undelete(op) => Op::Undelete(UndeleteNode { node: id(&op.node)? }),
        Variant::File(op) => {
            let file = FileId(id(&op.id)?.0);
            Op::File(SetFile {
                node: id(&op.node)?,
                file,
                entry: op.file.as_ref().map(|entry| File {
                    id: file,
                    hash: entry.hash.clone(),
                    name: entry.name.clone(),
                    mime: entry.mime.clone(),
                    size: entry.size,
                }),
            })
        }
    })
}

/* === Private Functions === */

/// Moves the replica's cursor to `cursor` unless it is already past it.
pub(crate) fn advance(transaction: &Transaction<'_>, cursor: i64) -> Result<()> {
    transaction.execute(
        "INSERT INTO sync_state (key, value) VALUES ('cursor', ?1)
         ON CONFLICT (key) DO UPDATE SET value = CASE WHEN CAST(sync_state.value AS INTEGER) < CAST(excluded.value AS INTEGER)
         THEN excluded.value ELSE sync_state.value END",
        [cursor.to_string()],
    )?;
    Ok(())
}

fn sequenced_after(connection: &Connection, after: i64, limit: usize) -> Result<Vec<Envelope>> {
    let mut statement = connection.prepare(&format!("SELECT {COLUMNS} FROM changes WHERE server_seq > ?1 ORDER BY server_seq LIMIT ?2"))?;
    let rows = statement.query_map(params![after, i64::try_from(limit).unwrap_or(i64::MAX)], envelope)?;
    collect(rows)
}

/// Reads one row selected with [`COLUMNS`]; the payload is decoded by [`collect`].
fn envelope(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, Envelope, Vec<u8>)> {
    let device: String = row.get(0)?;
    Ok((
        device,
        Envelope {
            device: NodeId(0),
            counter: row.get(1)?,
            hlc: row.get(2)?,
            at: row.get(3)?,
            actor: row.get(4)?,
            cause: row.get(5)?,
            edit: row.get(6)?,
            batch: row.get(7)?,
            op: proto::Op::default(),
            server_seq: row.get(9)?,
        },
        row.get(8)?,
    ))
}

fn collect(rows: impl Iterator<Item = rusqlite::Result<(String, Envelope, Vec<u8>)>>) -> Result<Vec<Envelope>> {
    rows.map(|row| {
        let (device, mut envelope, payload) = row?;
        envelope.device = parse_id(&device)?;
        envelope.op = kastalia_protocol::decode(&payload)?;
        Ok(envelope)
    })
    .collect()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cause, Context};
    use kastalia_domain::{CreatePage, Edit, EditBlock, Graph};

    fn commit(store: &mut Store, graph: &mut Graph, edit: impl Into<Edit>) {
        let edit = edit.into();
        edit.commit_to(graph).unwrap();
        let touched = edit.touched(graph);
        let ops = edit.ops();
        store
            .sync_nodes(
                graph,
                touched,
                Context {
                    actor: "local",
                    cause: Cause::Edit,
                    edit: "test",
                    ops: &ops,
                    remote: None,
                    whole: false,
                },
            )
            .unwrap();
    }

    #[test]
    fn hosting_sequences_the_old_log_then_each_new_operation() {
        let mut store = Store::open_in_memory().unwrap();
        let mut graph = Graph::default();
        let (page, block) = (NodeId::generate(), NodeId::generate());
        commit(
            &mut store,
            &mut graph,
            CreatePage {
                page,
                title: "Notes".into(),
                journal: None,
                block,
            },
        );
        assert_eq!(store.unsent(10).unwrap().len(), 2);
        assert_eq!(store.start_hosting().unwrap(), 2);
        assert!(store.unsent(10).unwrap().is_empty());
        commit(&mut store, &mut graph, EditBlock { block, content: "hello".into() });
        assert_eq!(store.head(), 3);
        let log = store.sequenced_after(0, 10).unwrap();
        assert_eq!(log.iter().map(|envelope| envelope.server_seq).collect::<Vec<_>>(), [Some(1), Some(2), Some(3)]);
        assert!(matches!(decode_op(&log[2].op), Some(Op::Text(_))));
        assert_eq!(store.sequenced_after(2, 10).unwrap().len(), 1);
    }

    #[test]
    fn a_failed_acknowledgement_leaves_the_head_alone() {
        let mut store = Store::open_in_memory().unwrap();
        let mut graph = Graph::default();
        let (page, block) = (NodeId::generate(), NodeId::generate());
        commit(
            &mut store,
            &mut graph,
            CreatePage {
                page,
                title: "Notes".into(),
                journal: None,
                block,
            },
        );
        store
            .connection
            .execute_batch("CREATE TRIGGER full BEFORE UPDATE ON changes WHEN NEW.counter = 2 BEGIN SELECT RAISE(ABORT, 'disk full'); END")
            .unwrap();
        let device = store.device_id();
        assert!(store.acknowledge(&[(device, 1, 5), (device, 2, 6)]).is_err());
        assert_eq!(store.head(), 0);
        assert_eq!(store.sequence_of(device, 1).unwrap(), None);
        store.connection.execute_batch("DROP TRIGGER full").unwrap();
        store.acknowledge(&[(device, 1, 5), (device, 2, 6)]).unwrap();
        assert_eq!(store.head(), 6);
    }

    #[test]
    fn remote_operations_keep_their_ids_and_log_once() {
        let mut host = Store::open_in_memory().unwrap();
        let mut graph = Graph::default();
        let (page, block) = (NodeId::generate(), NodeId::generate());
        commit(
            &mut host,
            &mut graph,
            CreatePage {
                page,
                title: "Notes".into(),
                journal: None,
                block,
            },
        );
        host.start_hosting().unwrap();
        let sent = host.sequenced_after(0, 10).unwrap();

        let mut replica = Store::open_in_memory().unwrap();
        replica.record(&sent).unwrap();
        replica.record(&sent).unwrap();
        assert_eq!(replica.cursor().unwrap(), 2);
        assert!(replica.contains(sent[0].device, sent[0].counter).unwrap());
        assert!(replica.unsent(10).unwrap().is_empty());
        let logged = replica.sequenced_after(0, 10).unwrap();
        assert_eq!(logged.len(), 2);
        assert_eq!((logged[1].device, logged[1].counter, logged[1].server_seq), (sent[1].device, sent[1].counter, Some(2)));

        // A Host Gives Pushed Operations Its Own Next Numbers, and Ignores a Retried Push.
        let mut pushed = sent.clone();
        for envelope in &mut pushed {
            envelope.device = NodeId::generate();
            envelope.server_seq = None;
        }
        host.record(&pushed).unwrap();
        host.record(&pushed).unwrap();
        assert_eq!(host.head(), 4);
    }

    #[test]
    fn acknowledgements_and_pending_operations() {
        let mut store = Store::open_in_memory().unwrap();
        let mut graph = Graph::default();
        let (page, block) = (NodeId::generate(), NodeId::generate());
        commit(
            &mut store,
            &mut graph,
            CreatePage {
                page,
                title: "Notes".into(),
                journal: None,
                block,
            },
        );
        let unsent = store.unsent(10).unwrap();
        store.acknowledge(&[(unsent[0].device, unsent[0].counter, 7)]).unwrap();
        assert_eq!(store.unsent(10).unwrap().len(), 1);
        assert_eq!(store.pending_after(6).unwrap().len(), 2);
        assert_eq!(store.pending_after(7).unwrap().len(), 1);
        store.advance(7).unwrap();
        store.advance(3).unwrap();
        assert_eq!(store.cursor().unwrap(), 7);
    }
}
