/* ***
 *
 * syllogos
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
use syllogos_registry::{FILE, Registry};

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// The graph list in `config`. The first time, before the list exists, `settings.toml` is backed up
/// and the graphs already in `data` are registered where they are; nothing is moved. A graph removed
/// later is not adopted again.
pub fn prepare(config: &Path, data: &Path) -> Registry {
    let path = config.join(FILE);
    let first = !path.exists();
    let mut registry = match Registry::load(&path) {
        Ok(loaded) => loaded.registry,
        Err(error) => {
            tracing::warn!(%error, "cannot read the graph list");
            return Registry::default();
        }
    };
    if first {
        let settings = config.join("settings.toml");
        let backup = config.join("settings.toml.bak");
        if settings.exists()
            && !backup.exists()
            && let Err(error) = std::fs::copy(&settings, &backup)
        {
            tracing::warn!(%error, "cannot back up the settings before registering graphs");
        }
        let adopted = registry.adopt(data);
        tracing::info!(?adopted, "registered existing graphs in place");
        save(&registry, config);
    }
    registry
}

/// Writes the graph list, logging a failure: the list in memory stays usable.
pub fn save(registry: &Registry, config: &Path) {
    if let Err(error) = registry.save(&config.join(FILE)) {
        tracing::warn!(%error, "cannot save the graph list");
    }
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_first_start_backs_up_settings_and_adopts_graphs_in_place() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        std::fs::write(root.join("settings.toml"), "theme = \"system\"\n").unwrap();
        std::fs::write(root.join("graph.db"), b"sqlite").unwrap();

        let registry = prepare(root, root);
        assert_eq!(registry.graphs.len(), 1);
        assert_eq!(std::fs::read_to_string(root.join("settings.toml.bak")).unwrap(), "theme = \"system\"\n");
        assert!(root.join("graph.db").exists(), "the graph stays where it was");

        let mut registry = registry;
        registry.remove("graph").unwrap();
        save(&registry, root);
        assert!(prepare(root, root).graphs.is_empty(), "a removed graph is not adopted again");
    }
}
