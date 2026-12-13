/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Reads the endpoint file a server writes beside a graph's database: `graph.db.endpoint` with the
// server's address and token.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};

// Third Party Imports
use serde::Deserialize;

// Local Imports
use crate::error::{Error, Result};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// What a client needs to reach a local server.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Endpoint {
    /// The server's address, such as `http://127.0.0.1:50211`.
    pub url: String,

    /// The bearer token every call carries.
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

    /// Reads the endpoint of the server for a graph folder or database file.
    pub fn find(graph: &Path) -> Result<Self> {
        let path = Self::path_for(graph);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(Error::NotServed { path: graph.to_owned() }),
            Err(error) => return Err(Error::Endpoint { path, message: error.to_string() }),
        };
        toml::from_str(&text).map_err(|error| Error::Endpoint { path, message: error.to_string() })
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
