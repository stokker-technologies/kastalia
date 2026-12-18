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
        let _ = save(&registry, config);
    }
    registry
}

/// Moves each loose graph in the data folder (`<name>.db` with `<name>.files` beside it) into a
/// folder of its own in `library`, backing its database up to `<data>/backups` first; the graph
/// once called `graph` becomes `default`. Call only before any graph is open. Also makes sure a
/// default graph is set, preferring `last`, the graph opened last.
pub fn migrate(registry: &mut Registry, config: &Path, data: &Path, library: &Path, last: Option<&str>) {
    let data = std::path::absolute(data).unwrap_or_else(|_| data.to_owned());
    let loose: Vec<String> = registry
        .graphs
        .iter()
        .filter(|graph| graph.path.parent().is_some_and(|parent| same_folder(parent, &data)))
        .map(|graph| graph.name.clone())
        .collect();
    let mut changed = false;
    for name in loose {
        let target = if name == "graph" && registry.get("default").is_none() { "default".to_owned() } else { name.clone() };
        match registry.move_into_folder(&name, &target, library, &data.join("backups")) {
            Ok(path) => {
                tracing::info!(%name, path = %path.display(), "moved a graph into its own folder");
                changed = true;
            }
            Err(error) => tracing::warn!(%error, %name, "cannot move a graph into its own folder; it stays where it is"),
        }
    }
    if registry.default.is_none() {
        let pick = last
            .and_then(|last| registry.get(last))
            .or_else(|| registry.get("default"))
            .or_else(|| registry.graphs.first())
            .map(|graph| graph.name.clone());
        if let Some(name) = pick {
            registry.default = Some(name);
            changed = true;
        }
    }
    if changed {
        let _ = save(registry, config);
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

/* === Private Functions === */

fn same_folder(left: &Path, right: &Path) -> bool {
    let left = std::path::absolute(left).unwrap_or_else(|_| left.to_owned());
    if cfg!(windows) { left.to_string_lossy().eq_ignore_ascii_case(&right.to_string_lossy()) } else { left == right }
}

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
        save(&registry, root).unwrap();
        assert!(prepare(root, root).graphs.is_empty(), "a removed graph is not adopted again");
    }
}
