/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Finding the graph a command names: by its name in the app, its folder or its database.

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};

// Local Imports
use kastalia_registry::{DATABASE, FILE, Graph, Registry, config_dir, name_for};

/* === Structs === */

/// A graph named on the command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// Its database, which exists unless the command creates graphs.
    pub path: PathBuf,

    /// Its name in the app, or one made from its path.
    pub name: String,

    /// Its entry in the app's list, when it has one.
    pub registered: Option<Graph>,
}

/* === Implementations === */

impl Target {
    /// The graph `given` names, or the default graph. With `create`, a path with nothing there is
    /// where a new graph goes, and its folder is made.
    pub fn find(given: Option<&Path>, create: bool) -> Result<Self, String> {
        Self::find_in(&registry()?, given, create)
    }

    fn find_in(registry: &Registry, given: Option<&Path>, create: bool) -> Result<Self, String> {
        let Some(given) = given else {
            let default = registry.default.as_deref().and_then(|name| registry.get(name)).or_else(|| registry.graphs.first());
            return default.cloned().map(Self::from).ok_or_else(|| "there is no default graph yet; name a graph".to_owned());
        };
        let is_database = given.is_file() || (!given.is_dir() && given.extension().is_some_and(|extension| extension == "db"));
        let path = if is_database { given.to_owned() } else { given.join(DATABASE) };
        if !path.is_file() {
            // A Graph at the Path Wins Over a Name, as in the Python SDK.
            if let Some(graph) = given.to_str().and_then(|name| registry.get(name)) {
                return Ok(graph.clone().into());
            }
            if !create {
                return Err(format!(
                    "no graph is named {0} and none is at that path; `kastalia graphs` lists the names, and --create makes a new graph",
                    given.display()
                ));
            }
            if let Some(folder) = path.parent().filter(|folder| !folder.as_os_str().is_empty()) {
                std::fs::create_dir_all(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
            }
        }
        Ok(match registry.find_path(&path) {
            Some(graph) => graph.clone().into(),
            None => Self {
                name: name_for(&path),
                path,
                registered: None,
            },
        })
    }
}

impl From<Graph> for Target {
    fn from(graph: Graph) -> Self {
        Self {
            path: graph.path.clone(),
            name: graph.name.clone(),
            registered: Some(graph),
        }
    }
}

/* === Public Functions === */

/// The app's graph list.
pub fn registry() -> Result<Registry, String> {
    let path = config_dir().join(FILE);
    Registry::load(&path).map(|loaded| loaded.registry).map_err(|error| format!("{}: {error}", path.display()))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_graph_by_name_folder_and_database() {
        let folder = tempfile::tempdir().unwrap();
        let mut registry = Registry::default();
        let database = registry.create_in("Notes", folder.path()).unwrap().path.clone();
        std::fs::write(&database, "").unwrap();
        for given in [None, Some(Path::new("notes")), database.parent(), Some(database.as_path())] {
            let found = Target::find_in(&registry, given, false).unwrap();
            assert_eq!((found.name.as_str(), &found.path), ("Notes", &database), "{given:?}");
            assert!(found.registered.is_some());
        }
    }

    #[test]
    fn a_missing_graph_is_an_error_unless_created() {
        let folder = tempfile::tempdir().unwrap();
        let registry = Registry::default();
        let missing = folder.path().join("sevre");
        assert!(Target::find_in(&registry, Some(&missing), false).unwrap_err().contains("--create"));
        assert!(!missing.exists(), "a mistyped name leaves nothing behind");
        let created = Target::find_in(&registry, Some(&missing), true).unwrap();
        assert_eq!((created.path, created.name.as_str()), (missing.join(DATABASE), "sevre"));
        assert!(missing.is_dir());
        assert_eq!(Target::find_in(&registry, Some(&folder.path().join("loose.db")), true).unwrap().path, folder.path().join("loose.db"));
        assert!(Target::find_in(&registry, None, true).is_err());
    }
}
