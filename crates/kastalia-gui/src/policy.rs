/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Machine policy is read before staged updates, then shared by GPUI and background workers.
// It is independent of the organization pack and never supplies a plugin approval.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

// Third Party Imports
use gpui_kit::{App, Global};
use kastalia_plugins::PackageRule;
use serde::Deserialize;
use tonic::transport::Uri;

// Local Imports
use crate::settings::Settings;

/* === Constants === */

const SERVER_DENIED: &str = "Your organization does not allow connections to this server.";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The effective restrictions. A missing file leaves every normal app check in place.
#[derive(Clone, Default)]
pub(crate) struct Policy {
    notice: Option<String>,
    rules: Rules,
    values: Settings,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Rules {
    plugins: Plugins,
    servers: Servers,
    updates: Updates,
    agents: Agents,
    settings: toml::Table,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Plugins {
    allow: Option<Vec<PackageRule>>,
    block: Vec<PackageRule>,
    install: Option<bool>,
    developer_mode: Option<bool>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Servers {
    allow: Option<Vec<String>>,
    share_from_this_pc: Option<bool>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Updates {
    mode: Option<Mode>,
    feed: Option<String>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Agents {
    pairing: Option<bool>,
}

/* === Enums === */

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Automatic,
    Manual,
    Off,
}

/* === Traits === */

/* === Implementations === */

impl Global for Policy {}

impl Policy {
    fn load(path: &Path) -> Self {
        let read = match std::fs::read_to_string(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            result => result.map_err(|error| error.to_string()),
        };
        match read.and_then(|source| Self::parse(&source)) {
            Ok(mut policy) => {
                policy.notice = Some(format!("Organization policy applies · {}", path.display()));
                policy
            }
            Err(error) => {
                let mut policy = Self::default();
                policy.rules.plugins.allow = Some(Vec::new());
                policy.rules.plugins.install = Some(false);
                policy.rules.servers.allow = Some(Vec::new());
                tracing::warn!(%error, path = %path.display(), "cannot load organization policy");
                policy.notice = Some(format!(
                    "Cannot load organization policy from {}. Plugins and server connections are blocked. {error}",
                    path.display()
                ));
                policy
            }
        }
    }

    fn parse(source: &str) -> Result<Self, String> {
        let mut rules: Rules = toml::from_str(source).map_err(|error| error.to_string())?;
        for host in rules.servers.allow.iter_mut().flatten() {
            host.make_ascii_lowercase();
            if !valid_host(host.strip_prefix("*.").unwrap_or(host)) {
                return Err(format!("Invalid server host {host}"));
            }
        }
        let settings = &mut rules.settings;
        if settings.get("plugin_developer_mode").is_some_and(|value| value.as_bool() != Some(false)) {
            return Err("A policy cannot turn on Developer Mode.".into());
        }
        if rules.plugins.developer_mode == Some(false) {
            settings.insert("plugin_developer_mode".into(), false.into());
        }
        if let Some(mode) = rules.updates.mode {
            settings.insert("updates.automatic".into(), (mode == Mode::Automatic).into());
        }
        if let Some(feed) = &rules.updates.feed {
            settings.insert("updates.feed".into(), feed.clone().into());
        }
        let mut values = Settings::default();
        for (key, value) in settings.iter() {
            read_setting(&mut values, key, value.clone()).map_err(|error| format!("{key} · {error}"))?;
        }
        if values.updates.feed.as_deref().is_some_and(|feed| web_host(feed).is_none()) {
            return Err("Invalid update feed URL.".into());
        }
        if values.editor.remind_at > 23
            || !(0.5..=3.).contains(&values.playback.speed)
            || !(0. ..=1.).contains(&values.playback.volume)
            || !values.speech.rate.is_finite()
            || values.zoom.is_some_and(|zoom| {
                let (min, max) = crate::theme::ZOOM_RANGE;
                !(min..=max).contains(&(f32::from(zoom) / 100.))
            })
            || values.content_width.is_some_and(|width| {
                let (min, max) = crate::settings::CONTENT_WIDTH_RANGE;
                !(min..=max).contains(&width)
            })
        {
            return Err("A managed setting is out of range.".into());
        }
        Ok(Self { notice: None, rules, values })
    }

    pub(crate) fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub(crate) fn locked(&self, key: &str) -> Option<&toml::Value> {
        self.rules.settings.get(key)
    }

    /// Reapply after a preference change, including shortcuts outside Settings.
    pub(crate) fn apply(&self, settings: &mut Settings) {
        self.copy_locked(settings, &self.values);
    }

    /// Keep the person's own values on disk, so removing a lock restores them.
    pub(crate) fn personal(&self, settings: &Settings, path: &Path) -> Settings {
        let mut saved = settings.clone();
        if !self.rules.settings.is_empty() {
            self.copy_locked(&mut saved, &Settings::load_personal(path));
        }
        saved
    }

    pub(crate) fn plugins(&'static self, developer_mode: bool) -> kastalia_plugins::runtime::Policy {
        kastalia_plugins::runtime::Policy {
            developer_mode: developer_mode && self.locked("plugin_developer_mode").is_none(),
            install: self.install(),
            allows: Box::new(move |id, publisher, digest| {
                (publisher.is_some() || self.locked("plugin_developer_mode").is_none()) && self.rules.plugins.allows(id, publisher, digest)
            }),
        }
    }

    pub(crate) fn install(&self) -> bool {
        self.rules.plugins.install != Some(false)
    }

    pub(crate) fn server(&self, url: &str) -> Result<(), String> {
        let Some(allowed) = &self.rules.servers.allow else { return Ok(()) };
        if let Some(host) = web_host(url)
            && allowed.iter().any(|pattern| matches_host(pattern, &host))
        {
            return Ok(());
        }
        Err(SERVER_DENIED.into())
    }

    pub(crate) fn share(&self) -> Result<(), String> {
        if self.rules.servers.share_from_this_pc == Some(false) {
            return Err("Your organization has disabled sharing from this device.".into());
        }
        Ok(())
    }

    pub(crate) fn pairing(&self) -> bool {
        self.rules.agents.pairing != Some(false)
    }

    pub(crate) fn updates_off(&self) -> bool {
        self.rules.updates.mode == Some(Mode::Off)
    }

    pub(crate) fn feed(&self) -> Option<&str> {
        self.values.updates.feed.as_deref()
    }
}

impl Plugins {
    fn allows(&self, id: &str, publisher: Option<&str>, digest: &str) -> bool {
        let matches = |entry: &PackageRule| entry.matches(id, publisher, digest);
        !self.block.iter().any(matches) && self.allow.as_ref().is_none_or(|list| list.iter().any(matches))
    }
}

/* === Public Functions === */

/// The same snapshot is available before GPUI starts and on the sync and plugin threads.
pub(crate) fn get() -> &'static Policy {
    static POLICY: OnceLock<Policy> = OnceLock::new();
    POLICY.get_or_init(|| Policy::load(&location()))
}

pub(crate) fn install(cx: &mut App) {
    cx.set_global(get().clone());
}

/* === Private Functions === */

fn location() -> PathBuf {
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("KASTALIA_POLICY") {
        return path.into();
    }
    #[cfg(windows)]
    let folder = crate::system::known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_ProgramData)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
        .join("Kastalia");
    #[cfg(target_os = "macos")]
    let folder = PathBuf::from("/Library/Application Support/Kastalia");
    #[cfg(not(any(windows, target_os = "macos")))]
    let folder = PathBuf::from("/etc/kastalia");
    folder.join("policy.toml")
}

fn valid_host(host: &str) -> bool {
    host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

/// Parse the same URI as the transport. A tunnel address has no web host.
fn web_host(url: &str) -> Option<String> {
    let uri = url.parse::<Uri>().ok()?;
    if !matches!(uri.scheme_str(), Some("http" | "https")) || uri.authority()?.as_str().contains('@') {
        return None;
    }
    let host = uri.host()?.trim_end_matches('.').to_ascii_lowercase();
    (valid_host(&host) || host.parse::<std::net::Ipv6Addr>().is_ok()).then_some(host)
}

fn matches_host(pattern: &str, host: &str) -> bool {
    match pattern.strip_prefix('*') {
        Some(suffix) => host.len() > suffix.len() && host.ends_with(suffix),
        None => host == pattern,
    }
}

/// The personal preferences, separate from recent graphs, approval records and other bookkeeping.
/// Use each field's settings.toml type for validation and the same list to restore it on save.
macro_rules! preferences {
    ($($name:literal => $($field:ident).+),+ $(,)?) => {
        fn read_setting(settings: &mut Settings, key: &str, value: toml::Value) -> Result<(), String> {
            match key {
                $($name => settings.$($field).+ = value.try_into().map_err(|error: toml::de::Error| error.to_string())?,)+
                _ => return Err("Unknown personal setting".into()),
            }
            Ok(())
        }

        impl Policy {
            fn copy_locked(&self, target: &mut Settings, source: &Settings) {
                for key in self.rules.settings.keys() {
                    match key.as_str() {
                        $($name => target.$($field).+.clone_from(&source.$($field).+),)+
                        _ => unreachable!("validated at launch"),
                    }
                }
            }
        }
    };
}

preferences! {
    "theme" => theme,
    "hidden" => hidden,
    "right_sidebar" => right_sidebar,
    "panel" => panel,
    "zoom" => zoom,
    "content_width" => content_width,
    "wide_mode" => wide_mode,
    "library" => library,
    "name" => name,
    "plugin_developer_mode" => plugin_developer_mode,
    "export_template" => export_template,
    "typst_editor" => typst_editor,
    "playback.volume" => playback.volume,
    "playback.speed" => playback.speed,
    "playback.remember_positions" => playback.remember_positions,
    "updates.automatic" => updates.automatic,
    "updates.feed" => updates.feed,
    "lock.enabled" => lock.enabled,
    "lock.after" => lock.after,
    "lock.with" => lock.with,
    "editor.reminders" => editor.reminders,
    "editor.remind_at" => editor.remind_at,
    "editor.collapsed" => editor.collapsed,
    "editor.prune_journals" => editor.prune_journals,
    "editor.vim" => editor.vim,
    "spelling.enabled" => spelling.enabled,
    "spelling.languages" => spelling.languages,
    "spelling.autocorrect" => spelling.autocorrect,
    "speech.rate" => speech.rate,
    "speech.language" => speech.language,
    "speech.listen_language" => speech.listen_language,
    "speech.recognizer" => speech.recognizer,
    "speech.translator" => speech.translator,
    "speech.voices" => speech.voices,
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_is_unrestricted_but_invalid_and_unreadable_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.toml");
        let absent = Policy::load(&path);
        assert!(absent.notice().is_none() && absent.install());
        assert!(absent.server("iroh:any").is_ok());
        std::fs::write(&path, "[plugins]\ninstal = false").unwrap();
        for file in [path.as_path(), dir.path()] {
            let broken = Policy::load(file);
            assert!(broken.notice().unwrap().contains(&file.display().to_string()));
            assert!(!broken.install() && !broken.rules.plugins.allows("org.test", None, ""));
            assert!(broken.server("https://a.example").is_err());
        }
    }

    #[test]
    fn unknown_keys_and_invalid_values_are_errors() {
        for text in [
            "typo = 1",
            "plugins.signed = true",
            "servers.host = 'a'",
            "agents.pair = true",
            "updates.url = 'a'",
            "updates.mode = 'never'",
            "updates.feed = 'broken'",
            "servers.allow = ['*example.org']",
            "settings.'lock.aftre' = 5",
            "settings.'lock.enabled' = 1",
            "settings.plugin_developer_mode = true",
            "plugins.block = ['digest:sha256:abc']",
        ] {
            assert!(Policy::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn allow_is_optional_and_block_wins() {
        let digest = "af".repeat(32);
        let policy = Policy::parse(&format!(
            r#"
            [plugins]
            allow = ["publisher:key", "digest:sha256:{digest}"]
            block = ["publisher:key/org.blocked"]
        "#
        ))
        .unwrap();
        let plugins = policy.rules.plugins;
        assert!(plugins.allows("org.other", Some("key"), ""));
        assert!(!plugins.allows("org.blocked", Some("key"), &digest));
        assert!(plugins.allows("org.other", None, &digest));
        assert!(!plugins.allows("org.other", None, ""));
        assert!(!Policy::parse("plugins.allow = []").unwrap().rules.plugins.allows("org.other", None, &digest));
    }

    #[test]
    fn server_patterns_match_only_the_host_and_require_a_subdomain() {
        let policy = Policy::parse("servers.allow = ['sync.example', '*.Example.com']").unwrap();
        for url in ["https://SYNC.example:8080", "https://a.b.example.com/path", "http://a.example.com"] {
            assert!(policy.server(url).is_ok(), "{url}");
        }
        for url in [
            "https://example.com",
            "https://badexample.com",
            "https://sync.example@bad.com",
            "https://a.example.com.evil",
            "https://evil/sync.example",
            "iroh:sync.example",
        ] {
            assert!(policy.server(url).is_err(), "{url}");
        }
    }

    #[test]
    fn restrictions_override_preferences_without_replacing_them() {
        let policy = Policy::parse(
            r#"
            plugins.developer_mode = false
            plugins.install = false
            agents.pairing = false
            servers.share_from_this_pc = false
            updates.mode = "off"
            updates.feed = "https://updates.example/feed"
            [settings]
            "lock.enabled" = true
            "lock.after" = 10
            zoom = 110
        "#,
        )
        .unwrap();
        assert!(policy.updates_off() && !policy.install() && !policy.pairing() && policy.share().is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        std::fs::write(&path, "plugin_developer_mode = true\nlock.after = 1").unwrap();
        let mut settings = Settings::load_personal(&path);
        policy.apply(&mut settings);
        assert!(settings.lock.enabled && !settings.plugin_developer_mode && !settings.updates.automatic());
        assert_eq!((settings.lock.after, settings.zoom), (10, Some(110)));
        assert_eq!(settings.updates.feed.as_deref(), Some("https://updates.example/feed"));
        settings.wide_mode = true;
        let personal = policy.personal(&settings, &path);
        assert!(personal.plugin_developer_mode && personal.wide_mode && !personal.lock.enabled);
        assert_eq!(personal.lock.after, 1);
    }
}
