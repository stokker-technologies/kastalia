/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The SQLite schema and its versioned migrations. `docs/storage.md` is the contract for readers: a
// plain relational layout keyed by UUIDv7, with protobuf only for the values that evolve.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;

// Third Party Imports
use rusqlite::{Connection, Transaction};

// Local Imports
use crate::error::{Error, Result};
use crate::store;
use syllogos_domain::{Graph, Kind, Node, NodeId, Property, PropertyKind};

/* === Constants === */

/// The schema version this build writes. Readers check `meta.schema_version` against it.
pub const VERSION: i64 = 2;

/// `PRAGMA application_id`: "SYLL" in ASCII, so file tools can recognize a Syllogos graph.
pub const APPLICATION_ID: i32 = 0x5359_4C4C;

/// Version 1: integer identifiers. Kept verbatim so old databases replay their history exactly.
const V1: &str = r"
    CREATE TABLE nodes (
        id INTEGER PRIMARY KEY,
        kind TEXT NOT NULL CHECK (kind IN ('page', 'block')),
        title TEXT NOT NULL DEFAULT '',
        content TEXT NOT NULL DEFAULT '',
        parent INTEGER,
        position INTEGER NOT NULL DEFAULT 0,
        collapsed INTEGER NOT NULL DEFAULT 0,
        journal INTEGER
    );
    CREATE INDEX nodes_parent ON nodes (parent, position);
    CREATE INDEX nodes_journal ON nodes (journal) WHERE journal IS NOT NULL;

    CREATE TABLE properties (
        node INTEGER NOT NULL,
        key TEXT NOT NULL,
        kind TEXT NOT NULL,
        value TEXT NOT NULL,
        PRIMARY KEY (node, key)
    ) WITHOUT ROWID;

    CREATE TABLE refs (
        source INTEGER NOT NULL,
        target TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('link', 'tag'))
    );
    CREATE INDEX refs_source ON refs (source);
    CREATE INDEX refs_target ON refs (target);
";

/// Version 2: UUIDv7 identifiers, page and block tables, typed protobuf property values and the change log.
const V2: &str = r"
    CREATE TABLE meta (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    ) WITHOUT ROWID;

    CREATE TABLE nodes (
        id TEXT PRIMARY KEY,
        kind TEXT NOT NULL CHECK (kind IN ('page', 'block')),
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    ) WITHOUT ROWID;

    CREATE TABLE pages (
        id TEXT PRIMARY KEY REFERENCES nodes (id) ON DELETE CASCADE,
        title TEXT NOT NULL,
        name TEXT NOT NULL,
        journal_day INTEGER
    ) WITHOUT ROWID;
    CREATE INDEX pages_name ON pages (name);
    CREATE INDEX pages_journal ON pages (journal_day) WHERE journal_day IS NOT NULL;

    CREATE TABLE blocks (
        id TEXT PRIMARY KEY REFERENCES nodes (id) ON DELETE CASCADE,
        page TEXT,
        parent TEXT NOT NULL,
        position INTEGER NOT NULL,
        content TEXT NOT NULL,
        collapsed INTEGER NOT NULL DEFAULT 0
    ) WITHOUT ROWID;
    CREATE INDEX blocks_parent ON blocks (parent, position);
    CREATE INDEX blocks_page ON blocks (page);

    CREATE TABLE properties (
        node TEXT NOT NULL REFERENCES nodes (id) ON DELETE CASCADE,
        key TEXT NOT NULL,
        type TEXT NOT NULL,
        value_text TEXT NOT NULL,
        value BLOB NOT NULL,
        PRIMARY KEY (node, key)
    ) WITHOUT ROWID;
    CREATE INDEX properties_key ON properties (key, value_text);

    CREATE TABLE refs (
        source TEXT NOT NULL REFERENCES nodes (id) ON DELETE CASCADE,
        position INTEGER NOT NULL,
        target_name TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('link', 'tag')),
        PRIMARY KEY (source, position)
    ) WITHOUT ROWID;
    CREATE INDEX refs_target ON refs (target_name);

    CREATE TABLE changes (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        at INTEGER NOT NULL,
        principal TEXT NOT NULL,
        cause TEXT NOT NULL,
        edit TEXT NOT NULL,
        payload BLOB NOT NULL
    );
";

/* === Macros === */

/* === Type Aliases === */

/// One migration step, from the version before it to the version after.
type Migration = fn(&Transaction<'_>) -> Result<()>;

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Opens the connection for live readers and brings the database to [`VERSION`].
///
/// WAL lets agents and other tools read while the app writes; a reader sees whole transactions only.
pub fn migrate(connection: &mut Connection) -> Result<()> {
    connection.pragma_update(None, "journal_mode", "WAL")?;
    connection.pragma_update(None, "synchronous", "NORMAL")?;
    connection.pragma_update(None, "foreign_keys", true)?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    let found: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if found > VERSION {
        return Err(Error::UnsupportedVersion { found, supported: VERSION });
    }
    let migrations: [Migration; 2] = [|transaction| Ok(transaction.execute_batch(V1)?), to_v2];
    let transaction = connection.transaction()?;
    for (index, migration) in migrations.iter().enumerate().skip(usize::try_from(found).unwrap_or(0)) {
        migration(&transaction)?;
        let version = i64::try_from(index).unwrap_or(0) + 1;
        transaction.pragma_update(None, "user_version", version)?;
    }
    transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
    transaction.execute(
        "INSERT INTO meta (key, value) VALUES ('schema_version', ?1), ('application', 'syllogos')
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [VERSION.to_string()],
    )?;
    transaction.commit()?;
    Ok(())
}

/* === Private Functions === */

/// Re-keys a version 1 graph with fresh UUIDv7 identifiers, in the old id order, and rewrites it.
fn to_v2(transaction: &Transaction<'_>) -> Result<()> {
    let graph = read_v1(transaction)?;
    transaction.execute_batch(
        "DROP INDEX nodes_parent; DROP INDEX nodes_journal; DROP INDEX refs_source; DROP INDEX refs_target;
         DROP TABLE nodes; DROP TABLE properties; DROP TABLE refs;",
    )?;
    transaction.execute_batch(V2)?;
    for (id, node) in &graph.nodes {
        let position = graph.position(*id).map_or(0, |(_, index)| index);
        store::write(transaction, &graph, *id, node, position)?;
    }
    Ok(())
}

fn read_v1(transaction: &Transaction<'_>) -> Result<Graph> {
    let mut keys: BTreeMap<i64, NodeId> = BTreeMap::new();
    let mut rows: Vec<(i64, Node, Option<i64>, i64)> = Vec::new();
    let mut statement =
        transaction.prepare("SELECT id, kind, title, content, parent, position, collapsed, journal FROM nodes ORDER BY id")?;
    let mut query = statement.query([])?;
    while let Some(row) = query.next()? {
        let id: i64 = row.get(0)?;
        let kind: String = row.get(1)?;
        let kind = match kind.as_str() {
            "page" => Kind::Page,
            "block" => Kind::Block,
            _ => {
                return Err(Error::Corrupt {
                    id: id.to_string(),
                    field: "kind",
                    value: kind,
                });
            }
        };
        keys.insert(id, NodeId::generate());
        let node = Node {
            kind,
            title: row.get(2)?,
            content: row.get(3)?,
            collapsed: row.get(6)?,
            journal: row.get(7)?,
            ..Node::default()
        };
        rows.push((id, node, row.get(4)?, row.get(5)?));
    }
    drop(query);
    drop(statement);

    let mut graph = Graph::default();
    let mut ordered = Vec::new();
    for (id, mut node, parent, position) in rows {
        node.parent = parent.and_then(|parent| keys.get(&parent).copied());
        ordered.push((position, keys[&id]));
        graph.nodes.insert(keys[&id], node);
    }
    ordered.sort();
    for (_, id) in ordered {
        if let Some(parent) = graph.nodes.get(&id).and_then(|node| node.parent) {
            graph.nodes.get_mut(&parent).expect("parent read above").children.push(id);
        }
    }

    let mut statement = transaction.prepare("SELECT node, key, kind, value FROM properties")?;
    let mut query = statement.query([])?;
    while let Some(row) = query.next()? {
        let id: i64 = row.get(0)?;
        let kind: String = row.get(2)?;
        let kind = PropertyKind::parse(&kind).unwrap_or_default();
        if let Some(node) = keys.get(&id).and_then(|key| graph.nodes.get_mut(key)) {
            node.properties.insert(row.get(1)?, Property { kind, value: row.get(3)? });
        }
    }
    Ok(graph)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_one_graphs_are_rekeyed_with_structure_intact() {
        let mut connection = Connection::open_in_memory().unwrap();
        connection.execute_batch(V1).unwrap();
        connection
            .execute_batch(
                "INSERT INTO nodes VALUES (1, 'page', 'Rust', '', NULL, 0, 0, NULL);
                 INSERT INTO nodes VALUES (3, 'block', '', 'second', 1, 1, 0, NULL);
                 INSERT INTO nodes VALUES (2, 'block', '', 'first [[Rust]]', 1, 0, 1, NULL);
                 INSERT INTO properties VALUES (1, 'rating', 'number', '3');
                 PRAGMA user_version = 1;",
            )
            .unwrap();
        migrate(&mut connection).unwrap();

        let version: String = connection.query_row("SELECT value FROM meta WHERE key = 'schema_version'", [], |row| row.get(0)).unwrap();
        assert_eq!(version, "2");
        let contents: Vec<String> = connection
            .prepare("SELECT content FROM blocks ORDER BY position")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        assert_eq!(contents, vec!["first [[Rust]]", "second"]);
        let target: String = connection.query_row("SELECT target_name FROM refs", [], |row| row.get(0)).unwrap();
        assert_eq!(target, "rust");
        let rating: String = connection.query_row("SELECT value_text FROM properties WHERE key = 'rating'", [], |row| row.get(0)).unwrap();
        assert_eq!(rating, "3");
        let id: String = connection.query_row("SELECT id FROM pages", [], |row| row.get(0)).unwrap();
        assert!(NodeId::parse(&id).is_some());
    }
}
