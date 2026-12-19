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
const COLUMNS: &str = "c.device,c.counter,c.hlc,c.at,c.actor,c.cause,c.edit,c.batch,c.payload";
const OUTBOX: &str = "FROM changes c WHERE c.provisional=0 AND NOT EXISTS
    (SELECT 1 FROM sync_acks a WHERE a.link=1 AND a.device=c.device AND a.counter=c.counter)
    AND NOT EXISTS (SELECT 1 FROM sync_refusals r WHERE r.link=1 AND r.device=c.device AND r.counter=c.counter)
    AND NOT EXISTS (SELECT 1 FROM sync_state WHERE key='role' AND value='host')";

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
        transaction.execute(
            "INSERT INTO host_receipts(device,counter)
            SELECT device,counter FROM changes c WHERE provisional=0 AND NOT EXISTS
            (SELECT 1 FROM host_receipts h WHERE h.device=c.device AND h.counter=c.counter) ORDER BY seq",
            [],
        )?;
        let head = host_head(&transaction)?;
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
        self.head = link_head(&self.connection)?;
        Ok(())
    }

    /// A replica's cursor: every sequenced operation up to it is in the log.
    pub fn cursor(&self) -> Result<i64> {
        Ok(self.connection.query_row("SELECT cursor FROM sync_links WHERE link=1", [], |r| r.get(0))?)
    }

    pub fn unsent(&self, limit: usize) -> Result<Vec<Envelope>> {
        self.unsent_after(0, limit).map(|(ops, _)| ops)
    }

    /// Continue one pass over the outbox even if an earlier push received partial acks.
    pub fn unsent_after(&self, after: i64, limit: usize) -> Result<(Vec<Envelope>, i64)> {
        let mut statement = self.connection.prepare(&format!("SELECT {COLUMNS},NULL,seq {OUTBOX} AND seq>?1 ORDER BY seq LIMIT ?2"))?;
        let mut last = after;
        let ops = collect(statement.query_map(params![after, i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
            last = row.get(10)?;
            envelope(row)
        })?)?;
        Ok((ops, last))
    }

    /// Records the sequence numbers the host gave this replica's operations.
    pub fn acknowledge(&mut self, acks: &[(NodeId, i64, i64)]) -> Result<()> {
        let transaction = self.connection.transaction()?;
        for (device, counter, seq) in acks {
            if !transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM changes WHERE device=?1 AND counter=?2)",
                params![device.to_string(), counter],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(crate::Error::Conflict(*device, *counter));
            }
            validate_receipt(&transaction, *device, *counter, *seq)?;
            receipt(&transaction, *device, *counter, *seq)?;
        }
        transaction.commit()?;
        // The Head Moves Only Once the Acknowledgements Are Stored.
        self.head = acks.iter().fold(self.head, |head, (_, _, seq)| head.max(*seq));
        Ok(())
    }

    /// Sequenced operations after `after`, in sequence order, at most `limit`.
    pub fn sequenced_after(&self, after: i64, limit: usize) -> Result<Vec<Envelope>> {
        sequenced_after(&self.connection, after, limit, self.hosting)
    }

    /// The receipt for `(device, counter)` on this store's active log, if any.
    pub fn sequence_of(&self, device: NodeId, counter: i64) -> Result<Option<i64>> {
        let sql = if self.hosting {
            "SELECT server_seq FROM host_receipts WHERE device=?1 AND counter=?2"
        } else {
            "SELECT server_seq FROM sync_acks WHERE link=1 AND device=?1 AND counter=?2"
        };
        Ok(self.connection.query_row(sql, params![device.to_string(), counter], |row| row.get(0)).optional()?)
    }

    pub fn is_unsent(&self, device: NodeId, counter: i64) -> Result<bool> {
        Ok(!self.hosting && self.contains(device, counter)? && self.sequence_of(device, counter)?.is_none())
    }

    /// Whether the log already holds the operation `(device, counter)`.
    pub fn contains(&self, device: NodeId, counter: i64) -> Result<bool> {
        Ok(self
            .connection
            .query_row("SELECT 1 FROM changes WHERE device = ?1 AND counter = ?2", params![device.to_string(), counter], |_| Ok(()))
            .optional()?
            .is_some())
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
        self.connection.execute("UPDATE sync_links SET graph=?1", [id.to_string()])?;
        self.graph_id = id;
        Ok(())
    }

    /// One value of the sync state, such as the remote a replica follows.
    pub fn sync_value(&self, key: &str) -> Result<Option<String>> {
        if let Some(column) = link_column(key) {
            return Ok(self
                .connection
                .query_row(&format!("SELECT nullif({column},'') FROM sync_links WHERE link=1"), [], |row| row.get(0))?);
        }
        Ok(self.connection.query_row("SELECT value FROM sync_state WHERE key = ?1", [key], |row| row.get(0)).optional()?)
    }

    pub fn set_sync_value(&mut self, key: &str, value: &str) -> Result<()> {
        if let Some(column) = link_column(key) {
            self.connection.execute(&format!("UPDATE sync_links SET {column}=?1 WHERE link=1"), [value])?;
            return Ok(());
        }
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
        host_head(&self.connection)
    }

    /// A number that changes whenever the writer commits; cheap enough to poll.
    pub fn data_version(&self) -> Result<i64> {
        Ok(self.connection.pragma_query_value(None, "data_version", |row| row.get(0))?)
    }

    /// Sequenced operations after `after`, in sequence order, at most `limit`.
    pub fn sequenced_after(&self, after: i64, limit: usize) -> Result<Vec<Envelope>> {
        sequenced_after(&self.connection, after, limit, true)
    }

    /// Whether the log holds operations the host has not sequenced: a replica's outbox.
    pub fn has_unsent(&self) -> Result<bool> {
        Ok(self.connection.query_row(&format!("SELECT EXISTS (SELECT 1 {OUTBOX})"), [], |row| row.get(0))?)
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

fn link_column(key: &str) -> Option<&'static str> {
    match key {
        "remote_server" => Some("server"),
        "remote_host_name" => Some("host_name"),
        "remote_role" => Some("role"),
        _ => None,
    }
}

pub(crate) fn host_head(connection: &Connection) -> Result<i64> {
    Ok(connection.query_row("SELECT coalesce(max(server_seq),0) FROM host_receipts", [], |r| r.get(0))?)
}

pub(crate) fn link_head(connection: &Connection) -> Result<i64> {
    Ok(connection.query_row("SELECT coalesce(max(server_seq),0) FROM sync_acks WHERE link=1", [], |r| r.get(0))?)
}

/// A receipt fixes both the identity and the sequence within this log generation.
pub(crate) fn validate_receipt(db: &Connection, device: NodeId, counter: i64, seq: i64) -> Result<()> {
    if seq <= 0
        || db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_acks WHERE link=1 AND device=?1 AND counter=?2 AND server_seq<>?3)
             OR EXISTS(SELECT 1 FROM sync_acks WHERE link=1 AND server_seq=?3 AND (device<>?1 OR counter<>?2))",
            params![device.to_string(), counter, seq],
            |row| row.get::<_, bool>(0),
        )?
    {
        return Err(crate::Error::Conflict(device, counter));
    }
    Ok(())
}

pub(crate) fn receipt(tx: &Transaction<'_>, device: NodeId, counter: i64, seq: i64) -> Result<()> {
    tx.execute(
        "INSERT INTO sync_acks VALUES(1,?1,?2,?3) ON CONFLICT(link,device,counter) DO NOTHING",
        params![device.to_string(), counter, seq],
    )?;
    Ok(())
}

pub(crate) fn contiguous(connection: &Connection, received: &std::collections::BTreeSet<i64>) -> Result<i64> {
    let mut cursor: i64 = connection.query_row("SELECT cursor FROM sync_links WHERE link=1", [], |r| r.get(0))?;
    let mut known = connection.prepare("SELECT EXISTS(SELECT 1 FROM sync_acks WHERE link=1 AND server_seq=?1)")?;
    while let Some(next) = cursor.checked_add(1) {
        if !received.contains(&next) && !known.query_row([next], |r| r.get::<_, bool>(0))? {
            break;
        }
        cursor = next;
    }
    Ok(cursor)
}

pub(crate) fn due(connection: &Connection, limit: i64) -> Result<Vec<Envelope>> {
    let mut statement = connection.prepare(&format!("SELECT {COLUMNS},NULL FROM deferred c WHERE hlc<=?1 ORDER BY hlc"))?;
    collect(statement.query_map([limit], envelope)?)
}

fn sequenced_after(connection: &Connection, after: i64, limit: usize, host: bool) -> Result<Vec<Envelope>> {
    let source = if host { "host_receipts r WHERE" } else { "sync_acks r WHERE r.link=1 AND" };
    let mut statement = connection.prepare(&format!(
        "SELECT {COLUMNS},r.server_seq FROM changes c JOIN {source}
        c.device=r.device AND c.counter=r.counter AND r.server_seq>?1 ORDER BY r.server_seq LIMIT ?2"
    ))?;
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

    impl Store {
        fn record_for_test(&mut self, rows: &[Envelope]) {
            let batch = self.prepare_remote(rows, crate::store::now()).unwrap();
            let graph = self.merge().projection().graph;
            self.persist(&graph, &batch).unwrap();
        }
    }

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
            .execute_batch(
                "CREATE TRIGGER full BEFORE INSERT ON sync_acks WHEN NEW.counter = 2 BEGIN SELECT RAISE(ABORT, 'disk full'); END",
            )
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
        replica.record_for_test(&sent);
        replica.record_for_test(&sent);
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
        host.record_for_test(&pushed);
        host.record_for_test(&pushed);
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
        assert_eq!(store.sequence_of(unsent[0].device, unsent[0].counter).unwrap(), Some(7));
        assert!(store.acknowledge(&[(unsent[0].device, unsent[0].counter, 8)]).is_err());
        assert!(store.acknowledge(&[(unsent[1].device, unsent[1].counter, 7)]).is_err());
        assert_eq!(store.head(), 7);
        assert_eq!(store.cursor().unwrap(), 0, "a push ack cannot bridge a gap");
        store.record_for_test(&[Envelope { server_seq: Some(1), ..unsent[1].clone() }]);
        assert_eq!(store.cursor().unwrap(), 1);
    }
}
