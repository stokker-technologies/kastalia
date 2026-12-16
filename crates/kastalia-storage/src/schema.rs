/* ***
 *
 * kastalia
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
use prost::Message;
use rusqlite::{Connection, Transaction, params};

// Local Imports
use crate::error::{Error, Result};
use crate::layout::{self, OpenOutcome};
use crate::store::{decode_property, encode_property};
use kastalia_domain::markup::{ReferenceKind, normalize, references};
use kastalia_domain::{Graph, Kind, Node, NodeId, Property, PropertyKind, order};

/* === Constants === */

/// The schema version this build writes. Readers check `meta.schema_version` against it.
pub const VERSION: i64 = 4;

/// The oldest schema version this build upgrades. Raising it drops a migration path, so it moves
/// only with a release note telling users of older graphs which build to open them with first.
pub const MINIMUM: i64 = 1;

/// `PRAGMA application_id`: "SYLL" in ASCII, so file tools can recognize a Kastalia graph.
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

/// Version 3, the sync-ready shape: order keys instead of positions, tombstones instead of row
/// deletes, one property row per member with null tombstones, a field-level operation log, and the
/// empty sync state. Version 2's log is kept as `legacy_changes`.
const V3: &str = r"
    ALTER TABLE nodes ADD COLUMN deleted_at INTEGER;
    ALTER TABLE nodes ADD COLUMN deleted_with TEXT;
    CREATE INDEX nodes_deleted ON nodes (deleted_at) WHERE deleted_at IS NOT NULL;

    CREATE TABLE blocks_v3 (
        id TEXT PRIMARY KEY REFERENCES nodes (id) ON DELETE CASCADE,
        page TEXT,
        parent TEXT NOT NULL,
        order_key TEXT NOT NULL,
        content TEXT NOT NULL,
        collapsed INTEGER NOT NULL DEFAULT 0
    ) WITHOUT ROWID;

    CREATE TABLE properties_v3 (
        node TEXT NOT NULL REFERENCES nodes (id) ON DELETE CASCADE,
        key TEXT NOT NULL,
        member TEXT NOT NULL DEFAULT '',
        type TEXT,
        value_text TEXT,
        value BLOB,
        PRIMARY KEY (node, key, member)
    ) WITHOUT ROWID;
    INSERT INTO properties_v3 (node, key, member, type, value_text, value)
        SELECT node, key, '', type, value_text, value FROM properties;
    DROP INDEX properties_key;
    DROP TABLE properties;
    ALTER TABLE properties_v3 RENAME TO properties;
    CREATE INDEX properties_key ON properties (key, value_text) WHERE value IS NOT NULL;

    ALTER TABLE changes RENAME TO legacy_changes;
    CREATE TABLE changes (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        device TEXT NOT NULL,
        counter INTEGER NOT NULL,
        hlc INTEGER NOT NULL,
        at INTEGER NOT NULL,
        actor TEXT NOT NULL,
        cause TEXT NOT NULL,
        edit TEXT NOT NULL,
        batch INTEGER NOT NULL,
        node TEXT NOT NULL,
        op TEXT NOT NULL,
        payload BLOB NOT NULL,
        server_seq INTEGER,
        UNIQUE (device, counter)
    );
    CREATE INDEX changes_node ON changes (node);
    CREATE INDEX changes_unsent ON changes (seq) WHERE server_seq IS NULL;

    CREATE TABLE sync_state (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    ) WITHOUT ROWID;
";

/// Version 4: file rows. A file's bytes live in the blob store under its hash; a detached file keeps
/// its row with `deleted_at` set, so a later change from another device still has a row to resolve against.
const V4: &str = r"
    CREATE TABLE files (
        id TEXT PRIMARY KEY,
        node TEXT NOT NULL REFERENCES nodes (id) ON DELETE CASCADE,
        hash TEXT NOT NULL,
        name TEXT NOT NULL,
        mime TEXT NOT NULL,
        size INTEGER NOT NULL,
        created_at INTEGER NOT NULL,
        deleted_at INTEGER
    ) WITHOUT ROWID;
    CREATE INDEX files_node ON files (node);
    CREATE INDEX files_hash ON files (hash);
";

/// The sharing tables, created in place on any version: the devices a hosted graph is shared with,
/// and the invites that let them join. They hold no graph content and never sync.
const SHARING: &str = r"
    CREATE TABLE IF NOT EXISTS peers (
        key TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        role TEXT NOT NULL CHECK (role IN ('viewer', 'editor', 'owner')),
        invite TEXT,
        joined_at INTEGER NOT NULL
    ) WITHOUT ROWID;

    CREATE TABLE IF NOT EXISTS invites (
        id TEXT PRIMARY KEY,
        secret_hash TEXT NOT NULL,
        role TEXT NOT NULL CHECK (role IN ('viewer', 'editor')),
        created_at INTEGER NOT NULL,
        expires_at INTEGER,
        uses_left INTEGER,
        revoked_at INTEGER
    ) WITHOUT ROWID;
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

/// Opens the connection for live readers and brings the database to [`VERSION`], reporting how it
/// opened as a Harmos [`OpenOutcome`]. A database this build cannot read, written by a newer build
/// or not a graph at all, is refused untouched.
///
/// WAL lets agents and other tools read while the app writes; a reader sees whole transactions only.
pub fn migrate(connection: &mut Connection) -> Result<OpenOutcome> {
    let found = classify(connection)?;
    connection.pragma_update(None, "journal_mode", "WAL")?;
    connection.pragma_update(None, "synchronous", "NORMAL")?;
    connection.pragma_update(None, "foreign_keys", true)?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    if found > 0 && found < VERSION {
        back_up(connection, found)?;
    }
    let migrations: [Migration; 4] =
        [|transaction| Ok(transaction.execute_batch(V1)?), to_v2, to_v3, |transaction| Ok(transaction.execute_batch(V4)?)];
    let transaction = connection.transaction()?;
    for (index, migration) in migrations.iter().enumerate().skip(usize::try_from(found).unwrap_or(0)) {
        migration(&transaction)?;
        let version = i64::try_from(index).unwrap_or(0) + 1;
        transaction.pragma_update(None, "user_version", version)?;
    }
    transaction.execute_batch(SHARING)?;
    transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
    transaction.execute(
        "INSERT INTO meta (key, value) VALUES ('schema_version', ?1), ('application', 'kastalia')
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [VERSION.to_string()],
    )?;
    // The Graph and This Device Get Ids Once; Every Operation Carries Them.
    transaction.execute(
        "INSERT OR IGNORE INTO meta (key, value) VALUES ('graph_id', ?1), ('device_id', ?2), ('counter', '0'), ('hlc', '0')",
        params![NodeId::generate().to_string(), NodeId::generate().to_string()],
    )?;
    transaction.commit()?;
    Ok(match found {
        0 => OpenOutcome::Current,
        found if found == VERSION => OpenOutcome::Current,
        found => OpenOutcome::Upgraded {
            from: version(found),
            to: version(VERSION),
        },
    })
}

/// The schema version a database holds, 0 for an empty one that becomes a fresh graph, checked
/// against [`layout::format`] without touching the file: a newer, too old or foreign database is
/// refused as [`Error::Incompatible`].
pub fn classify(connection: &Connection) -> Result<i64> {
    let found: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let application_id: i32 = connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let tables: i64 = connection.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'", [], |row| row.get(0))?;
    if found == 0 && tables == 0 && application_id == 0 {
        return Ok(0);
    }
    let stamped = if layout::recognized(application_id) { u32::try_from(found).ok() } else { None };
    layout::format().classify(stamped).map_err(|refusal| Error::Incompatible(Box::new(refusal)))?;
    Ok(found)
}

/* === Private Functions === */

fn version(value: i64) -> std::num::NonZeroU32 {
    u32::try_from(value).ok().and_then(std::num::NonZeroU32::new).expect("migrated schema versions start at 1")
}

/// Copies a database about to be migrated next to itself as `<name>.v<found>-backup.db.bak`, so the
/// graph as the older build left it survives the migration. An in-memory database has nothing to keep.
fn back_up(connection: &Connection, found: i64) -> Result<()> {
    let Some(path) = connection.path().filter(|path| !path.is_empty()) else { return Ok(()) };
    let path = std::path::Path::new(path);
    let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or("graph");
    let folder = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    let mut target = folder.join(format!("{stem}.v{found}-backup.db.bak"));
    let mut copy = 1;
    while target.exists() {
        copy += 1;
        target = folder.join(format!("{stem}.v{found}-backup-{copy}.db.bak"));
    }
    connection.execute("VACUUM INTO ?1", [target.to_string_lossy()])?;
    Ok(())
}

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
        write_v2(transaction, &graph, *id, node, position)?;
    }
    Ok(())
}

/// Moves a version 2 graph to version 3: integer positions become spread order keys per parent,
/// and the rest is reshaped in SQL.
fn to_v3(transaction: &Transaction<'_>) -> Result<()> {
    let mut siblings: BTreeMap<String, Vec<(i64, String)>> = BTreeMap::new();
    let mut statement = transaction.prepare("SELECT id, parent, position FROM blocks")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        siblings.entry(row.get(1)?).or_default().push((row.get(2)?, row.get(0)?));
    }
    drop(rows);
    drop(statement);
    transaction.execute_batch(V3)?;
    for children in siblings.values_mut() {
        children.sort();
        for ((_, id), key) in children.iter().zip(order::spread(children.len())) {
            transaction.execute(
                "INSERT INTO blocks_v3 (id, page, parent, order_key, content, collapsed)
                 SELECT id, page, parent, ?2, content, collapsed FROM blocks WHERE id = ?1",
                params![id, key],
            )?;
        }
    }
    transaction.execute_batch(
        "DROP INDEX blocks_parent; DROP INDEX blocks_page; DROP TABLE blocks;
         ALTER TABLE blocks_v3 RENAME TO blocks;
         CREATE INDEX blocks_parent ON blocks (parent, order_key, id);
         CREATE INDEX blocks_page ON blocks (page);",
    )?;
    Ok(())
}

/// The version 2 node writer, frozen so version 1 databases still migrate through version 2.
fn write_v2(transaction: &Transaction<'_>, graph: &Graph, id: NodeId, node: &Node, position: usize) -> Result<()> {
    let key = id.to_string();
    let created = match id.created_ms() {
        0 => crate::store::now(),
        ms => ms,
    };
    let kind = match node.kind {
        Kind::Page => "page",
        Kind::Block => "block",
    };
    transaction.execute("INSERT INTO nodes (id, kind, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)", params![key, kind, created])?;
    match node.kind {
        Kind::Page => {
            transaction.execute(
                "INSERT INTO pages (id, title, name, journal_day) VALUES (?1, ?2, ?3, ?4)",
                params![key, node.title, normalize(&node.title), node.journal],
            )?;
        }
        Kind::Block => {
            transaction.execute(
                "INSERT INTO blocks (id, page, parent, position, content, collapsed) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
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
    for (name, property) in &node.properties {
        let value = encode_property(property);
        let stored = decode_property(&value).unwrap_or_else(|| property.clone());
        transaction.execute(
            "INSERT INTO properties (node, key, type, value_text, value) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![key, name, stored.kind.as_str(), stored.value, value.encode_to_vec()],
        )?;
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
        assert_eq!(version, "4");
        let contents: Vec<String> = connection
            .prepare("SELECT content FROM blocks ORDER BY order_key, id")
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
        let legacy: i64 = connection.query_row("SELECT count(*) FROM legacy_changes", [], |row| row.get(0)).unwrap();
        assert_eq!(legacy, 0);
        let graph: String = connection.query_row("SELECT value FROM meta WHERE key = 'graph_id'", [], |row| row.get(0)).unwrap();
        assert!(NodeId::parse(&graph).is_some());
    }
}
