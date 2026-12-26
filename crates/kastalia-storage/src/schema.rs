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
// Third Party Imports
use rusqlite::{Connection, params};

// Local Imports
use crate::error::{Error, Result};
use crate::layout::{self, OpenOutcome};
use kastalia_domain::NodeId;

/* === Constants === */

/// The schema version this build writes. Readers check `meta.schema_version` against it.
pub const VERSION: i64 = 7;

/// The oldest schema version this build upgrades. Raising it drops a migration path, so it moves
/// only with a release note telling users of older graphs which build to open them with first.
/// Versions 1 and 2 only existed in development builds before v0.1.0, so they are refused.
pub const MINIMUM: i64 = 3;

/// `PRAGMA application_id`: "SYLL" in ASCII, so file tools can recognize a Kastalia graph.
pub const APPLICATION_ID: i32 = 0x5359_4C4C;

/// Version 3, the sync-ready shape every graph from v0.1.0 on starts from: UUIDv7 ids, page and
/// block tables with order keys, tombstones instead of row deletes, one property row per member with
/// null tombstones, a field-level operation log and the empty sync state. Each statement is the text
/// the version 1 and 2 migrations left in `sqlite_master`, renames and added columns included, so a
/// fresh graph keeps the fingerprint `storage.lock` pins; `legacy_changes` is version 2's empty log.
const V3: &str = r#"
    CREATE TABLE meta (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    ) WITHOUT ROWID;

    CREATE TABLE nodes (
        id TEXT PRIMARY KEY,
        kind TEXT NOT NULL CHECK (kind IN ('page', 'block')),
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    , deleted_at INTEGER, deleted_with TEXT) WITHOUT ROWID;
    CREATE INDEX nodes_deleted ON nodes (deleted_at) WHERE deleted_at IS NOT NULL;

    CREATE TABLE pages (
        id TEXT PRIMARY KEY REFERENCES nodes (id) ON DELETE CASCADE,
        title TEXT NOT NULL,
        name TEXT NOT NULL,
        journal_day INTEGER
    ) WITHOUT ROWID;
    CREATE INDEX pages_name ON pages (name);
    CREATE INDEX pages_journal ON pages (journal_day) WHERE journal_day IS NOT NULL;

    CREATE TABLE "blocks" (
        id TEXT PRIMARY KEY REFERENCES nodes (id) ON DELETE CASCADE,
        page TEXT,
        parent TEXT NOT NULL,
        order_key TEXT NOT NULL,
        content TEXT NOT NULL,
        collapsed INTEGER NOT NULL DEFAULT 0
    ) WITHOUT ROWID;
    CREATE INDEX blocks_parent ON blocks (parent, order_key, id);
    CREATE INDEX blocks_page ON blocks (page);

    CREATE TABLE "properties" (
        node TEXT NOT NULL REFERENCES nodes (id) ON DELETE CASCADE,
        key TEXT NOT NULL,
        member TEXT NOT NULL DEFAULT '',
        type TEXT,
        value_text TEXT,
        value BLOB,
        PRIMARY KEY (node, key, member)
    ) WITHOUT ROWID;
    CREATE INDEX properties_key ON properties (key, value_text) WHERE value IS NOT NULL;

    CREATE TABLE refs (
        source TEXT NOT NULL REFERENCES nodes (id) ON DELETE CASCADE,
        position INTEGER NOT NULL,
        target_name TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('link', 'tag')),
        PRIMARY KEY (source, position)
    ) WITHOUT ROWID;
    CREATE INDEX refs_target ON refs (target_name);

    CREATE TABLE "legacy_changes" (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        at INTEGER NOT NULL,
        principal TEXT NOT NULL,
        cause TEXT NOT NULL,
        edit TEXT NOT NULL,
        payload BLOB NOT NULL
    );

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
"#;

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

/// Version 5: the peer-to-peer sharing tables and the peer replica's host keys go, as a graph's
/// access list now lives with the server that shares it.
const V5: &str = r"
    DROP TABLE IF EXISTS peers;
    DROP TABLE IF EXISTS invites;
    DELETE FROM sync_state WHERE key IN ('remote', 'remote_addresses');
";

/// Version 6: a page's `title` column holds its own name, `Acme`, and its whole title,
/// `Projects/Acme`, is built from its `parent` property; until now it held the whole title. Nothing
/// in the tables changes shape, and `meta.page_names` says so. The workspace gives every page from
/// before its own name when it opens the graph, as one recorded edit, so the change syncs like any
/// other; an older build, which would read the names as whole titles, refuses the graph.
const V6: &str = r"
    INSERT INTO meta (key, value) VALUES ('page_names', 'own')
    ON CONFLICT (key) DO UPDATE SET value = excluded.value;
";

/// Receipts belong to a destination. The first link serves the single-link engine.
const V7: &str = r"
    CREATE TABLE sync_links (
        link INTEGER PRIMARY KEY, server TEXT NOT NULL DEFAULT '', account TEXT NOT NULL DEFAULT '',
        graph TEXT NOT NULL, generation TEXT NOT NULL DEFAULT '', cursor INTEGER NOT NULL DEFAULT 0,
        role TEXT NOT NULL DEFAULT '', host_name TEXT NOT NULL DEFAULT '', status TEXT NOT NULL DEFAULT '',
        snapshot_cut INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE sync_acks (
        link INTEGER NOT NULL REFERENCES sync_links(link) ON DELETE CASCADE,
        device TEXT NOT NULL, counter INTEGER NOT NULL, server_seq INTEGER NOT NULL CHECK(server_seq > 0),
        PRIMARY KEY(link, device, counter), UNIQUE(link, server_seq)
    ) WITHOUT ROWID;
    CREATE TABLE sync_refusals (
        link INTEGER NOT NULL REFERENCES sync_links(link) ON DELETE CASCADE,
        device TEXT NOT NULL, counter INTEGER NOT NULL, reason TEXT NOT NULL, retry_at INTEGER,
        PRIMARY KEY(link, device, counter)
    ) WITHOUT ROWID;
    CREATE TABLE host_receipts (
        server_seq INTEGER PRIMARY KEY AUTOINCREMENT, device TEXT NOT NULL, counter INTEGER NOT NULL,
        UNIQUE(device, counter)
    );
    CREATE TABLE deferred (
        device TEXT NOT NULL, counter INTEGER NOT NULL, hlc INTEGER NOT NULL, at INTEGER NOT NULL,
        actor TEXT NOT NULL, cause TEXT NOT NULL, edit TEXT NOT NULL, batch INTEGER NOT NULL, payload BLOB NOT NULL,
        PRIMARY KEY(device, counter)
    ) WITHOUT ROWID;
    CREATE INDEX deferred_time ON deferred(hlc);
    CREATE TABLE ledger (
        entity TEXT NOT NULL, field TEXT NOT NULL, key TEXT NOT NULL, member TEXT NOT NULL,
        hlc INTEGER NOT NULL, device TEXT NOT NULL, counter INTEGER NOT NULL,
        PRIMARY KEY(entity, field, key, member)
    ) WITHOUT ROWID;
    CREATE TABLE movements (
        tree INTEGER NOT NULL, hlc INTEGER NOT NULL, device TEXT NOT NULL, counter INTEGER NOT NULL,
        node TEXT NOT NULL, parent TEXT, order_key TEXT NOT NULL,
        applied INTEGER NOT NULL DEFAULT 0, old_hlc INTEGER, old_device TEXT, old_counter INTEGER,
        PRIMARY KEY(tree, hlc, device, counter)
    ) WITHOUT ROWID;
    CREATE TABLE contributions (
        node TEXT PRIMARY KEY REFERENCES nodes(id) ON DELETE CASCADE, page TEXT, updated_at INTEGER NOT NULL
    ) WITHOUT ROWID;
    CREATE INDEX page_updates ON contributions(page, updated_at);
    INSERT INTO sync_links(link,server,graph,cursor,role,host_name)
        SELECT 1, COALESCE((SELECT value FROM sync_state WHERE key='remote_server'),''),
               COALESCE((SELECT value FROM meta WHERE key='graph_id'),''),
               COALESCE((SELECT value FROM sync_state WHERE key='cursor'),0),
               COALESCE((SELECT value FROM sync_state WHERE key='remote_role'),''),
               COALESCE((SELECT value FROM sync_state WHERE key='remote_host_name'),'');
    INSERT INTO sync_acks SELECT 1,device,counter,server_seq FROM changes
        WHERE server_seq>0 AND (SELECT server FROM sync_links WHERE link=1)<>'';
    INSERT INTO host_receipts SELECT server_seq,device,counter FROM changes
        WHERE server_seq>0 AND (SELECT server FROM sync_links WHERE link=1)='';
    DELETE FROM sync_state WHERE key LIKE 'remote_%' OR key='cursor';
    DROP INDEX changes_unsent;
    ALTER TABLE changes ADD COLUMN provisional INTEGER NOT NULL DEFAULT 0;
    UPDATE changes SET provisional=1 WHERE server_seq=0 AND hlc=0;
    UPDATE sync_links SET snapshot_cut=max(cursor,1),cursor=0 WHERE EXISTS(SELECT 1 FROM changes WHERE provisional=1);
    ALTER TABLE changes DROP COLUMN server_seq;
    CREATE INDEX changes_version ON changes(hlc,device,counter);
";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Sets up a connection that writes a graph.
pub(crate) fn prepare(connection: &Connection) -> Result<()> {
    // FULL Syncs the Log on Every Commit, So a Power Cut Keeps the Last Edit; Commits Are Per Edit, Not Per Keystroke.
    connection.pragma_update(None, "synchronous", "FULL")?;
    connection.pragma_update(None, "foreign_keys", true)?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    Ok(())
}

/// Opens the connection for live readers and brings the database to [`VERSION`], reporting how it
/// opened as a Harmos [`OpenOutcome`]. A database this build cannot read, written by a newer build
/// or not a graph at all, is refused untouched.
///
/// WAL lets agents and other tools read while the app writes; a reader sees whole transactions only.
pub fn migrate(connection: &mut Connection) -> Result<OpenOutcome> {
    let found = classify(connection)?;
    connection.pragma_update(None, "journal_mode", "WAL")?;
    prepare(connection)?;
    if found > 0 && found < VERSION {
        back_up(connection, found)?;
    }
    // A Fresh Graph Starts at Version 3; Each Later Step Takes a Graph One Version Up.
    let steps = [(3, V3), (4, V4), (5, V5), (6, V6), (7, V7)];
    let transaction = connection.transaction()?;
    for (version, sql) in steps.into_iter().filter(|(version, _)| *version > found) {
        transaction.execute_batch(sql)?;
        transaction.pragma_update(None, "user_version", version)?;
    }
    transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
    transaction.execute(
        "INSERT INTO meta (key, value) VALUES ('schema_version', ?1), ('application', 'kastalia')
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [VERSION.to_string()],
    )?;
    // The Graph and This Device Get Ids Once; Every Operation Carries Them. A Copy of the File Gets
    // a Device Id of Its Own When It First Opens; See `Store::claim_device`.
    transaction.execute(
        "INSERT OR IGNORE INTO meta (key, value) VALUES ('graph_id', ?1), ('device_id', ?2), ('counter', '0'), ('hlc', '0')",
        params![NodeId::generate().to_string(), NodeId::generate().to_string()],
    )?;
    // A Fresh Graph Is Written in Kastalia's Typst Markup From the Start; One From Before Has No
    // Mark Until the Workspace Converts Its Text. See `Store::legacy_markup`.
    if found == 0 {
        transaction.execute(
            "INSERT OR IGNORE INTO meta (key, value) VALUES ('markup', ?1), ('block_refs', ?2), ('files', ?3)",
            [crate::store::MARKUP, crate::store::BLOCK_REFS, crate::store::FILES],
        )?;
    }
    if found < VERSION {
        transaction.execute("UPDATE sync_links SET graph=(SELECT value FROM meta WHERE key='graph_id')", [])?;
        if found > 0 {
            crate::migration::upgrade(&transaction)?;
        }
    }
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

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphs_older_than_the_minimum_are_refused_untouched() {
        for found in 1..MINIMUM {
            let mut connection = Connection::open_in_memory().unwrap();
            connection.execute_batch("CREATE TABLE nodes (id INTEGER PRIMARY KEY)").unwrap();
            connection.pragma_update(None, "user_version", found).unwrap();
            connection.pragma_update(None, "application_id", APPLICATION_ID).unwrap();
            let Err(Error::Incompatible(refusal)) = migrate(&mut connection) else { panic!("version {found} must be refused") };
            assert_eq!(refusal.reason, layout::IncompatibleReason::TooOld);
            let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
            assert_eq!(version, found);
        }
    }

    #[test]
    fn a_version_three_graph_gains_file_rows() {
        let mut connection = Connection::open_in_memory().unwrap();
        connection.execute_batch(V3).unwrap();
        connection.pragma_update(None, "user_version", 3).unwrap();
        connection.pragma_update(None, "application_id", APPLICATION_ID).unwrap();
        connection.execute_batch("INSERT INTO meta (key, value) VALUES ('graph_id', '0193b3c4-0000-7000-8000-000000000001')").unwrap();
        let outcome = migrate(&mut connection).unwrap();
        assert!(matches!(outcome, OpenOutcome::Upgraded { from, .. } if from.get() == 3));
        let files: i64 = connection.query_row("SELECT count(*) FROM files", [], |row| row.get(0)).unwrap();
        assert_eq!(files, 0);
        let graph: String = connection.query_row("SELECT value FROM meta WHERE key = 'graph_id'", [], |row| row.get(0)).unwrap();
        assert_eq!(graph, "0193b3c4-0000-7000-8000-000000000001", "an upgraded graph keeps its id");
    }
}
