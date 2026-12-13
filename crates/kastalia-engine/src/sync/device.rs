/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// This installation's device key: an ed25519 key kept in the app's data folder, which is also its
// peer endpoint id. A copied graph file never carries it, so two devices never share an identity.

/* === Imports === */

// Standard Library Imports
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

// Third Party Imports
use kastalia_transport::SecretKey;

// Local Imports
use crate::error::{Error, Result};

/* === Constants === */

/// The key file's name in the app's data folder.
pub const FILE: &str = "device.key";

/* === Structs === */

/// This installation's identity on peer connections.
#[derive(Clone)]
pub struct Device {
    key: SecretKey,
    path: Option<PathBuf>,
}

/* === Implementations === */

impl Device {
    /// Reads the key at `path`, creating it (readable only by this user) when missing.
    pub fn load_or_create(path: &Path) -> Result<Self> {
        if let Ok(text) = fs::read_to_string(path) {
            let key = parse(text.trim()).ok_or_else(|| Error::Invalid(format!("{} is not a device key", path.display())))?;
            return Ok(Self { key, path: Some(path.to_owned()) });
        }
        let key = SecretKey::generate();
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(path)?;
        file.write_all(hex(&key.to_bytes()).as_bytes())?;
        Ok(Self { key, path: Some(path.to_owned()) })
    }

    /// A fresh key kept nowhere, for tests and throwaway peers.
    pub fn ephemeral() -> Self {
        Self { key: SecretKey::generate(), path: None }
    }

    pub fn key(&self) -> &SecretKey {
        &self.key
    }

    /// The public key, as others see this device.
    pub fn id(&self) -> kastalia_transport::EndpointId {
        self.key.public()
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
}

impl std::fmt::Debug for Device {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Device").field("id", &self.id()).field("path", &self.path).finish()
    }
}

/* === Public Functions === */

/// Lowercase hexadecimal.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/* === Private Functions === */

fn parse(text: &str) -> Option<SecretKey> {
    if text.len() != 64 {
        return None;
    }
    let mut bytes = [0_u8; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(index * 2..index * 2 + 2)?, 16).ok()?;
    }
    Some(SecretKey::from_bytes(&bytes))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_survives_a_reload() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(FILE);
        let first = Device::load_or_create(&path).unwrap();
        let second = Device::load_or_create(&path).unwrap();
        assert_eq!(first.id(), second.id());
    }
}
