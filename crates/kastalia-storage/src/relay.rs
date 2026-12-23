/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A server's log of one end-to-end encrypted graph. The server never holds the graph key, so it
// keeps no graph database: it stores each sealed operation once, exactly as its device signed it,
// numbers it in arrival order and hands it to the graph's other devices. The routing fields stay
// in clear; everything else is ciphertext the devices open and merge.
//
// One `relay.db` per graph folder, beside the graph's sealed `files`.

/* === Imports === */

// Standard Library Imports
use std::path::Path;

// Third Party Imports
use rusqlite::{Connection, OptionalExtension, params};

// Local Imports
use crate::error::Result;
use crate::store::now;

/* === Constants === */

/// The relay database's schema version, kept in `user_version`.
pub const VERSION: i64 = 1;

/// The relay database in a relayed graph's folder.
pub const FILE: &str = "relay.db";

const V1: &str = "
CREATE TABLE meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE envelopes (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    device TEXT NOT NULL,
    counter INTEGER NOT NULL,
    hlc INTEGER NOT NULL,
    epoch INTEGER NOT NULL,
    sealed BLOB NOT NULL,
    signature BLOB NOT NULL,
    signer BLOB NOT NULL,
    uploader TEXT NOT NULL,
    received_at INTEGER NOT NULL,
    UNIQUE (device, counter)
);
";

/* === Structs === */

/// One sealed operation as a device signed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sealed {
    pub device: String,
    pub counter: i64,
    pub hlc: i64,
    pub epoch: u32,
    pub sealed: Vec<u8>,
    pub signature: Vec<u8>,

    /// The device's public signing key.
    pub signer: Vec<u8>,

    /// The relay's number for it, 0 until stored.
    pub seq: i64,
}

/// A graph's relay log.
pub struct Relay {
    connection: Connection,
}

/* === Implementations === */

impl Relay {
    /// Opens or creates the log at `path` for `graph`. Refuses a log of another graph.
    pub fn open(path: impl AsRef<Path>, graph: &str) -> Result<Self> {
        let path = path.as_ref();
        let mut connection = Connection::open(path)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "FULL")?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        let found: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if found > VERSION {
            return Err(crate::Error::NeedsMigration { found, supported: VERSION });
        }
        if found < 1 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(V1)?;
            transaction.execute("INSERT INTO meta (key, value) VALUES ('graph', ?1)", [graph])?;
            transaction.execute("INSERT INTO meta (key, value) VALUES ('generation', lower(hex(randomblob(16))))", [])?;
            transaction.pragma_update(None, "user_version", 1)?;
            transaction.commit()?;
        }
        let stored: String = connection.query_row("SELECT value FROM meta WHERE key = 'graph'", [], |row| row.get(0))?;
        if stored != graph {
            return Err(crate::Error::ForeignRelay { stored, wanted: graph.to_owned() });
        }
        // A Copy or a Restored Backup May Number Again What Devices Already Saw: a New Generation
        // Tells Them to Start Over.
        if let Some(identity) = crate::store::file_identity(path) {
            let recorded: Option<String> =
                connection.query_row("SELECT value FROM meta WHERE key = 'file'", [], |row| row.get(0)).optional()?;
            if recorded.as_deref() != Some(identity.as_str()) {
                if recorded.is_some() {
                    connection.execute("UPDATE meta SET value = lower(hex(randomblob(16))) WHERE key = 'generation'", [])?;
                }
                connection.execute(
                    "INSERT INTO meta (key, value) VALUES ('file', ?1) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    [identity],
                )?;
            }
        }
        Ok(Self { connection })
    }

    /// Stores `envelopes` uploaded by `uploader`, each once. Returns the number of each, whether it
    /// was new or already stored.
    pub fn append(&mut self, uploader: &str, envelopes: &[Sealed]) -> Result<Vec<i64>> {
        let transaction = self.connection.transaction()?;
        let mut numbers = Vec::with_capacity(envelopes.len());
        let received = now();
        for envelope in envelopes {
            let known: Option<i64> = transaction
                .query_row(
                    "SELECT seq FROM envelopes WHERE device = ?1 AND counter = ?2",
                    params![envelope.device, envelope.counter],
                    |row| row.get(0),
                )
                .optional()?;
            let seq = match known {
                Some(seq) => seq,
                None => {
                    transaction.execute(
                        "INSERT INTO envelopes (device, counter, hlc, epoch, sealed, signature, signer, uploader, received_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                        params![
                            envelope.device,
                            envelope.counter,
                            envelope.hlc,
                            envelope.epoch,
                            envelope.sealed,
                            envelope.signature,
                            envelope.signer,
                            uploader,
                            received
                        ],
                    )?;
                    transaction.last_insert_rowid()
                }
            };
            numbers.push(seq);
        }
        transaction.commit()?;
        Ok(numbers)
    }

    /// Whether `device`'s operation `counter` is stored with other bytes than `sealed`: the same id
    /// signed twice over different content, which is an integrity fault.
    pub fn conflicts(&self, envelope: &Sealed) -> Result<bool> {
        let stored: Option<Vec<u8>> = self
            .connection
            .query_row(
                "SELECT sealed FROM envelopes WHERE device = ?1 AND counter = ?2",
                params![envelope.device, envelope.counter],
                |row| row.get(0),
            )
            .optional()?;
        Ok(stored.is_some_and(|stored| stored != envelope.sealed))
    }

    /// Stored operations after `after`, oldest first, at most `limit`.
    pub fn after(&self, after: i64, limit: usize) -> Result<Vec<Sealed>> {
        let mut statement = self.connection.prepare(
            "SELECT seq, device, counter, hlc, epoch, sealed, signature, signer FROM envelopes WHERE seq > ?1 ORDER BY seq LIMIT ?2",
        )?;
        let rows = statement.query_map(params![after, i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
            Ok(Sealed {
                seq: row.get(0)?,
                device: row.get(1)?,
                counter: row.get(2)?,
                hlc: row.get(3)?,
                epoch: row.get(4)?,
                sealed: row.get(5)?,
                signature: row.get(6)?,
                signer: row.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The highest number given out, 0 for an empty log.
    pub fn head(&self) -> Result<i64> {
        Ok(self.connection.query_row("SELECT COALESCE(MAX(seq), 0) FROM envelopes", [], |row| row.get(0))?)
    }

    /// The bytes the log takes up.
    pub fn size(&self) -> Result<u64> {
        let pragma = |name: &str| self.connection.pragma_query_value(None, name, |row| row.get::<_, i64>(0));
        Ok(u64::try_from(pragma("page_count")? * pragma("page_size")?).unwrap_or(0))
    }

    /// A value that changes if the log is replaced, such as by a restore, so devices refill.
    pub fn generation(&self) -> Result<String> {
        Ok(self.connection.query_row("SELECT value FROM meta WHERE key = 'generation'", [], |row| row.get(0))?)
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn sealed(device: &str, counter: i64, bytes: &[u8]) -> Sealed {
        Sealed {
            device: device.to_owned(),
            counter,
            hlc: counter,
            epoch: 0,
            sealed: bytes.to_vec(),
            signature: vec![1; 64],
            signer: vec![2; 32],
            seq: 0,
        }
    }

    #[test]
    fn operations_are_numbered_once_in_arrival_order() {
        let folder = tempfile::tempdir().unwrap();
        let mut relay = Relay::open(folder.path().join(FILE), "g1").unwrap();
        assert_eq!(relay.head().unwrap(), 0);
        let empty = relay.size().unwrap();
        assert_eq!(relay.append("a", &[sealed("d1", 1, b"x"), sealed("d2", 1, b"y")]).unwrap(), [1, 2]);
        assert_eq!(relay.append("a", &[sealed("d1", 1, b"x"), sealed("d1", 2, b"z")]).unwrap(), [1, 3]);
        relay.append("a", &[sealed("d3", 1, &[7; 100_000])]).unwrap();
        // The Last Bytes Fit in a Page the Log Has Already, So It Grows by a Little Less.
        assert!(relay.size().unwrap() >= empty + 90_000);
        let stored = relay.after(1, 10).unwrap();
        assert_eq!(stored.iter().map(|envelope| envelope.seq).collect::<Vec<_>>(), [2, 3, 4]);
        assert_eq!(stored[1].sealed, b"z");
        assert!(relay.conflicts(&sealed("d1", 1, b"other")).unwrap());
        assert!(!relay.conflicts(&sealed("d1", 1, b"x")).unwrap());
        let generation = relay.generation().unwrap();
        drop(relay);
        let reopened = Relay::open(folder.path().join(FILE), "g1").unwrap();
        assert_eq!((reopened.head().unwrap(), reopened.generation().unwrap()), (4, generation));
        assert!(Relay::open(folder.path().join(FILE), "g2").is_err());
    }
}
