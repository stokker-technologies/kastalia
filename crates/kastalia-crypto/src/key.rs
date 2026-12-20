/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Symmetric keys, the account key pair and graph keys with their epochs.

/* === Imports === */

// Third Party Imports
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, ZeroizeOnDrop};

// Local Imports
use crate::{Error, Result};

/* === Constants === */

/// Length of every symmetric key and private key seed, in bytes.
pub const KEY_LEN: usize = 32;

/* === Structs === */

/// A 256-bit symmetric key, wiped from memory when dropped.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct Key([u8; KEY_LEN]);

/// A person's keys, wiped from memory with their seed: X25519 to receive wrapped graph keys and Ed25519 to sign device enrollments
/// and membership changes. Both come from one random seed, so the account key is 32 bytes.
#[derive(Clone)]
pub struct AccountKey {
    seed: Key,
}

/// The public half of an [`AccountKey`], which servers and other members may know.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AccountPublic {
    /// X25519 public key graph keys are sealed to.
    pub exchange: [u8; KEY_LEN],

    /// Ed25519 public key that verifies the account's signatures.
    pub signing: [u8; KEY_LEN],
}

/// A graph's symmetric key for one epoch. A graph starts at epoch 0 and moves to a new random
/// key whenever a member or device loses access; older epochs stay to read older operations.
#[derive(Clone, PartialEq, Eq)]
pub struct GraphKey {
    /// Which key this is; carried in clear on every envelope so readers pick the right one.
    pub epoch: u32,

    /// The key itself.
    pub key: Key,
}

/* === Implementations === */

impl Key {
    /// A fresh key from the system's random source.
    pub fn random() -> Result<Self> {
        let mut bytes = [0; KEY_LEN];
        fill_random(&mut bytes)?;
        Ok(Self(bytes))
    }

    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        Self(bytes)
    }

    /// The key from a slice that must be exactly 32 bytes.
    pub fn from_slice(bytes: &[u8]) -> Result<Self> {
        let bytes: [u8; KEY_LEN] = bytes.try_into().map_err(|_| Error::Format("key"))?;
        Ok(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }

    /// A subkey for one purpose, by HKDF-SHA256 with `info` naming the purpose.
    pub fn derive(&self, info: &[u8]) -> Key {
        let mut out = [0; KEY_LEN];
        Hkdf::<Sha256>::new(None, &self.0).expand(info, &mut out).expect("32 bytes is a valid HKDF length");
        Key(out)
    }
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(..)")
    }
}

impl AccountKey {
    /// A new random account key.
    pub fn generate() -> Result<Self> {
        Ok(Self { seed: Key::random()? })
    }

    /// The account key from its 32-byte seed, as unwrapped from storage.
    pub fn from_seed(seed: Key) -> Self {
        Self { seed }
    }

    /// The seed, for wrapping. Never store it unwrapped outside the OS keychain.
    pub fn seed(&self) -> &Key {
        &self.seed
    }

    pub(crate) fn exchange_secret(&self) -> x25519_dalek::StaticSecret {
        x25519_dalek::StaticSecret::from(*self.seed.derive(b"kastalia account exchange v1").as_bytes())
    }

    pub(crate) fn signing_key(&self) -> ed25519_dalek::SigningKey {
        ed25519_dalek::SigningKey::from_bytes(self.seed.derive(b"kastalia account signing v1").as_bytes())
    }

    pub fn public(&self) -> AccountPublic {
        AccountPublic {
            exchange: x25519_dalek::PublicKey::from(&self.exchange_secret()).to_bytes(),
            signing: self.signing_key().verifying_key().to_bytes(),
        }
    }

    /// Signs `message` as this account, such as a device enrollment or a membership change.
    pub fn sign(&self, message: &[u8]) -> crate::Signature {
        use ed25519_dalek::Signer;
        crate::Signature(self.signing_key().sign(message).to_bytes())
    }

    /// Opens a key or secret sealed to this account with [`crate::seal::seal_to`].
    pub fn open(&self, sealed: &[u8], context: &[u8]) -> Result<Vec<u8>> {
        crate::seal::open_with(&self.exchange_secret(), sealed, context)
    }
}

impl AccountPublic {
    /// Checks an account signature made with [`AccountKey::sign`].
    pub fn verify(&self, message: &[u8], signature: &crate::Signature) -> Result<()> {
        crate::sign::verify_raw(&self.signing, message, signature)
    }
}

impl GraphKey {
    /// A new random key for `epoch`.
    pub fn generate(epoch: u32) -> Result<Self> {
        Ok(Self { epoch, key: Key::random()? })
    }

    /// The key that seals the next epoch, for a rotation.
    pub fn rotate(&self) -> Result<Self> {
        Self::generate(self.epoch.checked_add(1).ok_or(Error::Format("graph key epoch"))?)
    }

    /// The key bytes with the epoch in front, for wrapping to a member.
    pub fn to_bytes(&self) -> [u8; 4 + KEY_LEN] {
        let mut out = [0; 4 + KEY_LEN];
        out[..4].copy_from_slice(&self.epoch.to_be_bytes());
        out[4..].copy_from_slice(self.key.as_bytes());
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != 4 + KEY_LEN {
            return Err(Error::Format("graph key"));
        }
        let epoch = u32::from_be_bytes(bytes[..4].try_into().expect("four bytes"));
        Ok(Self {
            epoch,
            key: Key::from_slice(&bytes[4..])?,
        })
    }
}

impl std::fmt::Debug for GraphKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GraphKey").field("epoch", &self.epoch).finish_non_exhaustive()
    }
}

/* === Public Functions === */

/// A short fingerprint of public keys for people to compare: SHA-256 over the keys, shown as six
/// groups of five digits, like Signal's safety numbers.
pub fn fingerprint(keys: &[&[u8]]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"kastalia fingerprint v1");
    for key in keys {
        hash.update((key.len() as u32).to_be_bytes());
        hash.update(key);
    }
    let digest = hash.finalize();
    digest
        .chunks(5)
        .take(6)
        .map(|chunk| {
            let value = chunk.iter().fold(0u64, |value, byte| (value << 8) | u64::from(*byte));
            format!("{:05}", value % 100_000)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/* === Crate Functions === */

pub(crate) fn fill_random(bytes: &mut [u8]) -> Result<()> {
    getrandom::fill(bytes).map_err(|_| Error::Random)
}
