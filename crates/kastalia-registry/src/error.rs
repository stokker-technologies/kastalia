/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Registry and credential failures.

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
    #[error("registry i/o: {0}")]
    Io(#[from] std::io::Error),

    #[error("cannot write the graph list: {0}")]
    Encode(#[from] toml::ser::Error),

    #[error("a graph named {0:?} is already registered")]
    NameTaken(String),

    #[error("no graph is named {0:?}")]
    UnknownGraph(String),

    #[error("a graph needs a name")]
    EmptyName,

    #[error("{0} is already registered as {1:?}")]
    PathTaken(String, String),

    #[error("keychain: {0}")]
    Keychain(String),

    #[error("{0} already holds files")]
    FolderTaken(String),

    #[error("cannot move to the trash: {0}")]
    Trash(String),

    #[error("{0}")]
    Moved(String),
}

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
