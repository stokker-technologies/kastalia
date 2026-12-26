/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Composes the Kastalia graph, its Harmos edit history and SQLite persistence into one workspace.

/* === Modules === */

pub mod application;
pub mod archive;
pub mod error;
pub mod journal;
pub mod project;
pub mod workspace;

/* === Re-Exports === */

pub use error::{Error, Result};
pub use harmos_runtime::state::Reversals;
pub use kastalia_blobs::{BlobStore, Folder, Memory};
pub use kastalia_storage::LinkState;
pub use kastalia_storage::backup;
pub use kastalia_storage::query::{Results as QueryResults, Row as QueryRow};
pub use workspace::{
    Applied, BLOB_TRASH_KEPT, LOCAL, QueryScope, SYNC, Settling, UPKEEP, Workspace, export_file, files_folder, mime, open_copy, run_query,
    store_bytes, store_path, store_path_unconfirmed,
};

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
