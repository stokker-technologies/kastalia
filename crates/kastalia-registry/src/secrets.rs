/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Remote credentials: the OS keychain, or this session only when there is none.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::sync::Mutex;

// Third Party Imports

// Local Imports
use crate::Result;

/* === Constants === */

/// The keychain service every Kastalia credential is filed under.
pub const SERVICE: &str = "kastalia";

/// The service credentials were filed under before Syllogos became Kastalia; read once and copied.
const LEGACY_SERVICE: &str = "syllogos";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The OS keychain: Credential Manager on Windows, Keychain on macOS, the Secret Service on Linux.
/// When it cannot be reached, secrets are kept for this session only and never written anywhere.
#[derive(Default)]
pub struct Keychain {
    session: Session,
}

/// Secrets in memory, gone when the app quits.
#[derive(Default)]
pub struct Session {
    secrets: Mutex<HashMap<String, String>>,
}

/* === Enums === */

/// Where a secret was saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Saved {
    Keychain,
    /// No keychain could be reached; the secret lasts until the app quits.
    Session,
}

/* === Traits === */

/// A store of secrets by key.
pub trait Secrets: Send + Sync {
    fn get(&self, key: &str) -> Option<String>;

    fn set(&self, key: &str, secret: &str) -> Result<Saved>;

    fn delete(&self, key: &str) -> Result<()>;
}

/* === Implementations === */

impl Secrets for Keychain {
    fn get(&self, key: &str) -> Option<String> {
        self.session.get(key).or_else(|| keyring::Entry::new(SERVICE, key).and_then(|entry| entry.get_password()).ok()).or_else(|| {
            let secret = keyring::Entry::new(LEGACY_SERVICE, key).and_then(|entry| entry.get_password()).ok()?;
            // Copy Forward; the Old Entry Stays Until the User Removes the Graph or Credential.
            let _ = keyring::Entry::new(SERVICE, key).and_then(|entry| entry.set_password(&secret));
            Some(secret)
        })
    }

    fn set(&self, key: &str, secret: &str) -> Result<Saved> {
        match keyring::Entry::new(SERVICE, key).and_then(|entry| entry.set_password(secret)) {
            Ok(()) => {
                self.session.delete(key)?;
                Ok(Saved::Keychain)
            }
            Err(error) => {
                tracing::warn!(%error, "no keychain; keeping the secret for this session");
                self.session.set(key, secret)
            }
        }
    }

    fn delete(&self, key: &str) -> Result<()> {
        self.session.delete(key)?;
        // Or the Legacy Copy Would Bring the Secret Back on the Next Read.
        let _ = keyring::Entry::new(LEGACY_SERVICE, key).and_then(|entry| entry.delete_credential());
        match keyring::Entry::new(SERVICE, key).and_then(|entry| entry.delete_credential()) {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(crate::Error::Keychain(error.to_string())),
        }
    }
}

impl Secrets for Session {
    fn get(&self, key: &str) -> Option<String> {
        self.secrets.lock().ok()?.get(key).cloned()
    }

    fn set(&self, key: &str, secret: &str) -> Result<Saved> {
        if let Ok(mut secrets) = self.secrets.lock() {
            secrets.insert(key.to_owned(), secret.to_owned());
        }
        Ok(Saved::Session)
    }

    fn delete(&self, key: &str) -> Result<()> {
        if let Ok(mut secrets) = self.secrets.lock() {
            secrets.remove(key);
        }
        Ok(())
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
