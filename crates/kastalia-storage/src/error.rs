/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Storage failures.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

pub type Result<T, E = Error> = std::result::Result<T, E>;

/* === Structs === */

/* === Enums === */

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Clock(#[from] kastalia_domain::merge::ClockError),

    #[error(transparent)]
    Merge(#[from] kastalia_domain::merge::MergeError),

    #[error("operation identity conflict for {0}:{1}")]
    Conflict(kastalia_domain::NodeId, i64),

    #[error("Missing file {0}")]
    MissingBlob(String),

    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),

    /// The database is not a graph this build can open: written by a newer build, older than the
    /// oldest version it upgrades, or not a graph at all. The file is left untouched.
    #[error(transparent)]
    Incompatible(Box<harmos_storage::Incompatible>),

    #[error("graph database version {found} must be opened for writing once to reach version {supported}")]
    NeedsMigration { found: i64, supported: i64 },

    #[error(transparent)]
    Protocol(#[from] kastalia_protocol::Error),

    #[error("the graph already has content, so it cannot take another graph's id")]
    NotEmpty,

    #[error("backup {path} failed its check: {reason}")]
    Backup { path: String, reason: String },

    #[error("backup file: {0}")]
    Io(#[from] std::io::Error),

    #[error("this relay log belongs to graph {stored}, not {wanted}")]
    ForeignRelay { stored: String, wanted: String },

    /// The writer's last attempt failed; its saves wait in memory and are tried again.
    #[error("{0}")]
    Unsaved(String),

    #[error("stored node {id} has unknown {field} {value:?}")]
    Corrupt { id: String, field: &'static str, value: String },
}

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
