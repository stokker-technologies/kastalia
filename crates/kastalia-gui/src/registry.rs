/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Loading and saving the graph list in the config directory.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::Path;

// Third Party Imports
use kastalia_registry::{FILE, Registry};

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// The graph list in `config`, or an empty one when it cannot be read.
pub fn load(config: &Path) -> Registry {
    match Registry::load(&config.join(FILE)) {
        Ok(loaded) => loaded.registry,
        Err(error) => {
            tracing::warn!(%error, "cannot read the graph list");
            Registry::default()
        }
    }
}

/// Writes the graph list. A failure is logged and returned; the list in memory stays usable.
pub fn save(registry: &Registry, config: &Path) -> kastalia_registry::Result<()> {
    let saved = registry.save(&config.join(FILE));
    if let Err(error) = &saved {
        tracing::warn!(%error, "cannot save the graph list");
    }
    saved
}
