/* ***
 *
 * Syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The SQLite schema. Nodes hold pages and blocks alike; properties and references are side tables
// so agents and other tools can query the graph without loading it.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use rusqlite::Connection;

// Local Imports
use crate::error::{Result, StorageError};

/* === Constants === */

pub const VERSION: i64 = 1;

const MIGRATIONS: [&str; 1] = [r"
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
"];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Brings the database to the current schema version.
pub fn migrate(connection: &mut Connection) -> Result<()> {
    connection.pragma_update(None, "journal_mode", "WAL")?;
    connection.pragma_update(None, "foreign_keys", true)?;
    let found: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if found > VERSION {
        return Err(StorageError::UnsupportedVersion { found, supported: VERSION });
    }
    let transaction = connection.transaction()?;
    for (index, migration) in MIGRATIONS.iter().enumerate().skip(usize::try_from(found).unwrap_or(0)) {
        transaction.execute_batch(migration)?;
        transaction.pragma_update(None, "user_version", index as i64 + 1)?;
    }
    transaction.commit()?;
    Ok(())
}

/* === Private Functions === */

/* === Tests === */
