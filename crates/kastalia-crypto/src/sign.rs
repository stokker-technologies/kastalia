/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Device signing keys. Every device signs what it writes, over the sealed bytes, so a server or
// peer that cannot read a payload still knows who wrote it and refuses forgeries.

/* === Imports === */

// Third Party Imports
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};

// Local Imports
use crate::key::{KEY_LEN, Key};
use crate::{Error, Result};

/* === Constants === */

pub const SIGNATURE_LEN: usize = 64;

/* === Structs === */

/// A device's private signing key, wiped from memory with its seed. It stays in the device's keychain and is never synced.
#[derive(Clone)]
pub struct DeviceKey {
    seed: Key,
}

/// The public half of a [`DeviceKey`], enrolled with the device's account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DevicePublic(pub [u8; KEY_LEN]);

/// An Ed25519 signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Signature(pub [u8; SIGNATURE_LEN]);

/* === Implementations === */

impl DeviceKey {
    pub fn generate() -> Result<Self> {
        Ok(Self { seed: Key::random()? })
    }

    pub fn from_seed(seed: Key) -> Self {
        Self { seed }
    }

    /// The seed, for the keychain.
    pub fn seed(&self) -> &Key {
        &self.seed
    }

    pub fn public(&self) -> DevicePublic {
        DevicePublic(self.signing_key().verifying_key().to_bytes())
    }

    pub fn sign(&self, message: &[u8]) -> Signature {
        Signature(self.signing_key().sign(message).to_bytes())
    }

    fn signing_key(&self) -> SigningKey {
        SigningKey::from_bytes(self.seed.as_bytes())
    }
}

impl DevicePublic {
    /// Checks a signature, rejecting malleable and small-order forms.
    pub fn verify(&self, message: &[u8], signature: &Signature) -> Result<()> {
        verify_raw(&self.0, message, signature)
    }
}

impl Signature {
    pub fn from_slice(bytes: &[u8]) -> Result<Self> {
        Ok(Self(bytes.try_into().map_err(|_| Error::Format("signature"))?))
    }
}

/* === Crate Functions === */

pub(crate) fn verify_raw(public: &[u8; KEY_LEN], message: &[u8], signature: &Signature) -> Result<()> {
    let key = VerifyingKey::from_bytes(public).map_err(|_| Error::Signature)?;
    key.verify_strict(message, &ed25519_dalek::Signature::from_bytes(&signature.0)).map_err(|_| Error::Signature)
}
