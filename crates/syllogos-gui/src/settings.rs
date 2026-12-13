/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// View preferences that are not part of any graph: the theme choice, hidden sidebar sections, the
// open graph and recently visited pages. They live in `settings.toml` in the config directory.
// Graph content, favorites included, goes through edits instead.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

// Third Party Imports
use serde::{Deserialize, Serialize};

// Local Imports

/* === Constants === */

/// How many recent pages the sidebar keeps per graph.
pub const RECENT: usize = 12;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct Settings {
    /// `system`, or the name of a theme to use regardless of the system appearance.
    pub theme: Choice,

    /// The graph to open on start, by name.
    pub graph: Option<String>,

    /// Navigation entries the user hid from the sidebar.
    pub hidden: BTreeSet<String>,

    /// Recently visited page titles per graph, newest first.
    pub recent: BTreeMap<String, Vec<String>>,

    /// Whether the right sidebar is open.
    pub right_sidebar: bool,

    /// How large text is drawn, in percent of normal; none is normal size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zoom: Option<u16>,

    /// The Graph Library: the folder new graphs are created in, when not the data folder's `graphs`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library: Option<PathBuf>,

    /// Agents the person allowed to edit each graph, by graph name and principal.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub agents: BTreeMap<String, BTreeSet<String>>,
}

/* === Enums === */

/// Which theme to show: one following the system's light or dark appearance, or a named one.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    #[default]
    System,

    Named(String),
}

/* === Traits === */

/* === Implementations === */

impl Settings {
    /// Reads the settings, falling back to defaults when the file is missing or unreadable.
    pub fn load(path: &Path) -> Self {
        let mut settings: Self = std::fs::read_to_string(path).ok().and_then(|text| toml::from_str(&text).ok()).unwrap_or_default();
        // The Built-In Themes Were Once Named Stokker Light and Stokker Dark.
        if let Choice::Named(name) = &mut settings.theme
            && let Some(plain) = name.strip_prefix("Stokker ").filter(|plain| matches!(*plain, "Light" | "Dark"))
        {
            *name = plain.to_owned();
        }
        settings
    }

    pub fn save(&self, path: &Path) {
        let result = toml::to_string_pretty(self)
            .map_err(|error| error.to_string())
            .and_then(|text| std::fs::write(path, text).map_err(|error| error.to_string()));
        if let Err(error) = result {
            tracing::warn!(%error, path = %path.display(), "cannot save settings");
        }
    }

    /// Records a visit to `title` in `graph`'s recent pages.
    pub fn visit(&mut self, graph: &str, title: &str) {
        let recent = self.recent.entry(graph.to_owned()).or_default();
        recent.retain(|existing| !existing.eq_ignore_ascii_case(title));
        recent.insert(0, title.to_owned());
        recent.truncate(RECENT);
    }
}

/* === Public Functions === */

/// Where settings and themes live: `%APPDATA%\Syllogos`, or `$XDG_CONFIG_HOME/syllogos`.
pub fn config_dir() -> PathBuf {
    if let Some(base) = std::env::var_os("SYLLOGOS_CONFIG") {
        return PathBuf::from(base);
    }
    if let Some(base) = std::env::var_os("APPDATA") {
        return PathBuf::from(base).join("Syllogos");
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("syllogos")
}

/// Where new graphs and the log go: `SYLLOGOS_DATA`, the `SYLLOGOS_CONFIG` folder when only that is
/// set, so a moved config never touches the real data, or `%APPDATA%\Syllogos`, or
/// `$XDG_DATA_HOME/syllogos`.
pub fn data_dir() -> PathBuf {
    if let Some(base) = std::env::var_os("SYLLOGOS_DATA").or_else(|| std::env::var_os("SYLLOGOS_CONFIG")) {
        return PathBuf::from(base);
    }
    if let Some(base) = std::env::var_os("APPDATA") {
        return PathBuf::from(base).join("Syllogos");
    }
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("syllogos")
}

/// Where drawn diagrams and other rebuildable files go: `SYLLOGOS_CACHE`, a `cache` folder in the
/// data folder when `SYLLOGOS_DATA` or `SYLLOGOS_CONFIG` moved it, `%LOCALAPPDATA%\Syllogos\Cache`,
/// or `$XDG_CACHE_HOME/syllogos`. Deleting it loses nothing.
pub fn cache_dir() -> PathBuf {
    if let Some(base) = std::env::var_os("SYLLOGOS_CACHE") {
        return PathBuf::from(base);
    }
    if std::env::var_os("SYLLOGOS_DATA").is_some() || std::env::var_os("SYLLOGOS_CONFIG").is_some() {
        return data_dir().join("cache");
    }
    if let Some(base) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(base).join("Syllogos").join("Cache");
    }
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("syllogos")
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn settings_round_trip_and_recent_stays_bounded() {
        let mut settings = Settings {
            theme: Choice::Named("Dark".into()),
            ..Settings::default()
        };
        for index in 0..20 {
            settings.visit("graph", &format!("Page {index}"));
        }
        settings.visit("graph", "page 3");
        settings.hidden.insert("tags".into());
        let loaded: Settings = toml::from_str(&toml::to_string_pretty(&settings).unwrap()).unwrap();
        assert_eq!(loaded, settings);
        assert_eq!(loaded.recent["graph"].len(), RECENT);
        assert_eq!(loaded.recent["graph"][0], "page 3");
    }
}
