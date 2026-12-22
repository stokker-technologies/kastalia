/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Plugin manifests and the optional desktop guest runtime.

/* === Modules === */

#[cfg(feature = "runtime")]
mod grants;
#[cfg(feature = "runtime")]
mod host;
#[cfg(feature = "runtime")]
mod http;
#[cfg(feature = "runtime")]
mod operations;
#[cfg(feature = "runtime")]
mod package;
#[cfg(feature = "runtime")]
pub mod runtime;
#[cfg(all(test, feature = "runtime"))]
mod runtime_tests;
#[cfg(feature = "runtime")]
pub mod settings;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashSet;
use std::net::Ipv4Addr;

// Third Party Imports
use semver::Version;
use serde::Deserialize;

// Local Imports

/* === Constants === */

/// Maximum authority a manifest can request through AnkiConnect.
pub const ANKI_ACTIONS: &[&str] = &[
    "version",
    "requestPermission",
    "deckNames",
    "modelNames",
    "modelFieldNames",
    "findNotes",
    "notesInfo",
    "canAddNotesWithErrorDetail",
    "addNotes",
    "updateNoteFields",
    "addTags",
    "storeMediaFile",
    "sync",
];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "runtime", derive(serde::Serialize))]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub guest: String,
    pub name: String,
    pub version: Version,
    pub api: u32,
    pub module: String,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default)]
    pub contributes: Contributions,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "runtime", derive(serde::Serialize))]
#[serde(default, deny_unknown_fields)]
pub struct Permissions {
    pub graph: Option<GraphAccess>,
    pub attachments: Option<Attachments>,
    pub properties: Option<Properties>,
    pub evaluated_anki_notes: bool,
    pub network: Vec<Network>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "runtime", derive(serde::Serialize))]
#[serde(deny_unknown_fields)]
pub struct Network {
    pub scheme: Scheme,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub loopback: bool,
    pub methods: Vec<Method>,
    /// AnkiConnect shorthand for a restriction on the top-level "action".
    pub actions: Option<Vec<String>>,
    pub json: Option<JsonAllowlist>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "runtime", derive(serde::Serialize))]
#[serde(deny_unknown_fields)]
pub struct JsonAllowlist {
    pub field: String,
    pub values: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "runtime", derive(serde::Serialize))]
#[serde(default, deny_unknown_fields)]
pub struct Contributions {
    pub commands: Vec<Command>,
    pub badges: Vec<Badge>,
    pub settings: Option<Settings>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "runtime", derive(serde::Serialize))]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub id: String,
    pub title: String,
    pub slash: Option<String>,
    pub surfaces: Vec<Surface>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "runtime", derive(serde::Serialize))]
#[serde(deny_unknown_fields)]
pub struct Badge {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "runtime", derive(serde::Serialize))]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub schema: u32,
    pub fields: Vec<Setting>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "runtime", derive(serde::Serialize))]
#[serde(deny_unknown_fields)]
pub struct Setting {
    pub id: String,
    pub title: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    pub default: Value,
}

/* === Enums === */

/// A package identity in an organization's allow or block list.
#[derive(Clone, Debug, Deserialize)]
#[serde(try_from = "String")]
pub enum PackageRule {
    Publisher { key: String, id: Option<String> },
    Digest(String),
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid plugin.toml: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("invalid plugin.toml: {0}")]
    Invalid(&'static str),
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "runtime", derive(serde::Serialize))]
#[serde(rename_all = "lowercase")]
pub enum GraphAccess {
    Read,
    Write,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "runtime", derive(serde::Serialize))]
#[serde(rename_all = "lowercase")]
pub enum Attachments {
    Read,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "runtime", derive(serde::Serialize))]
#[serde(rename_all = "lowercase")]
pub enum Properties {
    Own,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "runtime", derive(serde::Serialize))]
#[serde(rename_all = "lowercase")]
pub enum Scheme {
    Http,
    Https,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "runtime", derive(serde::Serialize))]
#[serde(rename_all = "UPPERCASE")]
pub enum Method {
    Post,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "runtime", derive(serde::Serialize))]
#[serde(rename_all = "lowercase")]
pub enum Surface {
    Slash,
    Palette,
    Page,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "runtime", derive(serde::Serialize))]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Text,
    Flag,
    Integer,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "runtime", derive(serde::Serialize))]
#[serde(untagged)]
pub enum Value {
    Text(String),
    Flag(bool),
    Integer(i64),
}

/* === Traits === */

/* === Implementations === */

impl Setting {
    /// Reserve two bytes for the scalar tag on the graph wire.
    fn accepts(&self, value: &Value) -> bool {
        match (&self.kind, value) {
            (Kind::Text, Value::Text(text)) => text.len() <= 4094 && !text.contains(['\0', '\r']),
            (Kind::Flag, Value::Flag(_)) | (Kind::Integer, Value::Integer(_)) => true,
            _ => false,
        }
    }
}

impl TryFrom<String> for PackageRule {
    type Error = &'static str;

    fn try_from(entry: String) -> Result<Self, Self::Error> {
        if let Some(digest) = entry.strip_prefix("digest:sha256:")
            && digest.len() == 64
            && digest.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Ok(Self::Digest(digest.to_ascii_lowercase()));
        }
        if let Some(publisher) = entry.strip_prefix("publisher:") {
            let (key, id) = publisher.split_once('/').map_or((publisher, None), |(key, id)| (key, Some(id)));
            if !key.is_empty() && !key.contains(char::is_whitespace) && id.is_none_or(|id| id.contains('.') && id.split('.').all(kebab)) {
                return Ok(Self::Publisher {
                    key: key.into(),
                    id: id.map(str::to_owned),
                });
            }
        }
        Err("expected publisher:<key>[/<id>] or digest:sha256:<64 hex digits>")
    }
}

impl PackageRule {
    /// Only a pinned publisher can satisfy a publisher rule. Local packages have none.
    pub fn matches(&self, id: &str, publisher: Option<&str>, digest: &str) -> bool {
        match self {
            Self::Publisher { key, id: package } => publisher == Some(key.as_str()) && package.as_deref().is_none_or(|name| name == id),
            Self::Digest(hash) => hash.eq_ignore_ascii_case(digest),
        }
    }
}

impl Manifest {
    /// Parse one package. The installer must also check installed identities and component metadata.
    pub fn parse(source: &str) -> Result<Self, Error> {
        let manifest: Self = toml::from_str(source)?;
        manifest.validate()?;
        Ok(manifest)
    }

    fn validate_id(&self) -> Result<(), Error> {
        if !self.id.contains('.') || !self.id.split('.').all(kebab) {
            return Err(Error::Invalid("expected a dotted package id"));
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), Error> {
        self.validate_id()?;
        if !identifier(&self.guest) {
            return Err(Error::Invalid("expected a Harmos guest id"));
        }
        if !label(&self.name) || self.api != 1 {
            return Err(Error::Invalid("expected a name and api = 1"));
        }
        let stem = self.module.strip_suffix(".wasm").unwrap_or_default();
        if !identifier(&stem.replace('-', "_")) || reserved(stem) {
            return Err(Error::Invalid("expected a portable .wasm file name"));
        }
        let mut endpoints = HashSet::new();
        for network in &self.permissions.network {
            network.validate()?;
            if !endpoints.insert((&network.scheme, &network.host, network.port)) {
                return Err(Error::Invalid("duplicate network endpoint"));
            }
        }
        self.contributes.validate()
    }

    /// A guest id must resolve to exactly one package in a graph.
    pub fn validate_set<'a>(manifests: impl IntoIterator<Item = &'a Self>) -> Result<(), Error> {
        let mut ids = HashSet::new();
        let mut guests = HashSet::new();
        for manifest in manifests {
            manifest.validate()?;
            if !ids.insert(&manifest.id) || !guests.insert(&manifest.guest) {
                return Err(Error::Invalid("duplicate package or guest id"));
            }
        }
        Ok(())
    }
}

impl Network {
    /// The handler must check the actual JSON object against this restriction before sending it.
    pub fn restriction(&self) -> Option<(&str, &[String])> {
        if let Some(actions) = &self.actions {
            return Some(("action", actions));
        }
        self.json.as_ref().map(|list| (list.field.as_str(), list.values.as_slice()))
    }

    fn validate(&self) -> Result<(), Error> {
        let address = self.host.parse::<Ipv4Addr>().ok();
        if address.is_some_and(|ip| ip.is_unspecified()) {
            return Err(Error::Invalid("unspecified IPv4 addresses are not valid network destinations"));
        }
        if address.is_none() && !dns_name(&self.host) || self.port == 0 || self.methods != [Method::Post] {
            return Err(Error::Invalid("expected an exact host, port and POST method"));
        }
        if self.loopback != address.is_some_and(|ip| ip.is_loopback()) {
            return Err(Error::Invalid("loopback requires an explicit loopback IPv4 address and flag"));
        }
        if self.actions.is_some() && self.json.is_some() {
            return Err(Error::Invalid("choose one JSON restriction"));
        }
        if let Some((field, values)) = self.restriction()
            && (!label(field) || values.is_empty() || !values.iter().all(|v| label(v)) || !unique(values))
        {
            return Err(Error::Invalid("expected a JSON field and distinct nonempty strings"));
        }
        let anki = self.actions.is_some() || (self.loopback && self.port == 8765);
        if anki && !self.valid_anki_grant() {
            return Err(Error::Invalid("expected the AnkiConnect endpoint and allowed actions"));
        }
        Ok(())
    }

    fn valid_anki_grant(&self) -> bool {
        self.host == "127.0.0.1"
            && self.scheme == Scheme::Http
            && self.port == 8765
            && matches!(self.restriction(), Some(("action", values)) if values.iter().all(|v| ANKI_ACTIONS.contains(&v.as_str())))
    }
}

impl Contributions {
    fn validate(&self) -> Result<(), Error> {
        let mut commands = HashSet::new();
        let mut slashes = HashSet::new();
        for command in &self.commands {
            if !command.id.split('.').all(kebab) || !label(&command.title) || !commands.insert(&command.id) {
                return Err(Error::Invalid("invalid or duplicate command"));
            }
            if command.surfaces.is_empty()
                || !unique(&command.surfaces)
                || command.surfaces.contains(&Surface::Slash) != command.slash.is_some()
                || command.slash.as_ref().is_some_and(|s| !kebab(s) || !slashes.insert(s))
            {
                return Err(Error::Invalid("invalid command surfaces or slash name"));
            }
        }
        let mut badges = HashSet::new();
        for badge in &self.badges {
            if !kebab(&badge.id) || !badges.insert(&badge.id) {
                return Err(Error::Invalid("invalid or duplicate badge"));
            }
        }
        if let Some(settings) = &self.settings {
            if settings.schema == 0 || !(1..=32).contains(&settings.fields.len()) {
                return Err(Error::Invalid("expected a positive settings schema and 1 to 32 fields"));
            }
            let mut fields = HashSet::new();
            for field in &settings.fields {
                if field.id.len() > 128 || !identifier(&field.id) || !label(&field.title) || !fields.insert(&field.id) {
                    return Err(Error::Invalid("invalid or duplicate setting"));
                }
                if !field.accepts(&field.default) {
                    return Err(Error::Invalid("invalid setting default"));
                }
            }
        }
        Ok(())
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn identifier(value: &str) -> bool {
    value.starts_with(|c: char| c.is_ascii_lowercase()) && value.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn kebab(value: &str) -> bool {
    value.starts_with(|c: char| c.is_ascii_lowercase())
        && value.split('-').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

fn label(value: &str) -> bool {
    !value.trim().is_empty() && !value.contains(char::is_control)
}

fn unique<T: Eq + std::hash::Hash>(items: &[T]) -> bool {
    items.iter().collect::<HashSet<_>>().len() == items.len()
}

fn reserved(stem: &str) -> bool {
    matches!(stem, "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|prefix| stem.strip_prefix(prefix).is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9'])))
}

fn dns_name(host: &str) -> bool {
    let Some((_, suffix)) = host.rsplit_once('.') else { return false };
    host.len() <= 253
        && suffix.bytes().all(|b| b.is_ascii_lowercase())
        && !host.ends_with(".localhost")
        && host.split('.').all(|part| {
            (1..=63).contains(&part.len())
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/* === Tests === */

#[cfg(test)]
mod tests;
