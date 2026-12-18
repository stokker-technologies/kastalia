/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Loads the graph from SQLite and writes back only the nodes that changed since the last write, with
// one change-log row per field-level operation in the same transaction.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

// Third Party Imports
use prost::Message;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params};

// Local Imports
use crate::error::{Error, Result};
use crate::layout::{GraphLayout, OpenOutcome};
use crate::schema;
use crate::sync::Envelope;
use kastalia_domain::markup::{ReferenceKind, normalize, references};
use kastalia_domain::task::Clock as TimeLog;
use kastalia_domain::{File, FileId, Graph, Kind, Node, NodeId, Op, Property, PropertyKind, Stamp};
use kastalia_protocol::model::v1 as proto;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The SQLite graph store. It writes the rows of the nodes a change names, with the change's
/// operations, and keeps no copy of the graph: the graph it loads goes to its owner, such as a
/// workspace, through [`Store::take_graph`], or stays here for a read-only store.
pub struct Store {
    pub(crate) connection: Connection,

    /// The graph as loaded, until an owner takes it.
    graph: Graph,
    pub(crate) graph_id: NodeId,
    pub(crate) device: NodeId,
    counter: i64,
    hlc: i64,

    /// Whether this store sequences the graph for its peers; see [`Store::start_hosting`].
    pub(crate) hosting: bool,

    /// The latest sequence number in the log.
    pub(crate) head: i64,

    /// When each node was created and last written, from its row; a page's includes its blocks.
    stamps: HashMap<NodeId, Stamp>,

    /// How the database opened: current, upgraded from an older schema, or read as it is.
    outcome: OpenOutcome,
}

/// Who made a change, why, and the operations it performed, for the change log.
#[derive(Clone, Copy, Debug)]
pub struct Context<'a> {
    /// `local` for the desktop user, or `agent:<name>` for an agent.
    pub actor: &'a str,
    pub cause: Cause,

    /// The edit's snake-case name for an edit cause, or empty.
    pub edit: &'a str,

    /// The field-level operations, logged one row each.
    pub ops: &'a [Op],

    /// Operations that came from another replica, logged with their own ids and clocks in place of
    /// `ops`. Some may not be in `ops`, because a pending local write to the same field wins.
    pub remote: Option<&'a [Envelope]>,

    /// Rewrite every row of each node, because `ops` do not say which changed, as for a rebase or a
    /// catch-up after a failed write. Otherwise a node's property and file rows are rewritten only
    /// when an operation sets them, and its blocks' pages only when it moves.
    pub whole: bool,
}

/// One row of the change log, decoded.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangeRecord {
    pub seq: i64,
    pub at: i64,
    pub device: NodeId,
    pub counter: i64,
    pub hlc: i64,
    pub actor: String,
    pub cause: String,
    pub edit: String,

    /// The counter of the first operation of the same commit.
    pub batch: i64,

    pub op: proto::Op,

    /// The host's sequence number, `None` until the operation is sequenced.
    pub server_seq: Option<i64>,
}

/* === Enums === */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Edit,
    Undo,
    Redo,
}

/* === Traits === */

/* === Implementations === */

impl Cause {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Edit => "edit",
            Self::Undo => "undo",
            Self::Redo => "redo",
        }
    }
}

impl Store {
    /// Opens or creates the graph database at `path`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::with(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::with(Connection::open_in_memory()?)
    }

    /// Opens the graph database at `path` for reading only, beside a writer such as the desktop app.
    /// WAL lets it read whole transactions while the writer works, and [`Store::reload`] catches up
    /// with them. A read-only store never migrates, so a database at another schema version is
    /// refused: opening it once for writing brings it up to date.
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        let found = schema::classify(&connection)?;
        if found != schema::VERSION {
            return Err(Error::NeedsMigration { found, supported: schema::VERSION });
        }
        Self::load(connection, OpenOutcome::Current)
    }

    fn with(mut connection: Connection) -> Result<Self> {
        let outcome = schema::migrate(&mut connection)?;
        claim_device(&connection)?;
        Self::load(connection, outcome)
    }

    fn load(connection: Connection, outcome: OpenOutcome) -> Result<Self> {
        let meta =
            |key: &str| -> Result<String> { Ok(connection.query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| row.get(0))?) };
        let graph_id = parse_id(&meta("graph_id")?)?;
        let device = parse_id(&meta("device_id")?)?;
        let counter = meta("counter")?.parse().unwrap_or(0);
        let hlc = meta("hlc")?.parse().unwrap_or(0);
        let hosting = connection
            .query_row("SELECT value FROM sync_state WHERE key = 'role'", [], |row| row.get::<_, String>(0))
            .is_ok_and(|role| role == "host");
        let head = connection.query_row("SELECT COALESCE(MAX(server_seq), 0) FROM changes", [], |row| row.get(0))?;
        let mut store = Self {
            connection,
            graph: Graph::default(),
            graph_id,
            device,
            counter,
            hlc,
            hosting,
            head,
            outcome,
            stamps: HashMap::new(),
        };
        store.graph = store.read()?;
        store.stamps = store.read_stamps()?;
        Ok(store)
    }

    /// The database as a Harmos storage layout: its format, how this open went and the fingerprint
    /// of its schema now. Reads the schema once per call, so opening a store costs nothing extra.
    pub fn layout(&self) -> Result<GraphLayout> {
        GraphLayout::read(&self.connection, self.outcome.clone())
    }

    /// A number that changes whenever another connection commits to the database, from SQLite's
    /// `data_version`. Cheap enough to poll.
    pub fn data_version(&self) -> Result<i64> {
        Ok(self.connection.pragma_query_value(None, "data_version", |row| row.get(0))?)
    }

    /// Reads the graph again from the database, for a store that only reads while another
    /// connection writes. Returns the graph as now stored.
    pub fn reload(&mut self) -> Result<&Graph> {
        self.graph = self.read()?;
        self.stamps = self.read_stamps()?;
        Ok(&self.graph)
    }

    /// Hands the graph as loaded to its owner, such as a workspace, which keeps it from then on; the
    /// store keeps none.
    pub fn take_graph(&mut self) -> Graph {
        std::mem::take(&mut self.graph)
    }

    /// Reads the whole graph from the database again, for an owner that lost its own copy.
    pub fn read_graph(&self) -> Result<Graph> {
        self.read()
    }

    /// The sequence number of the latest change-log row, or 0 when the log is empty.
    pub fn last_change(&self) -> Result<i64> {
        Ok(self.connection.query_row("SELECT COALESCE(MAX(seq), 0) FROM changes", [], |row| row.get(0))?)
    }

    /// The graph as loaded or last reloaded; empty once [`Store::take_graph`] gave it away.
    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    /// When `id` was created and last changed, in Unix milliseconds. A page counts as changed when
    /// any of its blocks is written. A node this store has not written reads as zero.
    pub fn stamp(&self, id: NodeId) -> Stamp {
        self.stamps.get(&id).copied().unwrap_or_default()
    }

    /// The graph's id, the same on every device that holds it.
    pub fn graph_id(&self) -> NodeId {
        self.graph_id
    }

    /// This device's id, the first half of every operation id it writes.
    pub fn device_id(&self) -> NodeId {
        self.device
    }

    /// Writes every node of `graph`, live and deleted, with all their rows, and the context's
    /// operations to the change log, in one SQLite transaction, as when filling a new database.
    /// Returns how many nodes it wrote.
    pub fn sync(&mut self, graph: &Graph, context: Context<'_>) -> Result<usize> {
        let ids: Vec<NodeId> = graph.nodes.keys().chain(graph.tombstones.keys()).copied().collect();
        self.sync_nodes(graph, ids, Context { whole: true, ..context })
    }

    /// Writes the rows of `ids` as `graph` holds them, and the context's operations to the change
    /// log, in one SQLite transaction; a node `graph` no longer holds loses its rows. `ids` must name
    /// every node the change created, changed, deleted or undeleted, so an edit costs what it
    /// touched rather than the whole graph. Returns how many nodes it wrote.
    pub fn sync_nodes(&mut self, graph: &Graph, ids: impl IntoIterator<Item = NodeId>, context: Context<'_>) -> Result<usize> {
        let at = now();
        let ids: BTreeSet<NodeId> = ids.into_iter().collect();
        let named = |wanted: fn(&Op) -> bool| -> BTreeSet<NodeId> { context.ops.iter().filter(|op| wanted(op)).map(Op::node).collect() };
        let (valued, filed, placed) =
            (named(|op| matches!(op, Op::Value(_))), named(|op| matches!(op, Op::File(_))), named(|op| matches!(op, Op::Place(_))));
        let transaction = self.connection.transaction()?;
        let mut written = Vec::new();
        for id in ids {
            let current = graph.node(id).map(|node| (node, false)).or_else(|| graph.tombstone(id).map(|node| (node, true)));
            let Some((node, deleted)) = current else {
                // A Node Gone From the Graph, Such as an Undone Create, Loses Its Rows; Its Page Is Read First, for Its Stamp.
                let page = stored_page(&transaction, id)?;
                if transaction.execute("DELETE FROM nodes WHERE id = ?1", [id.to_string()])? > 0 {
                    written.push((id, page));
                }
                continue;
            };
            // A Block That Moved to Another Page Takes Its Descendants Along.
            let page = graph.page_of(id);
            if node.kind == Kind::Block
                && (context.whole || placed.contains(&id))
                && stored_page(&transaction, id)?.is_some_and(|stored| Some(stored) != page)
            {
                let page = page.map(|page| page.to_string());
                for descendant in graph.subtree(id).into_iter().skip(1) {
                    transaction.execute("UPDATE blocks SET page = ?2 WHERE id = ?1", params![descendant.to_string(), page])?;
                }
            }
            let root = deleted.then(|| deleted_with(graph, id));
            let rows = Rows {
                properties: context.whole || valued.contains(&id),
                files: context.whole || filed.contains(&id),
            };
            write(&transaction, graph, id, node, root, rows, at)?;
            written.push((id, page));
        }
        let mut clock = Clock {
            counter: self.counter,
            hlc: self.hlc,
            head: self.head,
            hosting: self.hosting,
        };
        log(&transaction, self.device, &mut clock, context, at)?;
        transaction.commit()?;
        (self.counter, self.hlc, self.head) = (clock.counter, clock.hlc, clock.head);
        let changed = written.len();
        for (id, page) in written {
            if graph.node(id).is_none() {
                self.stamps.remove(&id);
            } else {
                let created = match id.created_ms() {
                    0 => at,
                    ms => ms,
                };
                let stamp = self.stamps.entry(id).or_insert(Stamp { created_at: created, updated_at: at });
                stamp.updated_at = stamp.updated_at.max(at);
            }
            if let Some(stamp) = page.filter(|page| *page != id).and_then(|page| self.stamps.get_mut(&page)) {
                stamp.updated_at = stamp.updated_at.max(at);
            }
        }
        Ok(changed)
    }

    /// Logs remote operations without writing any node, in one transaction.
    pub(crate) fn log_only(&mut self, remote: &[Envelope]) -> Result<()> {
        let transaction = self.connection.transaction()?;
        let mut clock = Clock {
            counter: self.counter,
            hlc: self.hlc,
            head: self.head,
            hosting: self.hosting,
        };
        log_remote(&transaction, &mut clock, remote, now())?;
        transaction.commit()?;
        (self.counter, self.hlc, self.head) = (clock.counter, clock.hlc, clock.head);
        Ok(())
    }

    /// Change-log rows after `seq`, oldest first; pass 0 for the whole log.
    pub fn changes_since(&self, seq: i64) -> Result<Vec<ChangeRecord>> {
        self.changes_after(seq, usize::MAX)
    }

    /// At most `limit` change-log rows after `seq`, oldest first: one page of the log, so a reader
    /// that follows it never holds more than a page. The next page starts after the last row's `seq`.
    pub fn changes_after(&self, seq: i64, limit: usize) -> Result<Vec<ChangeRecord>> {
        let mut statement = self.connection.prepare(
            "SELECT seq, at, device, counter, hlc, actor, cause, edit, batch, payload, server_seq FROM changes WHERE seq > ?1
             ORDER BY seq LIMIT ?2",
        )?;
        let mut rows = statement.query(params![seq, i64::try_from(limit).unwrap_or(i64::MAX)])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let payload: Vec<u8> = row.get(9)?;
            out.push(ChangeRecord {
                seq: row.get(0)?,
                at: row.get(1)?,
                device: parse_id(&row.get::<_, String>(2)?)?,
                counter: row.get(3)?,
                hlc: row.get(4)?,
                actor: row.get(5)?,
                cause: row.get(6)?,
                edit: row.get(7)?,
                batch: row.get(8)?,
                op: kastalia_protocol::decode(&payload)?,
                server_seq: row.get(10)?,
            });
        }
        Ok(out)
    }

    fn read(&self) -> Result<Graph> {
        let mut graph = Graph::default();
        let mut deleted_with: BTreeMap<NodeId, Option<String>> = BTreeMap::new();
        let mut statement = self.connection.prepare(
            "SELECT pages.id, title, journal_day, deleted_at IS NOT NULL, deleted_with FROM pages JOIN nodes ON nodes.id = pages.id",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let id = parse_id(&row.get::<_, String>(0)?)?;
            let node = Node::page(row.get::<_, String>(1)?, row.get(2)?);
            if row.get(3)? {
                deleted_with.insert(id, row.get(4)?);
                graph.tombstones.insert(id, node);
            } else {
                graph.nodes.insert(id, node);
            }
        }

        let mut ordered = Vec::new();
        let mut statement = self.connection.prepare(
            "SELECT blocks.id, parent, order_key, content, collapsed, deleted_at IS NOT NULL, deleted_with
             FROM blocks JOIN nodes ON nodes.id = blocks.id",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let id = parse_id(&row.get::<_, String>(0)?)?;
            let parent = parse_id(&row.get::<_, String>(1)?)?;
            let node = Node {
                order: row.get(2)?,
                collapsed: row.get(4)?,
                ..Node::block(parent, row.get::<_, String>(3)?)
            };
            ordered.push((node.order.clone(), id));
            if row.get(5)? {
                deleted_with.insert(id, row.get(6)?);
                graph.tombstones.insert(id, node);
            } else {
                graph.nodes.insert(id, node);
            }
        }
        ordered.sort();
        for (_, id) in ordered {
            let parent = graph.nodes.get(&id).or_else(|| graph.tombstones.get(&id)).and_then(|node| node.parent);
            let Some(parent) = parent else { continue };
            // A Live Block Hangs Under Its Live Parent; a Tombstone Only Under the Parent Deleted With It.
            let attach = match deleted_with.get(&id) {
                None => graph.nodes.contains_key(&parent),
                Some(root) => {
                    root.as_deref() != Some(id.to_string().as_str()) && deleted_with.get(&parent).is_some_and(|parent| parent == root)
                }
            };
            if !attach {
                continue;
            }
            if let Some(parent) = graph.nodes.get_mut(&parent).or_else(|| graph.tombstones.get_mut(&parent)) {
                parent.children.push(id);
            }
        }

        let mut statement = self.connection.prepare("SELECT node, key, member, value FROM properties WHERE value IS NOT NULL")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let id = parse_id(&row.get::<_, String>(0)?)?;
            let value: Vec<u8> = row.get(3)?;
            let property = decode_property(&kastalia_protocol::decode(&value)?);
            let key = property_key(&row.get::<_, String>(1)?, &row.get::<_, String>(2)?);
            if let (Some(node), Some(property)) = (graph.nodes.get_mut(&id).or_else(|| graph.tombstones.get_mut(&id)), property) {
                node.properties.insert(key, property);
            }
        }

        let mut statement =
            self.connection.prepare("SELECT id, node, hash, name, mime, size FROM files WHERE deleted_at IS NULL ORDER BY id")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let file = File {
                id: FileId(parse_id(&row.get::<_, String>(0)?)?.0),
                hash: row.get(2)?,
                name: row.get(3)?,
                mime: row.get(4)?,
                size: u64::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
            };
            let id = parse_id(&row.get::<_, String>(1)?)?;
            if let Some(node) = graph.nodes.get_mut(&id).or_else(|| graph.tombstones.get_mut(&id)) {
                node.put_file(file);
            }
        }
        Ok(graph)
    }

    /// Every live node's creation and change times, pages rolled up over their blocks.
    fn read_stamps(&self) -> Result<HashMap<NodeId, Stamp>> {
        let mut stamps = HashMap::new();
        let mut statement = self.connection.prepare("SELECT id, created_at, updated_at FROM nodes WHERE deleted_at IS NULL")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let stamp = Stamp {
                created_at: row.get(1)?,
                updated_at: row.get(2)?,
            };
            stamps.insert(parse_id(&row.get::<_, String>(0)?)?, stamp);
        }
        // Deleted Blocks Count Too: Deleting One Changes Its Page.
        let mut statement = self.connection.prepare(
            "SELECT blocks.page, MAX(nodes.updated_at) FROM blocks JOIN nodes ON nodes.id = blocks.id WHERE blocks.page IS NOT NULL GROUP BY blocks.page",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let Some(page) = NodeId::parse(&row.get::<_, String>(0)?) else { continue };
            if let Some(stamp) = stamps.get_mut(&page) {
                stamp.updated_at = stamp.updated_at.max(row.get(1)?);
            }
        }
        Ok(stamps)
    }

    /// The node ids of live blocks referencing `title`, read from the stored reference index.
    pub fn referencing(&self, title: &str) -> Result<Vec<NodeId>> {
        let mut statement = self.connection.prepare("SELECT DISTINCT source FROM refs WHERE target_name = ?1 ORDER BY source")?;
        let ids = statement.query_map([normalize(title)], |row| row.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
        ids.iter().map(|id| parse_id(id)).collect()
    }

    /// The stored title of a live page, for checks that read SQLite directly.
    pub fn title(&self, id: NodeId) -> Result<Option<String>> {
        Ok(self
            .connection
            .query_row(
                "SELECT title FROM pages JOIN nodes ON nodes.id = pages.id WHERE pages.id = ?1 AND deleted_at IS NULL",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()?)
    }
}

/* === Public Functions === */

/// Encodes a domain property as the stored protobuf value. Text that fails to parse as its kind is
/// kept as text, so nothing typed is lost.
pub fn encode_property(property: &Property) -> proto::PropertyValue {
    use proto::property_value::Value;
    let text = || Value::Text(property.value.clone());
    let value = match property.kind {
        PropertyKind::Text => text(),
        PropertyKind::Number => property.value.trim().parse().map_or_else(|_| text(), Value::Number),
        PropertyKind::Checkbox => Value::Checkbox(property.value.trim() == "true"),
        PropertyKind::Date => parse_date(&property.value).map_or_else(text, Value::Date),
        PropertyKind::Node => NodeId::parse(property.value.trim()).map_or_else(text, |id| Value::Node(id.to_string())),
        PropertyKind::Clock => TimeLog::parse(&property.value).map_or_else(text, |clock| {
            Value::Clock(proto::Clock {
                start_ms: clock.start,
                end_ms: clock.end.unwrap_or_default(),
                principal: clock.principal,
            })
        }),
    };
    proto::PropertyValue { value: Some(value) }
}

/// Decodes a stored protobuf value; `None` for a variant this build does not know.
pub fn decode_property(value: &proto::PropertyValue) -> Option<Property> {
    use proto::property_value::Value;
    let (kind, value) = match value.value.as_ref()? {
        Value::Text(text) => (PropertyKind::Text, text.clone()),
        Value::Number(number) => (PropertyKind::Number, number.to_string()),
        Value::Checkbox(checked) => (PropertyKind::Checkbox, checked.to_string()),
        Value::Date(date) => (PropertyKind::Date, format!("{:04}-{:02}-{:02}", date.year, date.month, date.day)),
        Value::Node(id) => (PropertyKind::Node, id.clone()),
        Value::Clock(clock) => {
            let end = (clock.end_ms != 0).then_some(clock.end_ms);
            (
                PropertyKind::Clock,
                TimeLog {
                    start: clock.start_ms,
                    end,
                    principal: clock.principal.clone(),
                }
                .to_text(),
            )
        }
    };
    Some(Property { kind, value })
}

/// Encodes a domain operation as the change log's protobuf payload.
pub fn encode_op(op: &Op) -> proto::Op {
    use proto::op::Op as Variant;
    let id = |id: NodeId| id.to_string();
    let variant = match op {
        Op::Create(op) => Variant::Create(proto::CreateNode {
            id: id(op.id),
            kind: node_kind(op.kind) as i32,
            parent: op.parent.map(id).unwrap_or_default(),
            order: op.order.clone(),
            title: op.title.clone(),
            content: op.content.clone(),
            journal: op.journal.unwrap_or_default(),
        }),
        Op::Place(op) => Variant::Place(proto::PlaceNode {
            node: id(op.node),
            parent: id(op.parent),
            order: op.order.clone(),
        }),
        Op::Text(op) => Variant::Text(proto::SetText { node: id(op.node), text: op.text.clone() }),
        Op::Title(op) => Variant::Title(proto::SetTitle {
            node: id(op.node),
            title: op.title.clone(),
        }),
        Op::Fold(op) => Variant::Fold(proto::SetFold {
            node: id(op.node),
            collapsed: op.collapsed,
        }),
        Op::Value(op) => Variant::Value(proto::SetValue {
            node: id(op.node),
            key: op.key.clone(),
            value: op.value.as_ref().map(encode_property),
        }),
        Op::Delete(op) => Variant::Delete(proto::DeleteNode { node: id(op.node) }),
        Op::Undelete(op) => Variant::Undelete(proto::UndeleteNode { node: id(op.node) }),
        Op::File(op) => Variant::File(proto::SetFile {
            node: id(op.node),
            id: op.file.to_string(),
            file: op.entry.as_ref().map(|entry| proto::FileEntry {
                hash: entry.hash.clone(),
                name: entry.name.clone(),
                mime: entry.mime.clone(),
                size: entry.size,
            }),
        }),
    };
    proto::Op { op: Some(variant) }
}

/* === Private Functions === */

/// Gives the database a device id of its own once it is another file than the one its device id
/// was made for: a copied graph folder, a backup put back, or a folder another machine synced.
/// Operation ids are `(device, counter)`, and both live in the file, so without this two copies
/// would write the same ids and the host would drop the second copy's operations as duplicates.
/// The file is told apart by [`file_identity`], recorded in `meta` as `device_file`; a database
/// that never recorded one keeps its device id and records it now.
fn claim_device(connection: &Connection) -> Result<()> {
    let Some(identity) = connection.path().filter(|path| !path.is_empty()).and_then(|path| file_identity(Path::new(path))) else {
        return Ok(());
    };
    let recorded: Option<String> =
        connection.query_row("SELECT value FROM meta WHERE key = 'device_file'", [], |row| row.get(0)).optional()?;
    if recorded.as_deref() == Some(identity.as_str()) {
        return Ok(());
    }
    if recorded.is_some() {
        connection.execute("UPDATE meta SET value = ?1 WHERE key = 'device_id'", [NodeId::generate().to_string()])?;
    }
    connection.execute(
        "INSERT INTO meta (key, value) VALUES ('device_file', ?1) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [identity],
    )?;
    Ok(())
}

/// What tells one database file from a copy of it: the file's device and inode on Unix, and its
/// path and creation time elsewhere. A copy, a restore or a sync by another machine is a new file,
/// while edits, WAL checkpoints and reopening keep the same one.
fn file_identity(path: &Path) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(format!("unix:{}:{}", metadata.dev(), metadata.ino()))
    }
    #[cfg(not(unix))]
    {
        let created = metadata.created().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos();
        Some(format!("{}:{created}", std::fs::canonicalize(path).ok()?.display()))
    }
}

/// Rewrites a node's file rows. Rows no longer attached stay as tombstones, like removed properties.
fn write_files(transaction: &Transaction<'_>, key: &str, node: &Node, at: i64) -> Result<()> {
    transaction.execute("UPDATE files SET deleted_at = ?2 WHERE node = ?1 AND deleted_at IS NULL", params![key, at])?;
    for file in &node.files {
        transaction.execute(
            "INSERT INTO files (id, node, hash, name, mime, size, created_at, deleted_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL)
             ON CONFLICT (id) DO UPDATE SET node = excluded.node, hash = excluded.hash, name = excluded.name, mime = excluded.mime,
             size = excluded.size, deleted_at = NULL",
            params![file.id.to_string(), key, file.hash, file.name, file.mime, i64::try_from(file.size).unwrap_or(i64::MAX), at],
        )?;
    }
    Ok(())
}

/// The counters a commit advances: the device's operation counter and clock, and the log's latest
/// sequence number.
struct Clock {
    counter: i64,
    hlc: i64,
    head: i64,
    hosting: bool,
}

/// Appends one change-log row per operation, numbering them with this device's counter and
/// stamping them with the hybrid logical clock, and stores both in `meta`. A host also gives each
/// row its sequence number. Remote operations keep their own ids and clocks, and move this device's
/// clock past theirs.
fn log(transaction: &Transaction<'_>, device: NodeId, clock: &mut Clock, context: Context<'_>, at: i64) -> Result<()> {
    if let Some(remote) = context.remote {
        return log_remote(transaction, clock, remote, at);
    }
    if context.ops.is_empty() {
        return Ok(());
    }
    let device = device.to_string();
    let batch = clock.counter + 1;
    for op in context.ops {
        clock.counter += 1;
        // The Clock's High Bits Are Milliseconds and Its Low 16 Bits Count Within One; It Never Goes Back.
        clock.hlc = (at << 16).max(clock.hlc + 1);
        let server_seq = clock.hosting.then(|| {
            clock.head += 1;
            clock.head
        });
        transaction.execute(
            "INSERT INTO changes (device, counter, hlc, at, actor, cause, edit, batch, node, op, payload, server_seq)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                device,
                clock.counter,
                clock.hlc,
                at,
                context.actor,
                context.cause.as_str(),
                context.edit,
                batch,
                op.node().to_string(),
                op.name(),
                encode_op(op).encode_to_vec(),
                server_seq
            ],
        )?;
    }
    save_clock(transaction, clock)
}

/// Logs operations from other replicas once each, by their ids. A host sequences them; a replica
/// keeps the host's numbers and moves its cursor past them.
fn log_remote(transaction: &Transaction<'_>, clock: &mut Clock, remote: &[Envelope], at: i64) -> Result<()> {
    let mut cursor = None;
    for envelope in remote {
        let server_seq = match clock.hosting {
            true => Some(clock.head + 1),
            false => envelope.server_seq,
        };
        let (node, name) = crate::sync::decode_op(&envelope.op).map_or((String::new(), "unknown"), |op| (op.node().to_string(), op.name()));
        let inserted = transaction.execute(
            "INSERT OR IGNORE INTO changes (device, counter, hlc, at, actor, cause, edit, batch, node, op, payload, server_seq)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                envelope.device.to_string(),
                envelope.counter,
                envelope.hlc,
                if envelope.at > 0 { envelope.at } else { at },
                envelope.actor,
                envelope.cause,
                envelope.edit,
                envelope.batch,
                node,
                name,
                envelope.op.encode_to_vec(),
                server_seq
            ],
        )?;
        match (clock.hosting, server_seq) {
            (true, _) if inserted > 0 => clock.head += 1,
            (true, _) | (false, None) => {}
            (false, Some(seq)) => {
                clock.head = clock.head.max(seq);
                cursor = Some(cursor.unwrap_or(0).max(seq));
            }
        }
        clock.hlc = clock.hlc.max(envelope.hlc);
    }
    if let Some(cursor) = cursor.filter(|_| !clock.hosting) {
        crate::sync::advance(transaction, cursor)?;
    }
    save_clock(transaction, clock)
}

fn save_clock(transaction: &Transaction<'_>, clock: &Clock) -> Result<()> {
    transaction.execute(
        "UPDATE meta SET value = CASE key WHEN 'counter' THEN ?1 ELSE ?2 END WHERE key IN ('counter', 'hlc')",
        params![clock.counter.to_string(), clock.hlc.to_string()],
    )?;
    Ok(())
}

/// Which of a node's side rows a write rewrites besides its node and page or block row.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rows {
    pub(crate) properties: bool,
    pub(crate) files: bool,
}

/// The page a stored block row belongs to, or the page itself for a page row; `None` when the node
/// has no row.
fn stored_page(transaction: &Transaction<'_>, id: NodeId) -> Result<Option<NodeId>> {
    let key = id.to_string();
    let page: Option<Option<String>> = transaction
        .query_row("SELECT page FROM blocks WHERE id = ?1 UNION ALL SELECT id FROM pages WHERE id = ?1 LIMIT 1", [&key], |row| row.get(0))
        .optional()?;
    Ok(page.flatten().and_then(|page| NodeId::parse(&page)))
}

/// The root of the deletion a tombstone belongs to: the highest tombstoned ancestor that still
/// lists it among its children.
fn deleted_with(graph: &Graph, id: NodeId) -> NodeId {
    let mut root = id;
    while let Some(parent) = graph.tombstone(root).and_then(|node| node.parent)
        && graph.tombstone(parent).is_some_and(|node| node.children.contains(&root))
    {
        root = parent;
    }
    root
}

/// Writes one node's rows: the node, its page or block row, its properties and its references. A
/// tombstone keeps its rows, marked deleted with the root of its deletion, and loses its references.
pub(crate) fn write(
    transaction: &Transaction<'_>, graph: &Graph, id: NodeId, node: &Node, deleted: Option<NodeId>, rows: Rows, at: i64,
) -> Result<()> {
    let key = id.to_string();
    let created = match id.created_ms() {
        0 => at,
        ms => ms,
    };
    let kind = match node.kind {
        Kind::Page => "page",
        Kind::Block => "block",
    };
    transaction.execute(
        "INSERT INTO nodes (id, kind, created_at, updated_at, deleted_at, deleted_with) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (id) DO UPDATE SET kind = excluded.kind, updated_at = excluded.updated_at,
         deleted_at = CASE WHEN excluded.deleted_at IS NULL THEN NULL ELSE coalesce(nodes.deleted_at, excluded.deleted_at) END,
         deleted_with = excluded.deleted_with",
        params![key, kind, created, at, deleted.map(|_| at), deleted.map(|root| root.to_string())],
    )?;
    match node.kind {
        Kind::Page => {
            transaction.execute("DELETE FROM blocks WHERE id = ?1", [&key])?;
            transaction.execute(
                "INSERT INTO pages (id, title, name, journal_day) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (id) DO UPDATE SET title = excluded.title, name = excluded.name, journal_day = excluded.journal_day",
                params![key, node.title, normalize(&node.title), node.journal],
            )?;
        }
        Kind::Block => {
            transaction.execute("DELETE FROM pages WHERE id = ?1", [&key])?;
            transaction.execute(
                "INSERT INTO blocks (id, page, parent, order_key, content, collapsed) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (id) DO UPDATE SET page = coalesce(excluded.page, blocks.page), parent = excluded.parent,
                 order_key = excluded.order_key, content = excluded.content, collapsed = excluded.collapsed",
                params![
                    key,
                    graph.page_of(id).map(|page| page.to_string()),
                    node.parent.map(|parent| parent.to_string()).unwrap_or_default(),
                    node.order,
                    node.content,
                    node.collapsed
                ],
            )?;
        }
    }
    if rows.properties {
        write_properties(transaction, &key, node)?;
    }
    if rows.files {
        write_files(transaction, &key, node, at)?;
    }
    transaction.execute("DELETE FROM refs WHERE source = ?1", [&key])?;
    if deleted.is_some() {
        return Ok(());
    }
    for (index, reference) in references(&node.content).into_iter().enumerate() {
        let kind = match reference.kind {
            ReferenceKind::Link => "link",
            ReferenceKind::Tag => "tag",
        };
        transaction.execute(
            "INSERT INTO refs (source, position, target_name, kind) VALUES (?1, ?2, ?3, ?4)",
            params![key, i64::try_from(index).unwrap_or(i64::MAX), normalize(&reference.title), kind],
        )?;
    }
    Ok(())
}

/// Brings a node's property rows in line with its properties, touching only the rows that changed.
///
/// A newer build may store a value this build cannot decode, such as a new `PropertyValue` variant,
/// or a known variant with fields this build does not know. [`Store`] leaves such values out of the
/// graph, so the node's properties never mention them. Rewriting every row would tombstone the first
/// and drop the unknown fields of the second, so rows that are unchanged, or that this build cannot
/// read, keep their stored bytes. A property the graph does set replaces whatever row holds its key.
fn write_properties(transaction: &Transaction<'_>, key: &str, node: &Node) -> Result<()> {
    let mut stored: BTreeMap<String, Option<Property>> = BTreeMap::new();
    let mut statement = transaction.prepare("SELECT key, member, value FROM properties WHERE node = ?1 AND value IS NOT NULL")?;
    let mut rows = statement.query([key])?;
    while let Some(row) = rows.next()? {
        let value: Vec<u8> = row.get(2)?;
        let property = kastalia_protocol::decode::<proto::PropertyValue>(&value).ok().and_then(|value| decode_property(&value));
        stored.insert(property_key(&row.get::<_, String>(0)?, &row.get::<_, String>(1)?), property);
    }
    // Removed Properties Stay as Null Tombstones, So a Later Change Still Has a Row to Resolve Against.
    for (name, property) in &stored {
        if property.is_some() && !node.properties.contains_key(name) {
            let (name, member) = name.split_once('/').unwrap_or((name, ""));
            transaction.execute(
                "UPDATE properties SET type = NULL, value_text = NULL, value = NULL WHERE node = ?1 AND key = ?2 AND member = ?3",
                params![key, name, member],
            )?;
        }
    }
    for (name, property) in &node.properties {
        let value = encode_property(property);
        let projection = decode_property(&value).unwrap_or_else(|| property.clone());
        if stored.get(name).is_some_and(|previous| previous.as_ref() == Some(&projection)) {
            continue;
        }
        let (name, member) = name.split_once('/').unwrap_or((name, ""));
        transaction.execute(
            "INSERT INTO properties (node, key, member, type, value_text, value) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (node, key, member) DO UPDATE SET type = excluded.type, value_text = excluded.value_text, value = excluded.value",
            params![key, name, member, projection.kind.as_str(), projection.value, value.encode_to_vec()],
        )?;
    }
    Ok(())
}

/// The domain key of a stored property row: the key, or `key/member` for one member of a
/// multi-valued property.
fn property_key(key: &str, member: &str) -> String {
    if member.is_empty() { key.to_owned() } else { format!("{key}/{member}") }
}

pub(crate) const fn node_kind(kind: Kind) -> proto::NodeKind {
    match kind {
        Kind::Page => proto::NodeKind::Page,
        Kind::Block => proto::NodeKind::Block,
    }
}

fn parse_date(text: &str) -> Option<proto::Date> {
    let mut parts = text.trim().splitn(3, '-');
    let year = parts.next()?.parse().ok()?;
    let month = parts.next()?.parse().ok().filter(|month| (1..=12).contains(month))?;
    let day = parts.next()?.parse().ok().filter(|day| (1..=31).contains(day))?;
    Some(proto::Date { year, month, day })
}

pub(crate) fn parse_id(text: &str) -> Result<NodeId> {
    NodeId::parse(text).ok_or_else(|| Error::Corrupt {
        id: text.to_owned(),
        field: "id",
        value: text.to_owned(),
    })
}

pub(crate) fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use kastalia_domain::{CreatePage, DeleteBlock, Edit, EditBlock, InsertBlock, MoveBlock, SetProperty};

    /// Applies an edit and returns its operations, for the log.
    fn apply(graph: &mut Graph, edit: impl Into<Edit>) -> Vec<Op> {
        let edit = edit.into();
        edit.commit_to(graph).unwrap();
        edit.ops()
    }

    /// The nodes `ops` wrote, read from the graph they left.
    fn touched(graph: &Graph, ops: &[Op]) -> Vec<NodeId> {
        ops.iter().flat_map(|op| op.touched(graph)).collect()
    }

    fn context(ops: &[Op]) -> Context<'_> {
        Context {
            actor: "local",
            cause: Cause::Edit,
            edit: "test",
            ops,
            remote: None,
            whole: false,
        }
    }

    fn outline() -> (Graph, [NodeId; 5]) {
        let ids = [(); 5].map(|()| NodeId::generate());
        let [rust, ownership, borrowing, journal, entry] = ids;
        let mut graph = Graph::default();
        apply(
            &mut graph,
            CreatePage {
                page: rust,
                title: "Rust".into(),
                journal: None,
                block: ownership,
            },
        );
        apply(
            &mut graph,
            EditBlock {
                block: ownership,
                content: "ownership".into(),
            },
        );
        let order = graph.order_at(rust, 1, None);
        apply(
            &mut graph,
            InsertBlock {
                block: borrowing,
                parent: rust,
                order,
                content: "borrowing".into(),
            },
        );
        let order = graph.order_at(ownership, 0, None);
        apply(
            &mut graph,
            MoveBlock {
                block: borrowing,
                parent: ownership,
                order,
            },
        );
        apply(
            &mut graph,
            CreatePage {
                page: journal,
                title: "Dec 12th, 2026".into(),
                journal: Some(20_261_212),
                block: entry,
            },
        );
        apply(
            &mut graph,
            EditBlock {
                block: entry,
                content: "read about [[Rust]] and #gpui".into(),
            },
        );
        let property = Property {
            kind: PropertyKind::Number,
            value: "3".into(),
        };
        apply(
            &mut graph,
            SetProperty {
                node: rust,
                key: "rating".into(),
                value: Some(property),
            },
        );
        apply(
            &mut graph,
            SetProperty {
                node: rust,
                key: "tags/learning".into(),
                value: Some(Property::default()),
            },
        );
        (graph, ids)
    }

    #[test]
    fn sync_writes_changed_rows_keeps_tombstones_and_logs_each_operation() {
        let mut store = Store::open_in_memory().unwrap();
        let (mut graph, [rust, ownership, borrowing, ..]) = outline();
        assert_eq!(store.sync(&graph, context(&[])).unwrap(), 5);

        let ops = apply(
            &mut graph,
            EditBlock {
                block: borrowing,
                content: "lifetimes".into(),
            },
        );
        assert_eq!(store.sync_nodes(&graph, touched(&graph, &ops), context(&ops)).unwrap(), 1);

        let ops = apply(&mut graph, DeleteBlock { block: ownership });
        store.sync_nodes(&graph, touched(&graph, &ops), context(&ops)).unwrap();
        let ops = apply(
            &mut graph,
            SetProperty {
                node: rust,
                key: "rating".into(),
                value: None,
            },
        );
        store.sync_nodes(&graph, touched(&graph, &ops), context(&ops)).unwrap();
        assert_eq!(store.read().unwrap(), graph);
        assert!(graph.tombstone(borrowing).is_some());

        let tombstones: i64 =
            store.connection.query_row("SELECT count(*) FROM nodes WHERE deleted_at IS NOT NULL", [], |row| row.get(0)).unwrap();
        assert_eq!(tombstones, 2);
        let removed: i64 = store.connection.query_row("SELECT count(*) FROM properties WHERE value IS NULL", [], |row| row.get(0)).unwrap();
        assert_eq!(removed, 1);
        let member: String = store.connection.query_row("SELECT member FROM properties WHERE key = 'tags'", [], |row| row.get(0)).unwrap();
        assert_eq!(member, "learning");

        let log = store.changes_since(0).unwrap();
        assert_eq!(log.len(), 3);
        assert_eq!(log.iter().map(|record| record.counter).collect::<Vec<_>>(), vec![1, 2, 3]);
        assert!(log.windows(2).all(|pair| pair[0].hlc < pair[1].hlc));
        assert!(matches!(log[1].op.op, Some(proto::op::Op::Delete(_))));
        assert_eq!(store.changes_since(log[1].seq).unwrap().len(), 1);

        let pages: Vec<Vec<i64>> = [0, log[0].seq, log[1].seq, log[2].seq]
            .map(|after| store.changes_after(after, 2).unwrap().iter().map(|record| record.seq).collect())
            .into();
        let seqs: Vec<i64> = log.iter().map(|record| record.seq).collect();
        assert_eq!(pages, vec![seqs[..2].to_vec(), seqs[1..].to_vec(), seqs[2..].to_vec(), Vec::new()]);
    }

    #[test]
    fn counters_and_ids_survive_a_reopen() {
        let mut store = Store::open_in_memory().unwrap();
        let (graph, _) = outline();
        let ops = [Op::Text(kastalia_domain::SetText {
            node: NodeId::generate(),
            text: String::new(),
        })];
        store.sync_nodes(&graph, touched(&graph, &ops), context(&ops)).unwrap();
        assert_eq!(store.counter, 1);
        assert_ne!(store.graph_id(), store.device_id());
    }

    #[test]
    fn properties_round_trip_through_protobuf() {
        for (kind, value) in [
            (PropertyKind::Text, "hello"),
            (PropertyKind::Number, "2.5"),
            (PropertyKind::Checkbox, "true"),
            (PropertyKind::Date, "2026-12-12"),
        ] {
            let property = Property { kind, value: value.into() };
            assert_eq!(decode_property(&encode_property(&property)), Some(property));
        }
    }

    /// The stored bytes of one property row, or `None` for a tombstone or a missing row.
    fn stored_value(store: &Store, node: NodeId, key: &str) -> Option<Vec<u8>> {
        store
            .connection
            .query_row("SELECT value FROM properties WHERE node = ?1 AND key = ?2", params![node.to_string(), key], |row| row.get(0))
            .optional()
            .unwrap()
            .flatten()
    }

    #[test]
    fn values_a_newer_build_wrote_survive_edits_by_an_older_build() {
        let mut store = Store::open_in_memory().unwrap();
        let (graph, [rust, ..]) = outline();
        store.sync(&graph, context(&[])).unwrap();
        // A Newer Build Wrote a `PropertyValue` Variant This Build Lacks (Field 99), and a Known Number
        // With an Extra Field This Build Lacks.
        let unknown_variant = vec![0x98, 0x06, 0x01];
        let mut unknown_field = encode_property(&Property {
            kind: PropertyKind::Number,
            value: "3".into(),
        })
        .encode_to_vec();
        unknown_field.extend([0x98, 0x06, 0x01]);
        store
            .connection
            .execute(
                "INSERT INTO properties (node, key, member, type, value_text, value) VALUES (?1, 'future', '', 'future', 'x', ?2)",
                params![rust.to_string(), unknown_variant],
            )
            .unwrap();
        store
            .connection
            .execute("UPDATE properties SET value = ?2 WHERE node = ?1 AND key = 'rating'", params![rust.to_string(), unknown_field])
            .unwrap();
        let mut graph = store.reload().unwrap().clone();
        assert!(!graph.node(rust).unwrap().properties.contains_key("future"), "an unknown variant reads as absent");

        let status = Property {
            kind: PropertyKind::Text,
            value: "todo".into(),
        };
        let ops = apply(
            &mut graph,
            SetProperty {
                node: rust,
                key: "status".into(),
                value: Some(status),
            },
        );
        store.sync_nodes(&graph, touched(&graph, &ops), context(&ops)).unwrap();
        assert_eq!(stored_value(&store, rust, "future"), Some(unknown_variant.clone()), "the unknown variant is kept");
        assert_eq!(stored_value(&store, rust, "rating"), Some(unknown_field), "an unchanged value keeps its unknown fields");
        assert!(stored_value(&store, rust, "status").is_some());

        let ops = apply(
            &mut graph,
            SetProperty {
                node: rust,
                key: "status".into(),
                value: None,
            },
        );
        store.sync_nodes(&graph, touched(&graph, &ops), context(&ops)).unwrap();
        assert_eq!(stored_value(&store, rust, "status"), None, "a removed property becomes a tombstone");
        assert_eq!(stored_value(&store, rust, "future"), Some(unknown_variant), "removing another property keeps it");

        let replacement = Property {
            kind: PropertyKind::Text,
            value: "now".into(),
        };
        let ops = apply(
            &mut graph,
            SetProperty {
                node: rust,
                key: "future".into(),
                value: Some(replacement.clone()),
            },
        );
        store.sync_nodes(&graph, touched(&graph, &ops), context(&ops)).unwrap();
        let value = stored_value(&store, rust, "future").unwrap();
        let decoded = decode_property(&kastalia_protocol::decode(&value).unwrap());
        assert_eq!(decoded, Some(replacement), "setting the key replaces the unknown value");
    }
}
