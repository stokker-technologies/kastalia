/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A key from something short a person types to open this device's own copy, such as the App PIN.
// Argon2id makes every guess cost time and memory. Nothing sent to a server uses it: the Recovery
// Phrase is random and needs no stretching.

/* === Imports === */

// Third Party Imports
use argon2::{Algorithm, Argon2, Version};
use zeroize::Zeroizing;

// Local Imports
use crate::key::KEY_LEN;
use crate::{Error, Key, Result};

/* === Structs === */

/// Argon2id cost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Params {
    pub memory_kib: u32,
    pub passes: u32,
    pub lanes: u32,
}

/* === Public Functions === */

/// The Argon2id key for `password` and `salt`.
pub fn password_key(password: &str, salt: &[u8], params: Params) -> Result<Key> {
    let params = argon2::Params::new(params.memory_kib, params.passes, params.lanes, Some(KEY_LEN)).map_err(|_| Error::Parameters)?;
    let mut key = Zeroizing::new([0; KEY_LEN]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, key.as_mut())
        .map_err(|_| Error::Parameters)?;
    Ok(Key::from_bytes(*key))
}
