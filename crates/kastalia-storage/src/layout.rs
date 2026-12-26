/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The graph database as a Harmos storage layout: the format it declares, how a root opened, and the
// fingerprint `storage.lock` pins per released schema version. Migration itself stays in `schema`.

/* === Modules === */

/* === Re-Exports === */

pub use harmos_storage::{Incompatible, IncompatibleReason, LayoutFingerprint, OpenOutcome, StorageFormat, StorageLayout};

/* === Imports === */

// Standard Library Imports
use std::fmt::Write as _;
use std::num::NonZeroU32;

// Third Party Imports
use harmos_storage::Identifier;
use harmos_storage::StorageFuture;
use rusqlite::Connection;

// Local Imports
use crate::error::Result;
use crate::schema::{APPLICATION_ID, MINIMUM, VERSION};

/* === Constants === */

/// The format id a graph database declares, and that `storage.lock` keys its fingerprints by.
pub const FORMAT: &str = "kastalia.graph";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// How one graph database opened, and its layout as written now. [`crate::Store::layout`] takes it
/// from a live store, so it stays valid after the store moves on.
#[derive(Clone, Debug)]
pub struct GraphLayout {
    outcome: OpenOutcome,
    fingerprint: LayoutFingerprint,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl GraphLayout {
    pub(crate) fn read(connection: &Connection, outcome: OpenOutcome) -> Result<Self> {
        Ok(Self {
            outcome,
            fingerprint: fingerprint(connection)?,
        })
    }

    /// The outcome of the open that produced the store.
    pub fn outcome(&self) -> &OpenOutcome {
        &self.outcome
    }

    /// The digest of the schema as the store holds it now.
    pub fn fingerprint(&self) -> LayoutFingerprint {
        self.fingerprint
    }
}

impl StorageLayout for GraphLayout {
    fn format(&self) -> StorageFormat {
        format()
    }

    fn open_outcome(&self) -> OpenOutcome {
        self.outcome.clone()
    }

    fn layout_fingerprint(&self) -> StorageFuture<'_, LayoutFingerprint> {
        let fingerprint = self.fingerprint;
        Box::pin(async move { Ok(fingerprint) })
    }

    // No Down Steps Are Declared: an Older Build Opens a Backup, Never a Rewritten Graph.
}

/* === Public Functions === */

/// The graph database format: schema [`VERSION`], upgrading roots from [`MINIMUM`].
pub fn format() -> StorageFormat {
    StorageFormat {
        id: Identifier::new(FORMAT).expect("the graph format id is a valid identifier"),
        version: version(VERSION),
        minimum: version(MINIMUM),
    }
}

/// The digest of a graph database's schema: its user version, application id and every table, index
/// and trigger definition by name, with whitespace collapsed. A fresh database and one upgraded to
/// the same version must match; a schema change without a version bump fails `storage.lock`.
pub fn fingerprint(connection: &Connection) -> Result<LayoutFingerprint> {
    let user_version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let application_id: i32 = connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let mut text = format!("user_version {user_version}\napplication_id {application_id:#x}\n");
    let mut statement = connection.prepare(
        "SELECT type, name, tbl_name, COALESCE(sql, '') FROM sqlite_master
         WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let (kind, name, table, sql): (String, String, String, String) = (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
        let _ = writeln!(text, "{kind} {name} on {table}: {}", sql.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    Ok(LayoutFingerprint::of(text.as_bytes()))
}

/* === Private Functions === */

fn version(value: i64) -> NonZeroU32 {
    u32::try_from(value).ok().and_then(NonZeroU32::new).expect("schema versions start at 1")
}

/// The application id a database must carry to be a graph: Kastalia's, or none for a root written
/// before builds stamped it.
pub(crate) fn recognized(application_id: i32) -> bool {
    application_id == 0 || application_id == APPLICATION_ID
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_format_upgrades_every_released_version() {
        let format = format();
        format.validate().unwrap();
        assert_eq!(format.classify(Some(7)).unwrap(), None);
        assert_eq!(format.classify(Some(6)).unwrap(), NonZeroU32::new(6));
        assert_eq!(format.classify(Some(5)).unwrap(), NonZeroU32::new(5));
        assert_eq!(format.classify(Some(4)).unwrap(), NonZeroU32::new(4));
        assert_eq!(format.classify(Some(3)).unwrap(), NonZeroU32::new(3));
        assert_eq!(format.classify(Some(2)).unwrap_err().reason, IncompatibleReason::TooOld);
        assert_eq!(format.classify(Some(8)).unwrap_err().reason, IncompatibleReason::Newer);
    }
}
