/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Loads the graph from SQLite and writes back only the nodes that changed since the last write, with
// one change-log row per sync in the same transaction.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

// Third Party Imports
use prost::Message;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

// Local Imports
use crate::error::{Error, Result};
use crate::schema;
use syllogos_domain::markup::{ReferenceKind, normalize, references};
use syllogos_domain::{Graph, Kind, Node, NodeId, Property, PropertyKind};
use syllogos_protocol::model::v1 as proto;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The SQLite graph store. It mirrors what it last wrote, so a sync writes only the difference.
pub struct Store {
    connection: Connection,
    mirror: Graph,
}

/// Who made a change and why, for the change log.
#[derive(Clone, Copy, Debug)]
pub struct Context<'a> {
    pub principal: &'a str,
    pub cause: Cause,

    /// The edit's snake-case name for an edit cause, or empty.
    pub edit: &'a str,
}

/// One row of the change log, decoded.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangeRecord {
    pub seq: i64,
    pub at: i64,
    pub change: proto::Change,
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

    const fn proto(self) -> proto::Cause {
        match self {
            Self::Edit => proto::Cause::Edit,
            Self::Undo => proto::Cause::Undo,
            Self::Redo => proto::Cause::Redo,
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

    fn with(mut connection: Connection) -> Result<Self> {
        schema::migrate(&mut connection)?;
        let mut store = Self { connection, mirror: Graph::default() };
        store.mirror = store.read()?;
        Ok(store)
    }

    /// The graph as last stored.
    pub fn graph(&self) -> &Graph {
        &self.mirror
    }

    /// Writes every node that differs from the stored graph, and one change-log row naming them, in
    /// one SQLite transaction; returns how many nodes changed.
    pub fn sync(&mut self, graph: &Graph, context: Context<'_>) -> Result<usize> {
        let stored = positions(&self.mirror);
        let current = positions(graph);
        let transaction = self.connection.transaction()?;
        let mut nodes = Vec::new();
        for id in stored.keys().filter(|id| !current.contains_key(id)) {
            transaction.execute("DELETE FROM nodes WHERE id = ?1", [id.to_string()])?;
            nodes.push(node_change(*id, self.mirror.node(*id), proto::Operation::Delete));
        }
        for (id, position) in &current {
            let node = &graph.nodes[id];
            if stored.get(id) == Some(position) && self.mirror.node(*id) == Some(node) {
                continue;
            }
            write(&transaction, graph, *id, node, *position)?;
            nodes.push(node_change(*id, Some(node), proto::Operation::Upsert));
        }
        let changed = nodes.len();
        if changed > 0 {
            log(&transaction, context, nodes)?;
        }
        transaction.commit()?;
        self.mirror = graph.clone();
        Ok(changed)
    }

    /// Like [`Self::sync`], but compares only `ids` and their children, so an edit costs what it
    /// touched rather than the whole graph. `ids` must name every node the change created, changed or
    /// removed, and every parent whose children moved.
    pub fn sync_nodes(&mut self, graph: &Graph, ids: impl IntoIterator<Item = NodeId>, context: Context<'_>) -> Result<usize> {
        let mut affected = BTreeSet::new();
        for id in ids {
            affected.insert(id);
            for source in [&self.mirror, graph] {
                if let Some(node) = source.node(id) {
                    affected.extend(node.children.iter().copied());
                }
            }
        }
        let transaction = self.connection.transaction()?;
        let mut nodes = Vec::new();
        for id in affected {
            let current = graph.node(id);
            let stored = self.mirror.node(id);
            match current {
                None if stored.is_some() => {
                    transaction.execute("DELETE FROM nodes WHERE id = ?1", [id.to_string()])?;
                    nodes.push(node_change(id, stored, proto::Operation::Delete));
                    self.mirror.nodes.remove(&id);
                }
                None => {}
                Some(node) => {
                    let position = position_of(graph, id, node);
                    if stored == Some(node) && stored.map(|stored| position_of(&self.mirror, id, stored)) == Some(position) {
                        continue;
                    }
                    write(&transaction, graph, id, node, position)?;
                    nodes.push(node_change(id, Some(node), proto::Operation::Upsert));
                    self.mirror.nodes.insert(id, node.clone());
                }
            }
        }
        let changed = nodes.len();
        if changed > 0 {
            log(&transaction, context, nodes)?;
        }
        transaction.commit()?;
        Ok(changed)
    }

    /// Change-log rows after `seq`, oldest first; pass 0 for the whole log.
    pub fn changes_since(&self, seq: i64) -> Result<Vec<ChangeRecord>> {
        let mut statement = self.connection.prepare("SELECT seq, at, payload FROM changes WHERE seq > ?1 ORDER BY seq")?;
        let mut rows = statement.query([seq])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let payload: Vec<u8> = row.get(2)?;
            out.push(ChangeRecord {
                seq: row.get(0)?,
                at: row.get(1)?,
                change: syllogos_protocol::decode(&payload)?,
            });
        }
        Ok(out)
    }

    fn read(&self) -> Result<Graph> {
        let mut graph = Graph::default();
        let mut statement = self.connection.prepare("SELECT id, title, journal_day FROM pages")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let id = parse_id(&row.get::<_, String>(0)?)?;
            graph.nodes.insert(id, Node::page(row.get::<_, String>(1)?, row.get(2)?));
        }

        let mut ordered = Vec::new();
        let mut statement = self.connection.prepare("SELECT id, parent, position, content, collapsed FROM blocks")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let id = parse_id(&row.get::<_, String>(0)?)?;
            let parent = parse_id(&row.get::<_, String>(1)?)?;
            let node = Node {
                collapsed: row.get(4)?,
                ..Node::block(parent, row.get::<_, String>(3)?)
            };
            ordered.push((row.get::<_, i64>(2)?, id));
            graph.nodes.insert(id, node);
        }
        ordered.sort();
        for (_, id) in ordered {
            let parent = graph.nodes.get(&id).and_then(|node| node.parent);
            if let Some(parent) = parent.and_then(|parent| graph.nodes.get_mut(&parent)) {
                parent.children.push(id);
            }
        }

        let mut statement = self.connection.prepare("SELECT node, key, value FROM properties")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let id = parse_id(&row.get::<_, String>(0)?)?;
            let value: Vec<u8> = row.get(2)?;
            let property = decode_property(&syllogos_protocol::decode(&value)?);
            if let (Some(node), Some(property)) = (graph.nodes.get_mut(&id), property) {
                node.properties.insert(row.get(1)?, property);
            }
        }
        Ok(graph)
    }

    /// The node ids of blocks referencing `title`, read from the stored reference index.
    pub fn referencing(&self, title: &str) -> Result<Vec<NodeId>> {
        let mut statement = self.connection.prepare("SELECT DISTINCT source FROM refs WHERE target_name = ?1 ORDER BY source")?;
        let ids = statement.query_map([normalize(title)], |row| row.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
        ids.iter().map(|id| parse_id(id)).collect()
    }

    /// The stored title of a page, for checks that read SQLite directly.
    pub fn title(&self, id: NodeId) -> Result<Option<String>> {
        Ok(self.connection.query_row("SELECT title FROM pages WHERE id = ?1", [id.to_string()], |row| row.get(0)).optional()?)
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
    };
    Some(Property { kind, value })
}

/* === Private Functions === */

/// Each node's position among its siblings.
/// Appends one change-log row naming `nodes`.
fn log(transaction: &Transaction<'_>, context: Context<'_>, nodes: Vec<proto::NodeChange>) -> Result<()> {
    let change = proto::Change {
        principal: context.principal.to_owned(),
        cause: context.cause.proto() as i32,
        edit: context.edit.to_owned(),
        nodes,
    };
    transaction.execute(
        "INSERT INTO changes (at, principal, cause, edit, payload) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![now(), context.principal, context.cause.as_str(), context.edit, change.encode_to_vec()],
    )?;
    Ok(())
}

/// A node's index among its parent's children, or 0 for a page.
fn position_of(graph: &Graph, id: NodeId, node: &Node) -> usize {
    node.parent.and_then(|parent| graph.node(parent)).and_then(|parent| parent.children.iter().position(|child| *child == id)).unwrap_or(0)
}

fn positions(graph: &Graph) -> BTreeMap<NodeId, usize> {
    let mut out: BTreeMap<NodeId, usize> = graph.nodes.keys().map(|id| (*id, 0)).collect();
    for node in graph.nodes.values() {
        for (index, child) in node.children.iter().enumerate() {
            if let Some(position) = out.get_mut(child) {
                *position = index;
            }
        }
    }
    out
}

/// Writes one node's rows: the node, its page or block row, its properties and its references.
pub(crate) fn write(transaction: &Transaction<'_>, graph: &Graph, id: NodeId, node: &Node, position: usize) -> Result<()> {
    let key = id.to_string();
    let now = now();
    let created = match id.created_ms() {
        0 => now,
        ms => ms,
    };
    let kind = match node.kind {
        Kind::Page => "page",
        Kind::Block => "block",
    };
    transaction.execute(
        "INSERT INTO nodes (id, kind, created_at, updated_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (id) DO UPDATE SET kind = excluded.kind, updated_at = excluded.updated_at",
        params![key, kind, created, now],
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
                "INSERT INTO blocks (id, page, parent, position, content, collapsed) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (id) DO UPDATE SET page = excluded.page, parent = excluded.parent, position = excluded.position,
                 content = excluded.content, collapsed = excluded.collapsed",
                params![
                    key,
                    graph.page_of(id).map(|page| page.to_string()),
                    node.parent.map(|parent| parent.to_string()).unwrap_or_default(),
                    i64::try_from(position).unwrap_or(i64::MAX),
                    node.content,
                    node.collapsed
                ],
            )?;
        }
    }
    transaction.execute("DELETE FROM properties WHERE node = ?1", [&key])?;
    for (name, property) in &node.properties {
        let value = encode_property(property);
        let stored = decode_property(&value).unwrap_or_else(|| property.clone());
        transaction.execute(
            "INSERT INTO properties (node, key, type, value_text, value) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![key, name, stored.kind.as_str(), stored.value, value.encode_to_vec()],
        )?;
    }
    transaction.execute("DELETE FROM refs WHERE source = ?1", [&key])?;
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

fn node_change(id: NodeId, node: Option<&Node>, operation: proto::Operation) -> proto::NodeChange {
    let kind = match node.map(|node| node.kind) {
        Some(Kind::Page) => proto::NodeKind::Page,
        Some(Kind::Block) => proto::NodeKind::Block,
        None => proto::NodeKind::Unspecified,
    };
    proto::NodeChange {
        id: id.to_string(),
        operation: operation as i32,
        kind: kind as i32,
    }
}

fn parse_date(text: &str) -> Option<proto::Date> {
    let mut parts = text.trim().splitn(3, '-');
    let year = parts.next()?.parse().ok()?;
    let month = parts.next()?.parse().ok().filter(|month| (1..=12).contains(month))?;
    let day = parts.next()?.parse().ok().filter(|day| (1..=31).contains(day))?;
    Some(proto::Date { year, month, day })
}

fn parse_id(text: &str) -> Result<NodeId> {
    NodeId::parse(text).ok_or_else(|| Error::Corrupt {
        id: text.to_owned(),
        field: "id",
        value: text.to_owned(),
    })
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use syllogos_domain::{CreatePage, DeleteBlock, Edit, EditBlock, InsertBlock, MoveBlock, SetProperty};

    const EDIT: Context<'static> = Context {
        principal: "local",
        cause: Cause::Edit,
        edit: "test",
    };

    fn apply(graph: &mut Graph, edit: impl Into<Edit>) {
        edit.into().commit_to(graph).unwrap();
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
        apply(
            &mut graph,
            InsertBlock {
                block: borrowing,
                parent: rust,
                index: 1,
                content: "borrowing".into(),
            },
        );
        apply(
            &mut graph,
            MoveBlock {
                block: borrowing,
                parent: ownership,
                index: 0,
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
        (graph, ids)
    }

    #[test]
    fn sync_writes_only_changed_rows_and_logs_each_change() {
        let mut store = Store::open_in_memory().unwrap();
        let (mut graph, [_, ownership, borrowing, ..]) = outline();
        assert_eq!(store.sync(&graph, EDIT).unwrap(), 5);

        apply(
            &mut graph,
            EditBlock {
                block: borrowing,
                content: "lifetimes".into(),
            },
        );
        assert_eq!(store.sync(&graph, EDIT).unwrap(), 1);

        apply(&mut graph, DeleteBlock { block: ownership });
        assert_eq!(store.sync(&graph, EDIT).unwrap(), 3);
        assert_eq!(store.read().unwrap(), graph);

        let log = store.changes_since(0).unwrap();
        assert_eq!(log.len(), 3);
        let last = &log[2].change;
        assert!(last.nodes.iter().any(|node| node.id == ownership.to_string() && node.operation == proto::Operation::Delete as i32));
        assert_eq!(store.changes_since(log[1].seq).unwrap().len(), 1);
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
}
