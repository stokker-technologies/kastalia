/* ***
 *
 * kastalia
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

    /// The panel the right sidebar shows.
    #[serde(skip_serializing_if = "Panel::is_default")]
    pub panel: Panel,

    /// How large text is drawn, in percent of normal; none is normal size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zoom: Option<u16>,

    /// The Graph Library: the folder new graphs are created in, when not the data folder's `graphs`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library: Option<PathBuf>,

    /// The name people see when this person shares a graph or joins one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,

    /// Agents the person allowed to edit each graph, by graph name and principal.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub agents: BTreeMap<String, BTreeSet<String>>,

    /// The PDF export template, by name, from the config directory's `templates` folder; none is the
    /// built-in one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub export_template: Option<String>,

    /// How the app looks for new releases.
    #[serde(skip_serializing_if = "Updates::is_default")]
    pub updates: Updates,
}

/// The `[updates]` table.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct Updates {
    /// Whether to look for a new release on launch and once a day.
    pub automatic: bool,

    /// The release feed to ask, when not the project's own; `KASTALIA_UPDATE_FEED` wins over it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feed: Option<String>,

    /// A version the person chose to skip; automatic checks stay quiet about it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skip: Option<String>,

    /// When the feed was last asked, in seconds since the Unix epoch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<u64>,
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

/// A panel of the right sidebar, chosen under View > Panels.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Panel {
    /// Pages opened beside the main column with a shift-click.
    #[default]
    Pages,

    /// What agents changed in the open graph, and how to pair one.
    AgentEdits,
}

/* === Traits === */

/* === Implementations === */

impl Panel {
    /// Every panel, in the order View > Panels and the sidebar's tabs list them.
    pub const ALL: [Panel; 2] = [Panel::Pages, Panel::AgentEdits];

    /// The panel's name in menus and tabs.
    pub fn title(self) -> &'static str {
        match self {
            Panel::Pages => "Pages",
            Panel::AgentEdits => "Agent Edits",
        }
    }

    fn is_default(&self) -> bool {
        *self == Panel::default()
    }
}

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

impl Default for Updates {
    fn default() -> Self {
        Self {
            automatic: true,
            feed: None,
            skip: None,
            checked: None,
        }
    }
}

impl Updates {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/* === Public Functions === */

/// Where settings and themes live: `%APPDATA%\Kastalia`, or `$XDG_CONFIG_HOME/kastalia`.
pub fn config_dir() -> PathBuf {
    if let Some(base) = std::env::var_os("KASTALIA_CONFIG") {
        return PathBuf::from(base);
    }
    if let Some(base) = std::env::var_os("APPDATA") {
        return PathBuf::from(base).join("Kastalia");
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("kastalia")
}

/// Where new graphs and the log go: `KASTALIA_DATA`, the `KASTALIA_CONFIG` folder when only that is
/// set, so a moved config never touches the real data, or `%APPDATA%\Kastalia`, or
/// `$XDG_DATA_HOME/kastalia`.
pub fn data_dir() -> PathBuf {
    if let Some(base) = std::env::var_os("KASTALIA_DATA").or_else(|| std::env::var_os("KASTALIA_CONFIG")) {
        return PathBuf::from(base);
    }
    if let Some(base) = std::env::var_os("APPDATA") {
        return PathBuf::from(base).join("Kastalia");
    }
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("kastalia")
}

/// Where drawn diagrams and other rebuildable files go: `KASTALIA_CACHE`, a `cache` folder in the
/// data folder when `KASTALIA_DATA` or `KASTALIA_CONFIG` moved it, `%LOCALAPPDATA%\Kastalia\Cache`,
/// or `$XDG_CACHE_HOME/kastalia`. Deleting it loses nothing.
pub fn cache_dir() -> PathBuf {
    if let Some(base) = std::env::var_os("KASTALIA_CACHE") {
        return PathBuf::from(base);
    }
    if std::env::var_os("KASTALIA_DATA").is_some() || std::env::var_os("KASTALIA_CONFIG").is_some() {
        return data_dir().join("cache");
    }
    if let Some(base) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(base).join("Kastalia").join("Cache");
    }
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("kastalia")
}

/// Copies a Syllogos install, from before the rename, into the Kastalia folders on the first launch
/// that finds the old folders but not the new ones. The old folders stay as they were, as a backup,
/// and paths into them in `graphs.toml` and `settings.toml` are pointed at the copies. Skipped when
/// `KASTALIA_CONFIG` or `KASTALIA_DATA` moves the folders. Returns what happened, for the log, since
/// it runs before logging starts.
pub fn migrate_legacy() -> Vec<String> {
    if std::env::var_os("KASTALIA_CONFIG").is_some() || std::env::var_os("KASTALIA_DATA").is_some() {
        return Vec::new();
    }
    let mut pairs = vec![(legacy(&config_dir()), config_dir())];
    if !pairs.iter().any(|(_, new)| *new == data_dir()) {
        pairs.push((legacy(&data_dir()), data_dir()));
    }
    let mut report = Vec::new();
    let mut copied = Vec::new();
    for (old, new) in &pairs {
        if !old.is_dir() || new.exists() {
            continue;
        }
        match copy_folder(old, new) {
            Ok(()) => {
                let note = format!(
                    "Copied from {} when Syllogos became Kastalia. The old folder is untouched; delete it once \
                     everything is here.\n",
                    old.display()
                );
                let _ = std::fs::write(new.join("MIGRATED-FROM-SYLLOGOS.txt"), note);
                report.push(format!("copied {} to {}", old.display(), new.display()));
                copied.push((old.clone(), new.clone()));
            }
            Err(error) => report.push(format!("cannot copy {} to {}: {error}", old.display(), new.display())),
        }
    }
    if !copied.is_empty() {
        for file in ["graphs.toml", "settings.toml"] {
            let path = config_dir().join(file);
            if let Err(error) = repoint(&path, &copied) {
                report.push(format!("cannot update paths in {}: {error}", path.display()));
            }
        }
    }
    report
}

/* === Private Functions === */

/// The Syllogos folder a Kastalia folder replaces: the same place with the old name.
fn legacy(path: &Path) -> PathBuf {
    let name = match path.file_name().and_then(|name| name.to_str()) {
        Some("Kastalia") => "Syllogos",
        _ => "syllogos",
    };
    path.with_file_name(name)
}

/// Copies `from` into a new folder `to`, through a temporary sibling so a failed copy leaves no
/// half-filled `to` behind to stop the next attempt.
fn copy_folder(from: &Path, to: &Path) -> std::io::Result<()> {
    let staging =
        to.with_file_name(format!("{}.migrating", to.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()));
    if staging.exists() {
        std::fs::remove_dir_all(&staging)?;
    }
    copy_tree(from, &staging)?;
    std::fs::rename(&staging, to)
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Rewrites paths under the old folders in a TOML file to the same paths under the new ones, in
/// both plain and escaped (doubled backslash) spellings.
fn repoint(path: &Path, moves: &[(PathBuf, PathBuf)]) -> std::io::Result<()> {
    let Ok(mut text) = std::fs::read_to_string(path) else { return Ok(()) };
    let original = text.clone();
    for (old, new) in moves {
        let (old, new) = (old.to_string_lossy(), new.to_string_lossy());
        text = text.replace(&old.replace('\\', "\\\\"), &new.replace('\\', "\\\\")).replace(&*old, &new);
    }
    if text != original { std::fs::write(path, text) } else { Ok(()) }
}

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

    #[::core::prelude::v1::test]
    fn legacy_folders_keep_their_platform_spelling() {
        assert_eq!(legacy(Path::new("/home/a/.config/kastalia")), Path::new("/home/a/.config/syllogos"));
        assert_eq!(legacy(Path::new("/roaming/Kastalia")), Path::new("/roaming/Syllogos"));
    }

    #[::core::prelude::v1::test]
    fn copied_folder_keeps_the_original_and_repoints_paths() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("Syllogos");
        let new = root.path().join("Kastalia");
        std::fs::create_dir_all(old.join("graphs/default")).unwrap();
        std::fs::write(old.join("graphs/default/graph.db"), b"db").unwrap();
        let listed = format!("[[graphs]]\nname = \"default\"\npath = '{}'\n", old.join("graphs/default/graph.db").display());
        std::fs::write(old.join("graphs.toml"), &listed).unwrap();

        copy_folder(&old, &new).unwrap();
        repoint(&new.join("graphs.toml"), &[(old.clone(), new.clone())]).unwrap();

        assert_eq!(std::fs::read(new.join("graphs/default/graph.db")).unwrap(), b"db");
        let rewritten = std::fs::read_to_string(new.join("graphs.toml")).unwrap();
        assert!(rewritten.contains(&new.join("graphs/default/graph.db").display().to_string()));
        assert_eq!(std::fs::read_to_string(old.join("graphs.toml")).unwrap(), listed);
        assert!(!root.path().join("Kastalia.migrating").exists());
    }
}
