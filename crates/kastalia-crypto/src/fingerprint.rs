/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Fingerprints of public keys: what member lists name keys by, and what people compare.

/* === Imports === */

// Standard Library Imports
use std::fmt;

// Third Party Imports
use sha2::{Digest, Sha256};

// Local Imports
use crate::{Error, Result};

/* === Structs === */

/// SHA-256 over a key and what kind of key it is. It shows as six groups of five digits, like
/// Signal's safety numbers.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fingerprint([u8; 32]);

/* === Implementations === */

impl Fingerprint {
    /// The fingerprint of `key`, where `kind` names what it is, so that keys of two kinds never
    /// stand for each other.
    pub(crate) fn of(kind: &str, key: &[u8]) -> Self {
        let mut hash = Sha256::new();
        hash.update(b"kastalia fingerprint v2");
        for part in [kind.as_bytes(), key] {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part);
        }
        Self(hash.finalize().into())
    }

    pub fn from_slice(bytes: &[u8]) -> Result<Self> {
        Ok(Self(bytes.try_into().map_err(|_| Error::Format("fingerprint"))?))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, chunk) in self.0.chunks(5).take(6).enumerate() {
            let value = chunk.iter().fold(0u64, |value, byte| (value << 8) | u64::from(*byte));
            if index > 0 {
                f.write_str(" ")?;
            }
            write!(f, "{:05}", value % 100_000)?;
        }
        Ok(())
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fingerprint({self})")
    }
}
