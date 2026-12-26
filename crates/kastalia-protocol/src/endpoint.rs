/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The endpoint file: how a client on the same machine finds the server for a graph. A server for
// `graph.db` writes `graph.db.endpoint` beside it with its address and token, readable only by its
// user, and removes it on stop. The SDKs read it when given a graph folder instead of an address.
// This is the one definition of the file for the engine and the Rust SDK; the Python SDK reads the
// same TOML.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::io::{Error, ErrorKind, Result, Write};
use std::path::{Path, PathBuf};

// Third Party Imports
use serde::{Deserialize, Serialize};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// What a client needs to reach a local server.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Endpoint {
    /// The server's address, such as `http://127.0.0.1:50211`.
    pub url: String,

    /// The bearer token every call must carry.
    pub token: String,

    /// The serving process.
    pub pid: u32,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Endpoint {
    /// The endpoint file for a graph folder or database file.
    pub fn path_for(graph: &Path) -> PathBuf {
        let database = if graph.is_dir() { graph.join("graph.db") } else { graph.to_owned() };
        let mut name = database.file_name().unwrap_or_default().to_owned();
        name.push(".endpoint");
        database.with_file_name(name)
    }

    /// Reads the endpoint for a graph folder or database file; `None` when nothing serves it.
    pub fn find(graph: &Path) -> Result<Option<Self>> {
        let text = match std::fs::read_to_string(Self::path_for(graph)) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        toml::from_str(&text).map(Some).map_err(|error| Error::new(ErrorKind::InvalidData, error))
    }

    /// Writes the endpoint file for the graph database at `database`, readable and writable only by
    /// this user.
    pub fn write(&self, database: &Path) -> Result<PathBuf> {
        let path = Self::path_for(database);
        let text = toml::to_string(self).map_err(|error| Error::new(ErrorKind::InvalidData, error))?;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&path)?;
        file.write_all(text.as_bytes())?;
        Ok(path)
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
