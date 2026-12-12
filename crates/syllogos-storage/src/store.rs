/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Loads the graph from SQLite and writes back only the nodes that changed since the last write.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;
use std::path::Path;

// Third Party Imports
use rusqlite::{Connection, OptionalExtension, params};

// Local Imports
use crate::error::{Error, Result};
use crate::schema;
use syllogos_domain::links::{ReferenceKind, normalize, references};
use syllogos_domain::{Graph, Kind, Node, NodeId, Property, PropertyKind};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/// A node with its position among its siblings: one row of the nodes table.
type Row<'a> = (&'a Node, i64);

/* === Structs === */

/// The SQLite graph store. It mirrors what it last wrote, so a sync writes only the difference.
pub struct Store {
    connection: Connection,
    mirror: Graph,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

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

    /// Writes every node that differs from the stored graph in one SQLite transaction; returns how many rows changed.
    pub fn sync(&mut self, graph: &Graph) -> Result<usize> {
        let stored = rows(&self.mirror);
        let current = rows(graph);
        let transaction = self.connection.transaction()?;
        let mut changed = 0;
        for id in stored.keys().filter(|id| !current.contains_key(id)) {
            let key = to_sql(*id);
            transaction.execute("DELETE FROM nodes WHERE id = ?1", [key])?;
            transaction.execute("DELETE FROM properties WHERE node = ?1", [key])?;
            transaction.execute("DELETE FROM refs WHERE source = ?1", [key])?;
            changed += 1;
        }
        for (id, row) in &current {
            if stored.get(id) == Some(row) {
                continue;
            }
            write(&transaction, *id, *row)?;
            changed += 1;
        }
        transaction.commit()?;
        self.mirror = graph.clone();
        Ok(changed)
    }

    fn read(&self) -> Result<Graph> {
        let mut graph = Graph::default();
        let mut positions: BTreeMap<NodeId, i64> = BTreeMap::new();
        let mut statement = self.connection.prepare("SELECT id, kind, title, content, parent, position, collapsed, journal FROM nodes")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let kind: String = row.get(1)?;
            let kind = match kind.as_str() {
                "page" => Kind::Page,
                "block" => Kind::Block,
                _ => return Err(Error::Corrupt { id, field: "kind", value: kind }),
            };
            let node = Node {
                kind,
                title: row.get(2)?,
                content: row.get(3)?,
                parent: row.get::<_, Option<i64>>(4)?.map(from_sql),
                collapsed: row.get(6)?,
                journal: row.get(7)?,
                ..Node::default()
            };
            positions.insert(from_sql(id), row.get(5)?);
            graph.nodes.insert(from_sql(id), node);
        }

        let mut statement = self.connection.prepare("SELECT node, key, kind, value FROM properties")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let kind: String = row.get(2)?;
            let kind = PropertyKind::parse(&kind).ok_or(Error::Corrupt {
                id,
                field: "property kind",
                value: kind.clone(),
            })?;
            if let Some(node) = graph.nodes.get_mut(&from_sql(id)) {
                node.properties.insert(row.get(1)?, Property { kind, value: row.get(3)? });
            }
        }

        let mut ordered: Vec<_> = positions.into_iter().collect();
        ordered.sort_by_key(|(id, position)| (*position, *id));
        for (id, _) in ordered {
            let parent = graph.nodes.get(&id).and_then(|node| node.parent);
            if let Some(parent) = parent.and_then(|parent| graph.nodes.get_mut(&parent)) {
                parent.children.push(id);
            }
        }
        Ok(graph)
    }

    /// The node ids of blocks referencing `title`, read from the stored reference index.
    pub fn referencing(&self, title: &str) -> Result<Vec<NodeId>> {
        let mut statement = self.connection.prepare("SELECT DISTINCT source FROM refs WHERE target = ?1 ORDER BY source")?;
        let ids = statement.query_map([normalize(title)], |row| row.get::<_, i64>(0))?.collect::<Result<Vec<_>, _>>()?;
        Ok(ids.into_iter().map(from_sql).collect())
    }

    /// The stored title of a page, for checks that read SQLite directly.
    pub fn title(&self, id: NodeId) -> Result<Option<String>> {
        Ok(self.connection.query_row("SELECT title FROM nodes WHERE id = ?1", [to_sql(id)], |row| row.get(0)).optional()?)
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn rows(graph: &Graph) -> BTreeMap<NodeId, Row<'_>> {
    let mut out: BTreeMap<NodeId, Row<'_>> = graph.nodes.iter().map(|(id, node)| (*id, (node, 0))).collect();
    for node in graph.nodes.values() {
        for (index, child) in node.children.iter().enumerate() {
            if let Some(row) = out.get_mut(child) {
                row.1 = index as i64;
            }
        }
    }
    out
}

fn write(transaction: &rusqlite::Transaction<'_>, id: NodeId, (node, position): Row<'_>) -> Result<()> {
    let key = to_sql(id);
    let kind = match node.kind {
        Kind::Page => "page",
        Kind::Block => "block",
    };
    transaction.execute(
        "INSERT INTO nodes (id, kind, title, content, parent, position, collapsed, journal) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT (id) DO UPDATE SET kind = excluded.kind, title = excluded.title, content = excluded.content, parent = excluded.parent,
         position = excluded.position, collapsed = excluded.collapsed, journal = excluded.journal",
        params![key, kind, node.title, node.content, node.parent.map(to_sql), position, node.collapsed, node.journal],
    )?;
    transaction.execute("DELETE FROM properties WHERE node = ?1", [key])?;
    for (name, property) in &node.properties {
        transaction.execute(
            "INSERT INTO properties (node, key, kind, value) VALUES (?1, ?2, ?3, ?4)",
            params![key, name, property.kind.as_str(), property.value],
        )?;
    }
    transaction.execute("DELETE FROM refs WHERE source = ?1", [key])?;
    for reference in references(&node.content) {
        let kind = match reference.kind {
            ReferenceKind::Link => "link",
            ReferenceKind::Tag => "tag",
        };
        transaction
            .execute("INSERT INTO refs (source, target, kind) VALUES (?1, ?2, ?3)", params![key, normalize(&reference.title), kind])?;
    }
    Ok(())
}

#[allow(clippy::cast_possible_wrap)]
fn to_sql(id: NodeId) -> i64 {
    id.0 as i64
}

#[allow(clippy::cast_sign_loss)]
fn from_sql(id: i64) -> NodeId {
    NodeId(id as u64)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use syllogos_domain::{CreatePage, DeleteBlock, Edit, EditBlock, InsertBlock, MoveBlock, SetProperty};

    fn apply(graph: &mut Graph, edit: impl Into<Edit>) {
        edit.into().commit_to(graph).unwrap();
    }

    fn outline() -> Graph {
        let mut graph = Graph::default();
        apply(
            &mut graph,
            CreatePage {
                page: NodeId(1),
                title: "Rust".into(),
                journal: None,
                block: NodeId(2),
            },
        );
        apply(
            &mut graph,
            EditBlock {
                block: NodeId(2),
                content: "ownership".into(),
            },
        );
        apply(
            &mut graph,
            InsertBlock {
                block: NodeId(3),
                parent: NodeId(1),
                index: 1,
                content: "borrowing".into(),
            },
        );
        apply(
            &mut graph,
            MoveBlock {
                block: NodeId(3),
                parent: NodeId(2),
                index: 0,
            },
        );
        apply(
            &mut graph,
            CreatePage {
                page: NodeId(4),
                title: "Dec 12th, 2026".into(),
                journal: Some(20_261_212),
                block: NodeId(5),
            },
        );
        apply(
            &mut graph,
            EditBlock {
                block: NodeId(5),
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
                node: NodeId(1),
                key: "rating".into(),
                value: Some(property),
            },
        );
        graph
    }

    #[test]
    fn sync_writes_only_changed_rows_and_deletes_removed_nodes() {
        let mut store = Store::open_in_memory().unwrap();
        let mut graph = outline();
        assert_eq!(store.sync(&graph).unwrap(), 5);

        apply(
            &mut graph,
            EditBlock {
                block: NodeId(3),
                content: "lifetimes".into(),
            },
        );
        assert_eq!(store.sync(&graph).unwrap(), 1);

        apply(&mut graph, DeleteBlock { block: NodeId(2) });
        assert_eq!(store.sync(&graph).unwrap(), 3);
        assert_eq!(store.title(NodeId(2)).unwrap(), None);
        assert_eq!(store.read().unwrap(), graph);
    }
}
