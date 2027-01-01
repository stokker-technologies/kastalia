/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! One atomic registry per local graph registration and graph identity.

/* === Imports === */

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::package::Package;
use crate::runtime::{Error, Result};
use crate::{Manifest, Permissions};

/* === Structs === */

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Release {
    pub manifest: Manifest,
    pub digest: String,
    /// Recomputed on open against this build's manifest rules.
    #[serde(skip)]
    pub incompatible: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Grant {
    pub publisher: Option<String>,
    pub digest: String,
    pub permissions: Permissions,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Plugin {
    pub current: Release,
    pub previous: Option<Release>,
    pub pending: Option<Release>,
    pub grant: Option<Grant>,
    pub device_key: String,
    pub enabled: bool,

    /// Effective organization restriction, reported by the manager and never persisted.
    #[serde(skip)]
    pub blocked: bool,
}

pub(crate) struct Registry {
    root: PathBuf,
    scope: String,
    pub plugins: BTreeMap<String, Plugin>,

    /// Packages whose record this version cannot read, each with the reason. They need to be installed again.
    pub unreadable: Vec<(String, String)>,
    _lock: File,
}

/* === Implementations === */

impl Release {
    pub(crate) fn new(package: &Package) -> Self {
        Self {
            manifest: package.manifest.clone(),
            digest: package.digest(),
            incompatible: None,
        }
    }

    fn check_installed(&mut self, id: &str, guest: &str) -> Result<()> {
        if self.manifest.id != id
            || self.manifest.guest != guest
            || self.digest.len() != 64
            || !self.digest.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(Error::Invalid("invalid installed release"));
        }
        self.incompatible = self.manifest.validate().err().map(|error| error.to_string());
        Ok(())
    }
}

impl Plugin {
    pub(crate) fn new(current: Release) -> Result<Self> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes)?;
        Ok(Self {
            current,
            previous: None,
            pending: None,
            grant: None,
            device_key: format!("{:032x}", u128::from_be_bytes(bytes)),
            enabled: false,
            blocked: false,
        })
    }

    pub fn approved(&self) -> bool {
        self.grant.as_ref().is_some_and(|grant| {
            grant.publisher.is_none() && grant.digest == self.current.digest && grant.permissions == self.current.manifest.permissions
        })
    }

    pub fn pending_approval(&self) -> Option<&Release> {
        self.pending.as_ref().or_else(|| (!self.approved()).then_some(&self.current))
    }

    pub(crate) fn approve(&mut self, digest: &str) -> Result<()> {
        if self.pending_approval().is_none_or(|release| release.digest != digest) {
            return Err(Error::Denied("stale approval"));
        }
        if let Some(next) = self.pending.take() {
            self.previous = Some(std::mem::replace(&mut self.current, next));
        }
        self.grant = Some(Grant {
            publisher: None,
            digest: digest.into(),
            permissions: self.current.manifest.permissions.clone(),
        });
        Ok(())
    }

    pub(crate) fn releases(&self) -> impl Iterator<Item = &Release> {
        std::iter::once(&self.current).chain(&self.previous).chain(&self.pending)
    }
}

impl Registry {
    pub fn open(data: &Path, registration: &str, graph: &str) -> Result<Self> {
        if registration.is_empty() || graph.is_empty() {
            return Err(Error::Invalid("missing graph registration or graph id"));
        }
        let identity = serde_json::to_vec(&(registration, graph))?;
        let scope = harmos_runtime::bundle::digest(&identity);
        let root = std::path::absolute(data)?.join("plugins").join(&scope);
        fs::create_dir_all(&root)?;
        let lock = File::options().create(true).truncate(false).read(true).write(true).open(root.join("lock"))?;
        lock.try_lock().map_err(|_| Error::Denied("plugin manager already open"))?;
        let stored: BTreeMap<String, serde_json::Value> = match File::open(root.join("registry.json")) {
            Ok(file) => serde_json::from_reader(file)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e.into()),
        };
        let (mut plugins, mut unreadable) = (BTreeMap::<String, Plugin>::new(), Vec::new());
        for (id, mut record) in stored {
            modernize(&mut record);
            match serde_json::from_value(record) {
                Ok(plugin) => _ = plugins.insert(id, plugin),
                Err(error) => unreadable.push((id, error.to_string())),
            }
        }
        let mut guests = HashSet::new();
        for (id, plugin) in &mut plugins {
            // Cleanup still uses the package id as a directory name.
            plugin.current.manifest.validate_id()?;
            let guest = plugin.current.manifest.guest.clone();
            if !guests.insert(guest.clone()) {
                return Err(Error::Invalid("duplicate guest id"));
            }
            for release in std::iter::once(&mut plugin.current).chain(&mut plugin.previous).chain(&mut plugin.pending) {
                release.check_installed(id, &guest)?;
            }
            if plugin.current.incompatible.is_some() {
                plugin.enabled = false;
            }
        }
        Ok(Self {
            root,
            scope,
            plugins,
            unreadable,
            _lock: lock,
        })
    }

    // An uninstall/reinstall gets a new device key even if credential cleanup failed.
    pub fn secret_key(&self, id: &str) -> Result<String> {
        let plugin = self.get(id)?;
        let identity = serde_json::to_vec(&(&self.scope, id, &plugin.device_key))?;
        Ok(format!("plugin/{}", harmos_runtime::bundle::digest(&identity)))
    }

    pub fn packages(&self) -> PathBuf {
        // A valid dotted package id can itself be "registry.json".
        self.root.join("packages")
    }

    pub fn get(&self, id: &str) -> Result<&Plugin> {
        self.plugins.get(id).ok_or(Error::Invalid("unknown plugin"))
    }

    pub fn save(&mut self, id: &str, plugin: Option<Plugin>) -> Result<()> {
        let mut next = self.plugins.clone();
        if let Some(plugin) = plugin {
            next.insert(id.into(), plugin);
        } else {
            next.remove(id);
        }
        let mut file = tempfile::NamedTempFile::new_in(&self.root)?;
        serde_json::to_writer(&mut file, &next)?;
        file.as_file().sync_all()?;
        file.persist(self.root.join("registry.json")).map_err(|e| e.error)?;
        self.plugins = next;
        Ok(())
    }

    pub fn prune(&self, id: &str) -> Result<()> {
        let plugin = self.get(id)?;
        for entry in fs::read_dir(self.packages().join(id))? {
            let entry = entry?;
            if entry.file_type()?.is_dir() && !plugin.releases().any(|r| entry.file_name() == r.digest.as_str()) {
                fs::remove_dir_all(entry.path())?;
            }
        }
        Ok(())
    }
}

/* === Private Functions === */

/// Drops what versions up to 0.1.13 wrote for every plugin and no manifest has anymore.
fn modernize(record: &mut serde_json::Value) {
    match record {
        serde_json::Value::Object(fields) => {
            fields.retain(|name, value| match name.as_str() {
                "evaluated_anki_notes" => *value != false,
                "actions" => !value.is_null(),
                _ => true,
            });
            fields.values_mut().for_each(modernize);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(modernize),
        _ => {}
    }
}
