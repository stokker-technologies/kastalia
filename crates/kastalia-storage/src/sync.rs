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
use std::collections::BTreeMap;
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

/// What the link to this device's own server, which shares the graph from here, is called in place of
/// an address, since the server's port changes from run to run.
pub const THIS_DEVICE: &str = "this-device";

/// The columns [`envelope`] reads, in its order.
const COLUMNS: &str = "c.device,c.counter,c.hlc,c.at,c.actor,c.cause,c.edit,c.batch,c.payload";
const PENDING: &str = "FROM changes c WHERE c.provisional=0 AND NOT EXISTS
    (SELECT 1 FROM sync_acks a WHERE a.link=?1 AND a.device=c.device AND a.counter=c.counter)
    AND NOT EXISTS (SELECT 1 FROM sync_state WHERE key='role' AND value='host')";
const ELIGIBLE: &str = "AND NOT EXISTS (SELECT 1 FROM sync_refusals r WHERE r.link=?1
    AND r.device=c.device AND r.counter=c.counter AND (r.retry_at IS NULL OR r.retry_at>?2))";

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
    pending: BTreeMap<i64, Pending>,
}

/// Only these inclusive ranges and rows appended after through can still need sending.
/// A parked operation stays in its own range even if years of later writes are acknowledged.
#[derive(Default)]
struct Pending {
    epoch: i64,
    through: i64,
    ranges: Vec<(i64, i64)>,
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
    /// Deferred writes always need their bytes. Only linked graphs and hosts also retain originals for relay.
    pub fn retained_blobs(&self) -> Result<std::collections::HashSet<String>> {
        let mut stmt = self.connection.prepare(
            // Deferred envelopes have no op column. A File oneof starts with the protobuf
            // length-delimited field 9 tag (0x4a).
            "SELECT payload FROM changes WHERE ?1 AND provisional=0 AND
             (op='file' OR (op IN ('text','create') AND instr(payload,CAST('blob:' AS BLOB))>0))
             UNION ALL SELECT payload FROM deferred WHERE substr(payload,1,1)=x'4a' OR instr(payload,CAST('blob:' AS BLOB))>0",
        )?;
        let mut rows = stmt.query([self.is_hosting() || self.has_links()?])?;
        let mut hashes = std::collections::HashSet::new();
        while let Some(row) = rows.next()? {
            let op = kastalia_protocol::decode(&row.get::<_, Vec<u8>>(0)?)?;
            hashes.extend(blob_hashes(&op));
        }
        Ok(hashes)
    }

    /// Whether this store sequences its graph for peers.
    pub fn is_hosting(&self) -> bool {
        self.hosting
    }

    /// The head of this store's own receipt log.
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
        self.head = 0;
        Ok(())
    }

    /// Reconcile the registry as a set. A disconnected row keeps its receipts for
    /// rejoining, and its id is never reused by a different account. The link to this device's own
    /// server is not the registry's, so it stays as it is.
    pub fn reconcile_links(&mut self, entries: &[(&str, &str)]) -> Result<Vec<i64>> {
        let tx = self.connection.transaction()?;
        let mut links = Vec::new();
        for &(server, account) in entries {
            let unique = entries.iter().all(|&(url, other)| url != server || other == account);
            links.push(bind(&tx, self.graph_id, server, account, unique)?);
        }
        let active = {
            let mut query = tx.prepare("SELECT link FROM sync_links WHERE server NOT IN ('',?1) AND status<>'disconnected'")?;
            query.query_map([THIS_DEVICE], |r| r.get::<_, i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for id in active {
            if !links.contains(&id) {
                tx.execute("UPDATE sync_links SET status='disconnected' WHERE link=?1", [id])?;
            }
        }
        tx.commit()?;
        Ok(links)
    }

    /// The graph's end-to-end encryption keys this replica holds, by epoch. They live beside the
    /// plaintext graph they open, never on a server.
    pub fn graph_keys(&self) -> Result<Vec<(u32, Vec<u8>)>> {
        let mut query = self.connection.prepare("SELECT key, value FROM sync_state WHERE key LIKE 'graph_key:%'")?;
        let rows = query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut keys = Vec::new();
        for row in rows {
            let (name, value) = row?;
            let epoch = name.strip_prefix("graph_key:").and_then(|epoch| epoch.parse().ok());
            if let (Some(epoch), Some(bytes)) = (epoch, from_hex(&value)) {
                keys.push((epoch, bytes));
            }
        }
        keys.sort_by_key(|(epoch, _)| *epoch);
        Ok(keys)
    }

    /// What this replica remembers about the graph's owner and members on the server of `link`.
    pub fn pin(&self, link: i64) -> Result<Option<Vec<u8>>> {
        let value: Option<String> = self
            .connection
            .query_row("SELECT value FROM sync_state WHERE key = ?1", [format!("pin/{link}")], |row| row.get(0))
            .optional()?;
        Ok(value.and_then(|value| from_hex(&value)))
    }

    pub fn set_pin(&mut self, link: i64, pin: &[u8]) -> Result<()> {
        self.connection.execute(
            "INSERT INTO sync_state (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![format!("pin/{link}"), to_hex(pin)],
        )?;
        Ok(())
    }

    /// Keeps graph keys this replica learned. A held epoch keeps its first key.
    pub fn add_graph_keys(&mut self, keys: &[(u32, Vec<u8>)]) -> Result<()> {
        let tx = self.connection.transaction()?;
        for (epoch, key) in keys {
            tx.execute(
                "INSERT OR IGNORE INTO sync_state (key, value) VALUES (?1, ?2)",
                params![format!("graph_key:{epoch}"), to_hex(key)],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Local graphs are writable. Replicas need an active link with a confirmed editing role.
    pub fn can_edit_project(&self) -> Result<bool> {
        let mut roles = self.connection.prepare("SELECT role FROM sync_links WHERE server<>'' AND status<>'disconnected'")?;
        let mut found = false;
        for role in roles.query_map([], |row| row.get::<_, String>(0))? {
            found = true;
            if crate::Role::parse(&role?).is_some_and(crate::Role::can_edit) {
                return Ok(true);
            }
        }
        Ok(!found)
    }

    pub fn has_links(&self) -> Result<bool> {
        Ok(self
            .connection
            .query_row("SELECT EXISTS(SELECT 1 FROM sync_links WHERE server<>'' AND status<>'disconnected')", [], |r| r.get(0))?)
    }

    /// Join or publish a single destination without touching the other links.
    pub fn add_link(&mut self, server: &str, account: &str) -> Result<i64> {
        let tx = self.connection.transaction()?;
        let link = bind(&tx, self.graph_id, server, account, false)?;
        tx.commit()?;
        Ok(link)
    }

    /// Whether this device's own server shares the graph.
    pub fn is_shared_here(&self) -> Result<bool> {
        let query = "SELECT EXISTS(SELECT 1 FROM sync_links WHERE server=?1 AND status<>'disconnected')";
        Ok(self.connection.query_row(query, [THIS_DEVICE], |r| r.get(0))?)
    }

    /// Links the graph to this device's own server as `account`. What was remembered of its members
    /// goes: the server is this device, and may have started over.
    pub fn share_here(&mut self, account: &str) -> Result<i64> {
        let link = self.add_link(THIS_DEVICE, account)?;
        self.connection.execute("DELETE FROM sync_state WHERE key=?1", [format!("pin/{link}")])?;
        Ok(link)
    }

    /// Stops following this device's own server. The link keeps its receipts for sharing again.
    pub fn stop_sharing_here(&mut self) -> Result<()> {
        self.connection.execute("UPDATE sync_links SET status='disconnected' WHERE server=?1", [THIS_DEVICE])?;
        Ok(())
    }

    pub fn link_role(&self, link: i64) -> Result<String> {
        Ok(self.connection.query_row("SELECT role FROM sync_links WHERE link=?1", [link], |r| r.get(0))?)
    }

    pub fn matches_link(&self, link: i64, account: &str) -> Result<bool> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_links WHERE link=?1 AND account=?2 AND graph=?3 AND status<>'disconnected')",
            params![link, account, self.graph_id.to_string()],
            |r| r.get(0),
        )?)
    }

    pub fn generation(&self, link: i64) -> Result<String> {
        Ok(self.connection.query_row("SELECT generation FROM sync_links WHERE link=?1", [link], |r| r.get(0))?)
    }

    /// A restored host can reuse receipt numbers. Forget only the affected link's
    /// receipts, keeping originals and the private snapshot until its cut is reached.
    pub fn connected(&mut self, link: i64, generation: &str, head: i64, role: &str, name: &str) -> Result<bool> {
        let tx = self.connection.transaction()?;
        let reset: bool = tx.query_row(
            "SELECT (generation<>'' AND generation<>?2) OR cursor>?3
                OR EXISTS (SELECT 1 FROM sync_acks WHERE link=?1 AND server_seq>?3)
             FROM sync_links WHERE link=?1",
            params![link, generation, head],
            |row| row.get(0),
        )?;
        if reset {
            forget_receipts(&tx, link)?;
        }
        tx.execute(
            "UPDATE sync_links SET generation=?2,role=?3,host_name=?4 WHERE link=?1
            AND (generation<>?2 OR role<>?3 OR host_name<>?4)",
            params![link, generation, role, name],
        )?;
        tx.commit()?;
        Ok(reset)
    }

    /// The last operation received without a gap before it, as `(device, counter, seq)`. `None` before
    /// the first one, or when it came with a snapshot and so has no receipt.
    pub fn last_receipt(&self, link: i64) -> Result<Option<(NodeId, i64, i64)>> {
        let found: Option<(String, i64, i64)> = self
            .connection
            .query_row(
                "SELECT a.device,a.counter,a.server_seq FROM sync_links l JOIN sync_acks a ON a.link=l.link AND a.server_seq=l.cursor
                 WHERE l.link=?1",
                [link],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        Ok(found.and_then(|(device, counter, seq)| Some((NodeId::parse(&device)?, counter, seq))))
    }

    /// Starts the link over: it reads the host's log from the start and offers what is missing there.
    pub fn forget_receipts(&mut self, link: i64) -> Result<()> {
        let tx = self.connection.transaction()?;
        forget_receipts(&tx, link)?;
        tx.commit()?;
        Ok(())
    }

    /// Keep a receipt watermark even when the last operation of a pull was withheld.
    pub fn wait_for_blobs(&mut self, link: i64, through: i64) -> Result<()> {
        self.connection.execute(
            "INSERT INTO sync_state(key,value) VALUES('blob_wait/'||?1,?2)
             ON CONFLICT(key) DO UPDATE SET value=?2 WHERE CAST(value AS INTEGER)<?2",
            params![link, through],
        )?;
        Ok(())
    }

    pub fn awaiting_blobs(&self) -> Result<bool> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_links l JOIN sync_state s ON s.key='blob_wait/'||l.link
             WHERE l.status<>'disconnected' AND l.cursor<CAST(s.value AS INTEGER))",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn local_counter(&self) -> i64 {
        self.counter
    }

    /// Identity of the current attachment operation, including a detach.
    pub fn file_version(&self, file: FileId) -> Option<(NodeId, i64)> {
        self.merge.ledger().get(&kastalia_domain::merge::Field::File(file)).map(|v| (v.device, v.counter))
    }

    /// Follow the winning file's observed predecessors. An old or unknown predecessor
    /// cannot prove that a local publication was incorporated.
    pub fn observed_file(&self, file: FileId, local: i64) -> Result<bool> {
        let Some(v) = self.merge.ledger().get(&kastalia_domain::merge::Field::File(file)) else { return Ok(false) };
        let (mut device, mut counter) = (v.device, v.counter);
        let mut query = self.connection.prepare("SELECT edit FROM changes WHERE device=?1 AND counter=?2")?;
        // Bound work on an untrusted log, including cycles in supplied edit names.
        for _ in 0..128 {
            if device == self.device && counter == local {
                return Ok(true);
            }
            let Some(edit) = query.query_row(params![device.to_string(), counter], |row| row.get::<_, String>(0)).optional()? else {
                break;
            };
            let Some((id, n)) = predecessor(&edit) else { break };
            (device, counter) = (id, n);
        }
        Ok(false)
    }

    pub fn cursor(&self, link: i64) -> Result<i64> {
        Ok(self.connection.query_row("SELECT cursor FROM sync_links WHERE link=?1", [link], |r| r.get(0))?)
    }

    pub fn link_head(&self, link: i64) -> Result<i64> {
        Ok(self.connection.query_row("SELECT coalesce(max(server_seq),0) FROM sync_acks WHERE link=?1", [link], |r| r.get(0))?)
    }

    pub fn unsent(&self, link: i64, limit: usize) -> Result<Vec<Envelope>> {
        outbox(&self.connection, link, 0, i64::MAX, limit).map(|(ops, _)| ops)
    }

    pub fn park(&mut self, link: i64, refusals: &[(NodeId, i64, String)], retry_at: i64) -> Result<()> {
        let tx = self.connection.transaction()?;
        for (device, counter, reason) in refusals {
            tx.execute(
                "INSERT OR REPLACE INTO sync_refusals SELECT ?1,?2,?3,?4,?5 WHERE NOT EXISTS
                (SELECT 1 FROM sync_acks WHERE link=?1 AND device=?2 AND counter=?3)",
                params![link, device.to_string(), counter, reason, retry_at],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Records the sequence numbers the host gave this replica's operations.
    pub fn acknowledge(&mut self, link: i64, acks: &[(NodeId, i64, i64)]) -> Result<()> {
        let transaction = self.connection.transaction()?;
        for (device, counter, seq) in acks {
            if !transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM changes WHERE device=?1 AND counter=?2)",
                params![device.to_string(), counter],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(crate::Error::Conflict(*device, *counter));
            }
            validate_receipt(&transaction, link, *device, *counter, *seq)?;
            receipt(&transaction, link, *device, *counter, *seq)?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// None selects the host's own receipt log.
    pub fn sequenced_after(&self, link: Option<i64>, after: i64, limit: usize) -> Result<Vec<Envelope>> {
        sequenced_after(&self.connection, after, limit, link)
    }

    pub fn sequence_of(&self, link: Option<i64>, device: NodeId, counter: i64) -> Result<Option<i64>> {
        let sql = if link.is_none() {
            "SELECT server_seq FROM host_receipts WHERE device=?1 AND counter=?2 AND ?3 IS NULL"
        } else {
            "SELECT server_seq FROM sync_acks WHERE link=?3 AND device=?1 AND counter=?2"
        };
        Ok(self.connection.query_row(sql, params![device.to_string(), counter, link], |r| r.get(0)).optional()?)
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
}

fn bind(tx: &Transaction<'_>, graph: NodeId, server: &str, account: &str, migrate: bool) -> Result<i64> {
    let graph = graph.to_string();
    let found = tx
        .query_row(
            "SELECT link FROM sync_links WHERE graph=?1 AND server=?2 AND
        (account=?3 OR (?4 AND account='')) ORDER BY account=?3 DESC LIMIT 1",
            params![graph, server, account, migrate],
            |r| r.get::<_, i64>(0),
        )
        .optional()?;
    if let Some(link) = found {
        tx.execute(
            "UPDATE sync_links SET account=?2,status='' WHERE link=?1 AND (account<>?2 OR status='disconnected')",
            params![link, account],
        )?;
        return Ok(link);
    }
    tx.execute("INSERT INTO sync_links(graph,server,account) VALUES(?1,?2,?3)", params![graph, server, account])?;
    Ok(tx.last_insert_rowid())
}

fn forget_receipts(tx: &Transaction<'_>, link: i64) -> Result<()> {
    tx.execute("DELETE FROM sync_acks WHERE link=?1", [link])?;
    tx.execute("DELETE FROM sync_refusals WHERE link=?1", [link])?;
    tx.execute("UPDATE sync_links SET cursor=0 WHERE link=?1", [link])?;
    tx.execute("DELETE FROM sync_state WHERE key='blob_wait/'||?1", [link])?;
    // Invalidate live WAL readers even when the head rolled back under the same generation.
    tx.execute(
        "INSERT INTO sync_state VALUES('outbox/'||?1,'1')
                ON CONFLICT(key) DO UPDATE SET value=value+1",
        [link],
    )?;
    Ok(())
}

fn outbox(db: &Connection, link: i64, after: i64, through: i64, limit: usize) -> Result<(Vec<Envelope>, i64)> {
    let mut stmt = db.prepare(&format!("SELECT {COLUMNS},NULL,seq {PENDING} {ELIGIBLE} AND seq>?3 AND seq<=?5 ORDER BY seq LIMIT ?4"))?;
    let mut last = after;
    let ops =
        collect(stmt.query_map(params![link, crate::store::now(), after, i64::try_from(limit).unwrap_or(i64::MAX), through], |row| {
            last = row.get(10)?;
            envelope(row)
        })?)?;
    Ok((ops, last))
}

impl Pending {
    fn windows(&self, after: i64) -> impl Iterator<Item = (i64, i64)> + '_ {
        let start = self.ranges.partition_point(|&(_, end)| end <= after);
        self.ranges[start..]
            .iter()
            .map(|&(first, last)| (first - 1, last))
            .chain(std::iter::once((self.through, i64::MAX)))
            .map(move |(low, high)| (after.max(low), high))
    }
}

fn epoch(db: &Connection, link: i64) -> Result<i64> {
    Ok(db.query_row("SELECT coalesce((SELECT CAST(value AS INTEGER) FROM sync_state WHERE key='outbox/'||?1),0)", [link], |r| r.get(0))?)
}

/// Relationship of a winning attachment to a local publication.
pub enum FileHistory {
    Observed,
    Concurrent(Option<String>),
    Unknown,
}

fn predecessor(edit: &str) -> Option<(NodeId, i64)> {
    let (device, counter) = edit.strip_prefix("typst/")?.split_once('/')?;
    Some((NodeId::parse(device)?, counter.parse().ok()?))
}

impl Log {
    /// Opens the log of the graph database at `path` for reading beside its writer.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        Ok(Self { connection, pending: BTreeMap::new() })
    }

    /// Find the last common attachment when two writers have already published.
    /// Follow only predecessors of this file and bound traversal of untrusted logs.
    pub fn file_history(&self, file: FileId, local: (NodeId, i64), winner: (NodeId, i64)) -> Result<FileHistory> {
        let mut query = self.connection.prepare("SELECT edit,payload FROM changes WHERE device=?1 AND counter=?2 AND op='file'")?;
        let mut seen = BTreeMap::<_, Option<String>>::new();
        for start in [winner, local] {
            let mut current = start;
            let mut reached_root = false;
            for _ in 0..128 {
                if start == winner && current == local {
                    return Ok(FileHistory::Observed);
                }
                if let Some(hash) = seen.get(&current) {
                    return Ok(if start == winner { FileHistory::Unknown } else { FileHistory::Concurrent(hash.clone()) });
                }
                let Some((edit, payload)) = query
                    .query_row(params![current.0.to_string(), current.1], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)))
                    .optional()?
                else {
                    return Ok(FileHistory::Unknown);
                };
                let Some(Op::File(set)) = decode_op(&kastalia_protocol::decode(&payload)?) else { return Ok(FileHistory::Unknown) };
                if set.file != file {
                    return Ok(FileHistory::Unknown);
                }
                if start == winner {
                    seen.insert(current, set.entry.map(|f| f.hash));
                }
                if edit == "typst" {
                    reached_root = true;
                    break;
                }
                let Some(parent) = predecessor(&edit) else { return Ok(FileHistory::Unknown) };
                current = parent;
            }
            if !reached_root {
                return Ok(FileHistory::Unknown);
            }
        }
        Ok(FileHistory::Concurrent(None))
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
        sequenced_after(&self.connection, after, limit, None)
    }

    pub fn unsent_after(&self, link: i64, after: i64, limit: usize) -> Result<(Vec<Envelope>, i64)> {
        let tx = self.connection.unchecked_transaction()?;
        let epoch = epoch(&tx, link)?;
        let empty = Pending::default();
        let known = self.pending.get(&link).filter(|p| p.epoch == epoch).unwrap_or(&empty);
        let mut page = Vec::new();
        let mut last = after;
        for (low, high) in known.windows(after) {
            let (rows, end) = outbox(&tx, link, low, high, limit - page.len())?;
            if !rows.is_empty() {
                last = end;
                page.extend(rows);
            }
            if page.len() == limit {
                break;
            }
        }
        Ok((page, last))
    }

    pub fn pending(&mut self, link: i64) -> Result<i64> {
        // Establish a single WAL snapshot before reading the upper bound. A concurrent
        // append will be picked up by the next scan even if it arrives during this one.
        let tx = self.connection.transaction()?;
        let epoch = epoch(&tx, link)?;
        // While hosting, the outbox is suppressed, not acknowledged.
        if tx.query_row("SELECT EXISTS(SELECT 1 FROM sync_state WHERE key='role' AND value='host')", [], |r| r.get::<_, bool>(0))? {
            return Ok(0);
        }
        let through = tx.query_row("SELECT coalesce(max(seq),0) FROM changes", [], |r| r.get(0))?;
        let empty = Pending::default();
        let known = self.pending.get(&link).filter(|p| p.epoch == epoch).unwrap_or(&empty);
        let mut next = Pending { epoch, through, ranges: Vec::new() };
        let mut query = tx.prepare(&format!("SELECT seq {PENDING} AND seq>?2 AND seq<=?3 ORDER BY seq"))?;
        let mut count = 0;
        for (low, high) in known.windows(0) {
            if low >= through {
                break;
            }
            let mut rows = query.query(params![link, low, high])?;
            while let Some(row) = rows.next()? {
                let seq: i64 = row.get(0)?;
                count += 1;
                if let Some((_, end)) = next.ranges.last_mut()
                    && *end == seq - 1
                {
                    *end = seq;
                } else {
                    next.ranges.push((seq, seq));
                }
            }
        }
        self.pending.insert(link, next);
        Ok(count)
    }

    /// How many changes `account` on `server` does not have yet; none when the graph never followed
    /// it.
    pub fn pending_for(&mut self, server: &str, account: &str) -> Result<i64> {
        let link = self
            .connection
            .query_row("SELECT link FROM sync_links WHERE server=?1 AND account=?2", [server, account], |row| row.get(0))
            .optional()?;
        link.map_or(Ok(0), |link| self.pending(link))
    }

    /// What the replica remembers about the graph's owner and members for `account` on `server`.
    pub fn pin_for(&self, server: &str, account: &str) -> Result<Option<Vec<u8>>> {
        let query = "SELECT s.value FROM sync_links l JOIN sync_state s ON s.key = 'pin/' || l.link WHERE l.server = ?1 AND l.account = ?2";
        let value: Option<String> = self.connection.query_row(query, [server, account], |row| row.get(0)).optional()?;
        Ok(value.and_then(|value| from_hex(&value)))
    }

    pub fn refusal(&self, link: i64) -> Result<Option<String>> {
        Ok(self.connection.query_row("SELECT reason FROM sync_refusals WHERE link=?1 LIMIT 1", [link], |r| r.get(0)).optional()?)
    }

    pub fn generation(&self) -> Result<String> {
        Ok(self.connection.query_row("SELECT value FROM meta WHERE key='device_id'", [], |r| r.get(0))?)
    }
}

/* === Public Functions === */

/// File puts and inline drawing references share the same byte transfer path.
pub fn blob_hashes(op: &proto::Op) -> Vec<String> {
    use proto::op::Op as Variant;
    let text = match &op.op {
        Some(Variant::File(put)) => return put.file.iter().map(|f| f.hash.clone()).collect(),
        Some(Variant::Text(t)) => &t.text,
        Some(Variant::Create(c)) => &c.content,
        _ => return Vec::new(),
    };
    kastalia_domain::markup::blob_refs(text).map(str::to_owned).collect()
}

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

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    (0..text.len()).step_by(2).map(|at| text.get(at..at + 2).and_then(|pair| u8::from_str_radix(pair, 16).ok())).collect()
}

pub(crate) fn host_head(connection: &Connection) -> Result<i64> {
    Ok(connection.query_row("SELECT coalesce(max(server_seq),0) FROM host_receipts", [], |r| r.get(0))?)
}

/// A receipt fixes both the identity and the sequence within this log generation.
pub(crate) fn validate_receipt(db: &Connection, link: i64, device: NodeId, counter: i64, seq: i64) -> Result<()> {
    if seq <= 0
        || db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_acks WHERE link=?4 AND device=?1 AND counter=?2 AND server_seq<>?3)
             OR EXISTS(SELECT 1 FROM sync_acks WHERE link=?4 AND server_seq=?3 AND (device<>?1 OR counter<>?2))",
            params![device.to_string(), counter, seq, link],
            |row| row.get::<_, bool>(0),
        )?
    {
        return Err(crate::Error::Conflict(device, counter));
    }
    Ok(())
}

pub(crate) fn receipt(tx: &Transaction<'_>, link: i64, device: NodeId, counter: i64, seq: i64) -> Result<()> {
    tx.execute("DELETE FROM sync_refusals WHERE link=?1 AND device=?2 AND counter=?3", params![link, device.to_string(), counter])?;
    tx.execute(
        "INSERT INTO sync_acks VALUES(?4,?1,?2,?3) ON CONFLICT(link,device,counter) DO NOTHING",
        params![device.to_string(), counter, seq, link],
    )?;
    Ok(())
}

pub(crate) fn snapshot_cut(connection: &Connection, link: i64) -> Result<i64> {
    Ok(connection.query_row("SELECT snapshot_cut FROM sync_links WHERE link=?1", [link], |r| r.get(0))?)
}

pub(crate) fn contiguous(connection: &Connection, link: i64, received: &std::collections::BTreeSet<i64>) -> Result<i64> {
    let mut cursor: i64 = connection.query_row("SELECT cursor FROM sync_links WHERE link=?1", [link], |r| r.get(0))?;
    let mut known = connection.prepare("SELECT EXISTS(SELECT 1 FROM sync_acks WHERE link=?2 AND server_seq=?1)")?;
    while let Some(next) = cursor.checked_add(1) {
        if !received.contains(&next) && !known.query_row([next, link], |r| r.get::<_, bool>(0))? {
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

fn sequenced_after(connection: &Connection, after: i64, limit: usize, link: Option<i64>) -> Result<Vec<Envelope>> {
    let source = if link.is_none() { "host_receipts r WHERE ?3 IS NULL AND" } else { "sync_acks r WHERE r.link=?3 AND" };
    let mut statement = connection.prepare(&format!(
        "SELECT {COLUMNS},r.server_seq FROM changes c JOIN {source}
        c.device=r.device AND c.counter=r.counter AND r.server_seq>?1 ORDER BY r.server_seq LIMIT ?2"
    ))?;
    let rows = statement.query_map(params![after, i64::try_from(limit).unwrap_or(i64::MAX), link], envelope)?;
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
            let batch = self.prepare_remote(Some(1), rows, crate::store::now()).unwrap();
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
        assert_eq!(store.unsent(1, 10).unwrap().len(), 2);
        assert_eq!(store.start_hosting().unwrap(), 2);
        assert!(store.unsent(1, 10).unwrap().is_empty());
        commit(&mut store, &mut graph, EditBlock { block, content: "hello".into() });
        assert_eq!(store.head(), 3);
        let log = store.sequenced_after((!store.is_hosting()).then_some(1), 0, 10).unwrap();
        assert_eq!(log.iter().map(|envelope| envelope.server_seq).collect::<Vec<_>>(), [Some(1), Some(2), Some(3)]);
        assert!(matches!(decode_op(&log[2].op), Some(Op::Text(_))));
        assert_eq!(store.sequenced_after((!store.is_hosting()).then_some(1), 2, 10).unwrap().len(), 1);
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
        assert!(store.acknowledge(1, &[(device, 1, 5), (device, 2, 6)]).is_err());
        assert_eq!(store.link_head(1).unwrap(), 0);
        assert_eq!(store.sequence_of(Some(1), device, 1).unwrap(), None);
        store.connection.execute_batch("DROP TRIGGER full").unwrap();
        store.acknowledge(1, &[(device, 1, 5), (device, 2, 6)]).unwrap();
        assert_eq!(store.link_head(1).unwrap(), 6);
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
        let sent = host.sequenced_after(None, 0, 10).unwrap();

        let mut replica = Store::open_in_memory().unwrap();
        replica.record_for_test(&sent);
        replica.record_for_test(&sent);
        assert_eq!(replica.cursor(1).unwrap(), 2);
        assert!(replica.contains(sent[0].device, sent[0].counter).unwrap());
        assert!(replica.unsent(1, 10).unwrap().is_empty());
        let logged = replica.sequenced_after(Some(1), 0, 10).unwrap();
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
    fn settled_outbox_skips_history_and_resets_only_one_link() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let mut store = Store::open(&path).unwrap();
        let a = store.add_link("first", "account").unwrap();
        let b = store.add_link("second", "account").unwrap();
        store.connected(a, "first", 0, "editor", "old").unwrap();
        let mut graph = Graph::default();
        let block = NodeId::generate();
        commit(
            &mut store,
            &mut graph,
            CreatePage {
                page: NodeId::generate(),
                title: "Notes".into(),
                journal: None,
                block,
            },
        );
        for i in 0..100 {
            commit(&mut store, &mut graph, EditBlock { block, content: i.to_string() });
        }
        let rows = store.unsent(a, 1000).unwrap();
        let receipts: Vec<_> = rows.iter().enumerate().map(|(i, e)| (e.device, e.counter, i as i64 + 1)).collect();
        let mut log = Log::open(&path).unwrap();
        assert_eq!(log.pending(a).unwrap(), 102);
        store.acknowledge(a, &receipts[1..]).unwrap();
        store.acknowledge(b, &receipts).unwrap();
        assert_eq!(log.pending(a).unwrap(), 1);
        // Both the count and the outbox revisit just the hole and the unseen suffix.
        assert_eq!(log.pending[&a].windows(0).collect::<Vec<_>>(), [(0, 1), (102, i64::MAX)]);
        assert_eq!(log.pending(b).unwrap(), 0);
        store.acknowledge(a, &receipts[..1]).unwrap();
        assert_eq!(log.pending(a).unwrap(), 0);
        assert_eq!(log.pending[&a].windows(0).collect::<Vec<_>>(), [(102, i64::MAX)]);
        commit(&mut store, &mut graph, EditBlock { block, content: "latest".into() });
        assert_eq!(log.pending(a).unwrap(), 1);
        assert_eq!(log.unsent_after(a, 0, 10).unwrap().1, 103);
        assert!(store.connected(a, "first", 1, "editor", "restored").unwrap());
        assert_eq!(log.unsent_after(a, 0, 10).unwrap().1, 10);
        assert_eq!(log.pending(a).unwrap(), 103);
        assert_eq!(log.pending(b).unwrap(), 1);
        assert_eq!(Log::open(&path).unwrap().pending(a).unwrap(), 103);
        let last = store.unsent(b, 1).unwrap().remove(0);
        store.park(b, &[(last.device, last.counter, "wait".into())], i64::MAX).unwrap();
        assert!(store.connected(b, "second", 0, "editor", "new").unwrap());
        assert!(log.refusal(b).unwrap().is_none());
        assert_eq!(log.pending(b).unwrap(), 103);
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
        let unsent = store.unsent(1, 10).unwrap();
        store.acknowledge(1, &[(unsent[0].device, unsent[0].counter, 7)]).unwrap();
        assert_eq!(store.unsent(1, 10).unwrap().len(), 1);
        assert_eq!(store.sequence_of(Some(1), unsent[0].device, unsent[0].counter).unwrap(), Some(7));
        assert!(store.acknowledge(1, &[(unsent[0].device, unsent[0].counter, 8)]).is_err());
        assert!(store.acknowledge(1, &[(unsent[1].device, unsent[1].counter, 7)]).is_err());
        assert_eq!(store.link_head(1).unwrap(), 7);
        assert_eq!(store.cursor(1).unwrap(), 0, "a push ack cannot bridge a gap");
        store.record_for_test(&[Envelope { server_seq: Some(1), ..unsent[1].clone() }]);
        assert_eq!(store.cursor(1).unwrap(), 1);
    }
}
