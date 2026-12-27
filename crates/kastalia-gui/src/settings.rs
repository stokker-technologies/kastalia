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
// Graph content, favorites included, goes through edits instead. The file may be edited by hand while
// the app runs: the app follows it, and writes only the keys it changed itself.

/* === Modules === */

/* === Re-Exports === */

pub use kastalia_registry::{cache_dir, config_dir, data_dir};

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

/// Page text width in pixels at normal text size, excluding the margins.
pub const DEFAULT_CONTENT_WIDTH: u16 = 960;
pub const CONTENT_WIDTH_RANGE: (u16, u16) = (640, 1600);
pub const CONTENT_WIDTH_STEP: u16 = 80;

/// What the app says when it cannot write `settings.toml`, and when it cannot read it any more.
const UNSAVED: &str = "Settings could not be saved. Changes may be lost after restart.";
const UNREADABLE: &str = "settings.toml cannot be read. Kastalia keeps its settings and saves no changes until it is mended.";

/* === Macros === */

/* === Type Aliases === */

/// Changes to `settings.toml` by the path of each key: its new value, or none when it goes.
pub(crate) type Changes = BTreeMap<Vec<String>, Option<toml::Value>>;

/* === Structs === */

/// `settings.toml` as last read or written, with the changes the app could not write yet. The app and
/// anyone else may edit the file: only the keys the app changed are written over what is there.
#[derive(Default)]
pub(crate) struct SettingsFile {
    text: Option<String>,
    table: toml::Table,
    unsaved: Changes,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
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

    /// The preferred text width, retained while Wide Mode is on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_width: Option<u16>,

    /// Whether pages fill the available width.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub wide_mode: bool,

    /// The Graph Library: the folder new graphs are created in, when not the data folder's `graphs`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library: Option<PathBuf>,

    /// The name people see when this person shares a graph or joins one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,

    /// Agents the person allowed to edit each graph, by graph name and principal.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub agents: BTreeMap<String, BTreeSet<String>>,

    /// Whether this device installs and runs plugins that no source has signed.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub plugin_developer_mode: bool,

    /// The PDF template chosen before templates moved to the `typst` folder, until it is copied there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub export_template: Option<String>,

    /// Whether the PDF templates kept beside the settings were copied to the `typst` folder, which
    /// happens once, so one deleted there stays deleted.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub templates_moved: bool,

    /// The editor Typst folders open in.
    #[serde(skip_serializing_if = "TypstEditor::is_default")]
    pub typst_editor: TypstEditor,

    /// Player controls and local listening history.
    #[serde(skip_serializing_if = "Playback::is_default")]
    pub playback: Playback,

    /// How the app looks for new releases.
    #[serde(skip_serializing_if = "Updates::is_default")]
    pub updates: Updates,

    /// App lock: whether Kastalia locks, when, and how it unlocks.
    #[serde(skip_serializing_if = "AppLock::is_default")]
    pub lock: AppLock,

    /// Whether the welcome guide was offered, which happens once, on the first launch.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub welcomed: bool,

    /// The version whose What's New notes were last shown, or counted as seen on a fresh install.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub whats_new: Option<String>,

    /// How the outline and its tasks behave.
    #[serde(skip_serializing_if = "Editor::is_default")]
    pub editor: Editor,

    /// Spell checking: whether it is on, its languages and whether it corrects while typing.
    #[serde(skip_serializing_if = "Spelling::is_default")]
    pub spelling: Spelling,

    /// Text to Speech: the speaking rate and the voice last chosen for each language.
    #[serde(skip_serializing_if = "Speech::is_default")]
    pub speech: Speech,

    /// The languages Translate last used in each graph, by graph name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub translate: BTreeMap<String, LanguagePair>,

    /// What Graph View shows of each graph, by graph name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub graph_view: BTreeMap<String, GraphFilter>,
}

/// The `[spelling]` table.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct Spelling {
    /// Whether misspelled words are underlined while a block is edited.
    pub enabled: bool,

    /// The languages words are checked in, all at once, by dictionary code such as `de-CH`.
    pub languages: Vec<String>,

    /// Whether a misspelled word is replaced by its best guess as soon as it is finished, when that
    /// guess is one letter away.
    pub autocorrect: bool,
}

/// The `[speech]` table.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Speech {
    /// Speed relative to normal, from 0.5 to 1.5.
    pub rate: f32,

    /// The language Text to Speech last used, such as `ru-RU`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,

    /// The language last selected in Speech to Text or Dictate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listen_language: Option<String>,

    /// A provider ID, `unselected` after recovery, or the legacy Google default when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recognizer: Option<String>,

    /// `google` (the legacy default), `local`, or `unselected` after recovery.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translator: Option<String>,

    /// The voice chosen for each language, by its provider's name for it.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub voices: BTreeMap<String, String>,
}

/// A graph's `[graph_view]` entry: what Graph View shows and hides.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct GraphFilter {
    /// Whether journal days are shown; off at first, since they link to nearly everything.
    pub journals: bool,

    /// Whether the pages tags stand for are left out.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hide_tags: bool,

    /// Whether pages without a line to another shown page are left out.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hide_unlinked: bool,

    /// The filter line, in the query language.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub line: String,
}

/// A graph's `[translate]` entry: `from` is empty to detect the language.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct LanguagePair {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub to: String,
}

/// The `[editor]` table.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct Editor {
    /// Whether a desktop notification lists the open tasks scheduled for today or due by today.
    pub reminders: bool,

    /// The hour of the day, local time, from which the day's reminder may show.
    pub remind_at: u8,

    /// Whether opening a page folds every block with children.
    pub collapsed: bool,

    /// Whether past journal days nobody wrote in are deleted when a graph opens.
    pub prune_journals: bool,

    /// Whether Vim mode is on: Escape leaves a block for Normal mode, where letters move between
    /// blocks and act on them.
    pub vim: bool,

    /// The day each graph's reminder last showed, as `YYYY-MM-DD` by graph name, so it shows once a day.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub reminded: BTreeMap<String, String>,
}

/// The `[playback]` table.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Playback {
    pub volume: f32,
    pub speed: f32,
    pub remember_positions: bool,
}

/// The `[updates]` table.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct Updates {
    /// Whether to check on launch and every hour, and download and stage new releases in the
    /// background; unset follows the organization pack's update mode. Read it through [`Updates::automatic`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automatic: Option<bool>,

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

/// The `[lock]` table.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct AppLock {
    /// Whether Kastalia starts locked and locks again when left idle.
    pub enabled: bool,

    /// Idle minutes before it locks; 0 locks as soon as the window loses focus, and
    /// [`AppLock::NEVER`] only at launch and on Lock Now.
    pub after: u32,

    /// How it unlocks.
    pub with: Unlock,
}

/* === Enums === */

/// What unlocks a locked app.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Unlock {
    /// The system's own prompt: Windows Hello or Touch ID, else the account password.
    System,

    /// A PIN kept for this app only.
    Pin,
}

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

    /// The headings of the open page, as a table of contents.
    Outline,
}

/// An editor that can open a Typst folder.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TypstEditor {
    /// What the system opens folders with.
    #[default]
    System,
    Zed,
    VsCode,
}

/* === Traits === */

/* === Implementations === */

impl Panel {
    /// Every panel, in the order View > Panels and the sidebar's tabs list them.
    pub const ALL: [Panel; 3] = [Panel::Pages, Panel::Outline, Panel::AgentEdits];

    /// The panel's name in menus and tabs.
    pub fn title(self) -> &'static str {
        match self {
            Panel::Pages => "Pages",
            Panel::AgentEdits => "Agent Edits",
            Panel::Outline => "Outline",
        }
    }

    fn is_default(&self) -> bool {
        *self == Panel::default()
    }
}

impl TypstEditor {
    pub const ALL: [Self; 3] = [Self::System, Self::Zed, Self::VsCode];

    pub fn title(self) -> &'static str {
        match self {
            Self::System => "System Default",
            Self::Zed => "Zed",
            Self::VsCode => "VS Code",
        }
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            reminders: true,
            remind_at: 9,
            collapsed: false,
            prune_journals: true,
            vim: false,
            reminded: BTreeMap::new(),
        }
    }
}

impl Default for Spelling {
    fn default() -> Self {
        Self {
            enabled: true,
            languages: vec![kastalia_spell::BUNDLED.to_owned()],
            autocorrect: false,
        }
    }
}

impl Spelling {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Editor {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Settings {
    /// Snap hand-edited values to the same steps as the Appearance controls.
    pub fn set_content_width(&mut self, width: u16) {
        let (low, high) = CONTENT_WIDTH_RANGE;
        let width = (width.clamp(low, high) + CONTENT_WIDTH_STEP / 2) / CONTENT_WIDTH_STEP * CONTENT_WIDTH_STEP;
        self.content_width = (width != DEFAULT_CONTENT_WIDTH).then_some(width);
    }

    /// Reads the settings, falling back to defaults when the file is missing or unreadable. A file
    /// that exists but does not parse, such as one with a typo from a hand edit, is first copied aside
    /// as `settings.toml.broken`, so the next save cannot overwrite the only copy of it.
    pub fn load(path: &Path) -> Self {
        let mut settings = Self::load_personal(path);
        crate::policy::get().apply(&mut settings);
        settings
    }

    pub(crate) fn load_personal(path: &Path) -> Self {
        let aside = path.with_extension("toml.broken");
        let parsed = match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str::<Self>(&text).map_err(|error| error.to_string()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.to_string()),
        };
        let failed = parsed.is_err();
        let mut settings = parsed.unwrap_or_else(|error| {
            tracing::warn!(%error, path = %path.display(), "cannot read settings; using defaults");
            if let Err(error) = std::fs::copy(path, &aside) {
                tracing::warn!(%error, "cannot keep a copy of the unreadable settings");
            }
            Self::default()
        });
        settings.settle(failed || aside.exists());
        settings
    }

    /// Brings values read from the file into range. With `recovered`, a file that could not be read was
    /// once kept aside, so a provider that is not named there counts as not chosen.
    fn settle(&mut self, recovered: bool) {
        // The device-local backup also covers defaults saved by an older build
        // after a parse failure. Only an explicit choice may re-enable Google.
        if recovered {
            self.speech.recognizer.get_or_insert_with(|| "unselected".into());
            self.speech.translator.get_or_insert_with(|| "unselected".into());
        }
        if let Some(width) = self.content_width {
            self.set_content_width(width);
        }
        let playback = &mut self.playback;
        playback.volume = if playback.volume.is_nan() { 1. } else { playback.volume.clamp(0., 1.) };
        playback.speed = if playback.speed.is_nan() { 1. } else { playback.speed.clamp(0.5, 3.) };
        // The Built-In Themes Were Once Named Stokker Light and Stokker Dark.
        if let Choice::Named(name) = &mut self.theme
            && let Some(plain) = name.strip_prefix("Stokker ").filter(|plain| matches!(*plain, "Light" | "Dark"))
        {
            *name = plain.to_owned();
        }
    }

    /// What differs from `old`, key by key.
    pub(crate) fn changes_since(&self, old: &Self) -> Result<Changes, toml::ser::Error> {
        let (old, new) = (leaves(toml::Table::try_from(old)?), leaves(toml::Table::try_from(self)?));
        let gone = old.keys().filter(|path| !new.contains_key(*path)).map(|path| (path.clone(), None));
        let set = new.iter().filter(|(path, value)| old.get(*path) != Some(value)).map(|(path, value)| (path.clone(), Some(value.clone())));
        Ok(gone.chain(set).collect())
    }

    /// Records a visit to `title` in `graph`'s recent pages.
    pub fn visit(&mut self, graph: &str, title: &str) {
        let recent = self.recent.entry(graph.to_owned()).or_default();
        recent.retain(|existing| !existing.eq_ignore_ascii_case(title));
        recent.insert(0, title.to_owned());
        recent.truncate(RECENT);
    }
}

impl Default for Speech {
    fn default() -> Self {
        Self {
            rate: 1.,
            language: None,
            listen_language: None,
            recognizer: None,
            translator: None,
            voices: BTreeMap::new(),
        }
    }
}

impl Speech {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            volume: 1.,
            speed: 1.,
            remember_positions: true,
        }
    }
}

impl Playback {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Default for AppLock {
    fn default() -> Self {
        Self {
            enabled: false,
            after: 5,
            with: Unlock::default(),
        }
    }
}

impl AppLock {
    pub const NEVER: u32 = u32::MAX;

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Default for Unlock {
    /// The system prompt where Kastalia can show one; Linux has no common one, so a PIN.
    fn default() -> Self {
        if cfg!(any(target_os = "windows", target_os = "macos")) { Self::System } else { Self::Pin }
    }
}

impl Updates {
    /// Whether updates are checked for and staged in the background: the person's choice, else the
    /// organization pack's mode.
    pub fn automatic(&self) -> bool {
        self.automatic.unwrap_or_else(Self::automatic_by_default)
    }

    /// What the organization pack sets when the person has not chosen.
    pub fn automatic_by_default() -> bool {
        crate::pack::update_policy().mode == crate::pack::UpdateMode::Automatic
    }
}

impl Updates {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl SettingsFile {
    /// Writes `changes`, and earlier ones that could not be written, over what the file holds now, and
    /// returns the settings in it when they were not returned before. The file is replaced through a
    /// temporary one, so a crash or a full disk mid-write leaves the previous settings whole. One with a
    /// mistake in it is left alone until it is mended, unless [`Settings::load`] kept a copy of it aside.
    pub(crate) fn sync(&mut self, path: &Path, changes: Changes) -> Result<Option<Settings>, String> {
        self.unsaved.extend(changes);
        let aside = path.with_extension("toml.broken");
        let mut text = match std::fs::read_to_string(path) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(format!("{UNREADABLE} {error}")),
        };
        if self.unsaved.is_empty() && (text.is_none() || text == self.text) {
            return Ok(None);
        }
        // A File That Is Gone Comes Back Whole.
        let mut table = match text.as_deref().map(|text| toml::from_str::<Settings>(text).and_then(|_| toml::from_str(text))) {
            None => self.table.clone(),
            Some(Ok(table)) => table,
            Some(Err(_)) if std::fs::read_to_string(&aside).ok() == text => {
                if self.unsaved.is_empty() {
                    return Ok(None);
                }
                toml::Table::new()
            }
            Some(Err(error)) => {
                let place = error.to_string().lines().next().unwrap_or_default().to_owned();
                return Err(format!("{UNREADABLE} {place}: {}.", error.message()));
            }
        };
        if !self.unsaved.is_empty() {
            // A Key That Became a Table, or the Other Way Round, Goes Before Its New Form Comes.
            for path in self.unsaved.iter().filter(|(_, value)| value.is_none()).map(|(path, _)| path) {
                remove(&mut table, path);
            }
            for (path, value) in &self.unsaved {
                if let Some(value) = value {
                    insert(&mut table, path, value.clone());
                }
            }
            let written = toml::to_string_pretty(&table).map_err(|error| format!("{UNSAVED} {error}"))?;
            path.parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| write_atomic(path, &written))
                .map_err(|error| format!("{UNSAVED} {error}"))?;
            self.unsaved.clear();
            text = Some(written);
        }
        let mut settings: Settings = table.clone().try_into().map_err(|error| format!("{UNREADABLE} {error}"))?;
        settings.settle(aside.exists());
        (self.text, self.table) = (text, table);
        Ok(Some(settings))
    }
}

/* === Public Functions === */

/// Flush a sibling file before replacing the previous version.
pub(crate) fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    write_synced(&temporary, text)?;
    std::fs::rename(temporary, path)
}

/* === Private Functions === */

/// Writes `text` to `path` and flushes it to disk before returning, so a rename over the old file
/// never exposes a file whose bytes are still in the cache.
fn write_synced(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut file = std::fs::File::create(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

/// Every value in `table` that is not a table itself, by its path.
fn leaves(table: toml::Table) -> BTreeMap<Vec<String>, toml::Value> {
    let mut found = BTreeMap::new();
    for (key, value) in table {
        match value {
            toml::Value::Table(inner) => found.extend(leaves(inner).into_iter().map(|(mut path, value)| {
                path.insert(0, key.clone());
                (path, value)
            })),
            value => {
                found.insert(vec![key], value);
            }
        }
    }
    found
}

/// Sets the key at `path`, making the tables on the way.
fn insert(table: &mut toml::Table, path: &[String], value: toml::Value) {
    match path {
        [] => {}
        [key] => {
            table.insert(key.clone(), value);
        }
        [key, rest @ ..] => {
            let entry = table.entry(key.clone()).or_insert_with(|| toml::Table::new().into());
            if !entry.is_table() {
                *entry = toml::Table::new().into();
            }
            if let Some(inner) = entry.as_table_mut() {
                insert(inner, rest, value);
            }
        }
    }
}

/// Takes the key at `path` out, with the tables it leaves empty.
fn remove(table: &mut toml::Table, path: &[String]) {
    match path {
        [] => {}
        [key] => {
            table.remove(key);
        }
        [key, rest @ ..] => {
            if let Some(inner) = table.get_mut(key).and_then(toml::Value::as_table_mut) {
                remove(inner, rest);
                if inner.is_empty() {
                    table.remove(key);
                }
            }
        }
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    /// Saves `settings` as the app does, over what the file holds.
    fn save(settings: &Settings, path: &Path) {
        let changes = settings.changes_since(&Settings::load(path)).unwrap();
        SettingsFile::default().sync(path, changes).unwrap();
    }

    #[::core::prelude::v1::test]
    fn playback_is_optional_and_bounded() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.toml");
        assert!(!toml::to_string(&Settings::default()).unwrap().contains("playback"));
        std::fs::write(&path, "[playback]\nvolume = -0.1\nspeed = 8\nremember_positions = false").unwrap();
        let settings = Settings::load(&path);
        assert_eq!(
            settings.playback,
            Playback {
                volume: 0.,
                speed: 3.,
                remember_positions: false
            }
        );
        save(&settings, &path);
        assert_eq!(Settings::load(&path), settings);
        std::fs::write(&path, "[playback]\nvolume = nan\nspeed = -1").unwrap();
        assert_eq!(Settings::load(&path).playback, Playback { speed: 0.5, ..Playback::default() });
    }

    #[::core::prelude::v1::test]
    fn content_width_is_optional_stepped_and_bounded() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.toml");
        for (width, expected) in [(0, Some(640)), (919, Some(880)), (920, None), (960, None), (1000, Some(1040)), (u16::MAX, Some(1600))] {
            std::fs::write(&path, format!("content_width = {width}")).unwrap();
            assert_eq!(Settings::load(&path).content_width, expected);
        }
        let defaults = toml::to_string(&Settings::default()).unwrap();
        assert!(!defaults.contains("content_width"));
        assert!(!defaults.contains("wide_mode"));
    }

    #[::core::prelude::v1::test]
    fn settings_round_trip_and_recent_stays_bounded() {
        let mut settings = Settings {
            theme: Choice::Named("Dark".into()),
            content_width: Some(1120),
            wide_mode: true,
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
    fn saving_replaces_the_file_whole_and_a_broken_file_is_kept_aside() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.toml");
        let settings = Settings {
            theme: Choice::Named("Dark".into()),
            ..Settings::default()
        };
        save(&settings, &path);
        assert_eq!(Settings::load(&path), settings);
        assert!(!path.with_extension(format!("{}.tmp", std::process::id())).exists());

        std::fs::write(&path, "theme = [unclosed").unwrap();
        let mut recovered = Settings::load(&path);
        assert_eq!(recovered.speech.recognizer.as_deref(), Some("unselected"));
        assert_eq!(recovered.speech.translator.as_deref(), Some("unselected"));
        recovered.visit("graph", "page");
        save(&recovered, &path);
        assert_eq!(Settings::load(&path), recovered);
        save(&Settings::default(), &path);
        assert_eq!(Settings::load(&path).speech.recognizer.as_deref(), Some("unselected"));
        assert_eq!(Settings::load(&path).speech.translator.as_deref(), Some("unselected"));
        for provider in ["local", "google"] {
            recovered.speech.recognizer = Some("google".into());
            recovered.speech.translator = Some(provider.into());
            save(&recovered, &path);
            assert_eq!(Settings::load(&path), recovered);
        }
        assert_eq!(std::fs::read_to_string(root.path().join("settings.toml.broken")).unwrap(), "theme = [unclosed");
    }

    #[::core::prelude::v1::test]
    fn only_changed_keys_are_written_over_an_outside_edit() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.toml");
        std::fs::write(&path, "theme = \"system\"\nzoom = 120\nlater = \"kept\"\n[editor]\nvim = true").unwrap();
        let mut file = SettingsFile::default();
        let old = file.sync(&path, Changes::new()).unwrap().expect("the first read returns the settings");
        assert_eq!(old, Settings::load(&path));
        assert_eq!(file.sync(&path, Changes::new()), Ok(None), "an unchanged file is not news");

        // Someone Else Changes the Text Size While the App Changes the Theme and Leaves Vim Mode.
        std::fs::write(&path, "theme = \"system\"\nzoom = 150\nlater = \"kept\"\n[editor]\nvim = true").unwrap();
        let mut new = old.clone();
        new.theme = Choice::Named("Dark".into());
        new.editor.vim = false;
        let merged = file.sync(&path, new.changes_since(&old).unwrap()).unwrap().unwrap();
        assert_eq!(merged, Settings { zoom: Some(150), ..new.clone() });
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("later = \"kept\"") && !text.contains("editor"), "{text}");
        assert_eq!(Settings::load(&path), merged);

        // Back From a Table to a Plain Value, Into a File That Is Gone.
        std::fs::remove_file(&path).unwrap();
        assert_eq!(file.sync(&path, Changes::new()), Ok(None), "a missing file changes nothing");
        let back = Settings { theme: Choice::System, ..merged.clone() };
        assert_eq!(file.sync(&path, back.changes_since(&merged).unwrap()), Ok(Some(back.clone())));
        assert_eq!(Settings::load(&path), back);
    }

    #[::core::prelude::v1::test]
    fn a_file_broken_while_the_app_runs_is_left_alone_until_it_is_mended() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.toml");
        std::fs::write(&path, "zoom = 120").unwrap();
        let mut file = SettingsFile::default();
        let old = file.sync(&path, Changes::new()).unwrap().unwrap();
        let new = Settings { wide_mode: true, ..old.clone() };
        for broken in ["zoom = ", "zoom = \"large\""] {
            std::fs::write(&path, broken).unwrap();
            let error = file.sync(&path, new.changes_since(&old).unwrap()).unwrap_err();
            assert!(error.contains("line 1"), "{error}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        }
        std::fs::write(&path, "zoom = 130").unwrap();
        let mended = file.sync(&path, Changes::new()).unwrap().unwrap();
        assert_eq!((mended.zoom, mended.wide_mode), (Some(130), true), "the change made meanwhile is saved");
        assert_eq!(Settings::load(&path), mended);
    }
}
