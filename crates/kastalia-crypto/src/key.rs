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
use sha2::Sha256;
use zeroize::{Zeroize, ZeroizeOnDrop};

// Local Imports
use crate::fingerprint::Fingerprint;
use crate::seal::{EXCHANGE_PUBLIC_LEN, ExchangePublic, ExchangeSecret};
use crate::sign::{HybridKey, HybridPublic, HybridSignature, Purpose};
use crate::{Error, Result, secret};

/* === Constants === */

/// Length of every symmetric key and private key seed, in bytes.
pub const KEY_LEN: usize = 32;

/* === Structs === */

/// A 256-bit symmetric key, wiped from memory when dropped.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct Key([u8; KEY_LEN]);

/// An account's private keys on one server, wiped from memory with their seed: X-Wing to receive
/// graph keys, and Ed25519 with ML-DSA-65 to sign its devices and its graphs' member lists. All of
/// them come from one random seed, so the account key is 32 bytes. A share link and a machine's
/// token are such a key too, made from the secret they carry.
#[derive(Clone)]
pub struct AccountKey {
    seed: Key,
}

/// The public half of an [`AccountKey`], which servers and other members may know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountPublic {
    /// What graph keys are sealed to.
    pub exchange: ExchangePublic,

    /// What verifies the account's signatures.
    pub signing: HybridPublic,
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

    fn exchange(&self) -> ExchangeSecret {
        ExchangeSecret::from_seed(&self.seed.derive(b"kastalia account exchange v2"))
    }

    fn signing(&self) -> HybridKey {
        HybridKey::from_seed(self.seed.derive(b"kastalia account signing v2"))
    }

    pub fn public(&self) -> AccountPublic {
        AccountPublic {
            exchange: self.exchange().public(),
            signing: self.signing().public(),
        }
    }

    /// Signs `message` as this account.
    pub fn sign(&self, purpose: Purpose, message: &[u8]) -> Result<HybridSignature> {
        self.signing().sign(purpose, message)
    }

    /// Opens what [`ExchangePublic::seal`] sealed to this account.
    pub fn open(&self, sealed: &[u8], context: &[u8]) -> Result<Vec<u8>> {
        self.exchange().open(sealed, context)
    }

    /// Seals `data` for this account's own devices, such as their names; the server stores it and
    /// cannot read it. `context` names what it is.
    pub fn seal_own(&self, data: &[u8], context: &[u8]) -> Result<Vec<u8>> {
        secret::seal(&self.seed.derive(b"kastalia account data v2"), data, context)
    }

    /// Opens what [`AccountKey::seal_own`] sealed.
    pub fn open_own(&self, sealed: &[u8], context: &[u8]) -> Result<Vec<u8>> {
        secret::open(&self.seed.derive(b"kastalia account data v2"), sealed, context)
    }
}

impl AccountPublic {
    pub fn from_slice(bytes: &[u8]) -> Result<Self> {
        let (exchange, signing) = bytes.split_at_checked(EXCHANGE_PUBLIC_LEN).ok_or(Error::Format("account key"))?;
        Ok(Self {
            exchange: ExchangePublic::from_slice(exchange)?,
            signing: HybridPublic::from_slice(signing)?,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        [self.exchange.as_bytes(), self.signing.as_bytes()].concat()
    }

    /// Checks an account's signature made with [`AccountKey::sign`].
    pub fn verify(&self, purpose: Purpose, message: &[u8], signature: &HybridSignature) -> Result<()> {
        self.signing.verify(purpose, message, signature)
    }

    pub fn fingerprint(&self) -> Fingerprint {
        Fingerprint::of("account", &self.to_bytes())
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

    /// The fingerprint a member list names the key by. It is made from a subkey, so it says nothing
    /// about the key.
    pub fn fingerprint(&self) -> Fingerprint {
        Fingerprint::of("graph key", self.key.derive(b"kastalia graph key fingerprint v2").as_bytes())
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

/* === Crate Functions === */

pub(crate) fn fill_random(bytes: &mut [u8]) -> Result<()> {
    getrandom::fill(bytes).map_err(|_| Error::Random)
}
