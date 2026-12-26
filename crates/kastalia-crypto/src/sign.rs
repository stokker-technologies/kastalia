/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Signing keys. Devices sign every edit with Ed25519, over the sealed bytes, so a server or peer
// that cannot read a payload still knows who wrote it and refuses forgeries. What an account
// vouches for, which are its devices, its keys and its graphs' member lists, is signed with
// Ed25519 and ML-DSA-65 together, and both have to verify.

/* === Imports === */

// Standard Library Imports
use std::fmt;

// Third Party Imports
use aws_lc_rs::signature::{KeyPair, ML_DSA_65, ML_DSA_65_SIGNING, PqdsaKeyPair, UnparsedPublicKey};
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};

// Local Imports
use crate::codec::Writer;
use crate::fingerprint::Fingerprint;
use crate::key::{KEY_LEN, Key};
use crate::seal::{ExchangePublic, ExchangeSecret};
use crate::{Error, Result};

/* === Constants === */

/// Length of a device's Ed25519 signature.
pub const SIGNATURE_LEN: usize = 64;

const ML_DSA_PUBLIC_LEN: usize = 1952;
const ML_DSA_SIGNATURE_LEN: usize = 3309;

/// Length of a [`HybridPublic`] in bytes.
pub const HYBRID_PUBLIC_LEN: usize = KEY_LEN + ML_DSA_PUBLIC_LEN;

/// Length of a [`HybridSignature`] in bytes.
pub const HYBRID_SIGNATURE_LEN: usize = SIGNATURE_LEN + ML_DSA_SIGNATURE_LEN;

/* === Structs === */

/// A device's private keys, wiped from memory with their seed: Ed25519 to sign what it writes and
/// X-Wing to receive a new account key. The seed stays in the device's keychain and is never synced.
#[derive(Clone)]
pub struct DeviceKey {
    seed: Key,
}

/// The public half of a [`DeviceKey`]'s signing key, enrolled with the device's account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DevicePublic(pub [u8; KEY_LEN]);

/// An Ed25519 signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Signature(pub [u8; SIGNATURE_LEN]);

/// A private signing key of both kinds, Ed25519 and ML-DSA-65, from one seed.
#[derive(Clone)]
pub struct HybridKey {
    seed: Key,
}

/// The public half of a [`HybridKey`].
#[derive(Clone, PartialEq, Eq)]
pub struct HybridPublic(Box<[u8; HYBRID_PUBLIC_LEN]>);

/// An Ed25519 signature followed by an ML-DSA-65 one.
#[derive(Clone, PartialEq, Eq)]
pub struct HybridSignature(Box<[u8; HYBRID_SIGNATURE_LEN]>);

/* === Enums === */

/// What a hybrid signature is for. It is signed with the message, so a signature made for one
/// purpose never counts for another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// An account enrolls a device.
    Enrollment,

    /// A Recovery Phrase or a machine's token proves itself to a server.
    SignIn,

    /// An account changes its keys.
    KeyChange,

    /// An owner writes a graph's member list.
    MemberList,

    /// A share link vouches for the account that used it.
    Join,
}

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

    /// The key that opens what is sealed to this device alone.
    pub fn exchange(&self) -> ExchangeSecret {
        ExchangeSecret::from_seed(&self.seed.derive(b"kastalia device exchange v2"))
    }

    fn signing_key(&self) -> SigningKey {
        SigningKey::from_bytes(self.seed.derive(b"kastalia device signing v2").as_bytes())
    }
}

impl DevicePublic {
    /// Checks a signature, rejecting malleable and small-order forms.
    pub fn verify(&self, message: &[u8], signature: &Signature) -> Result<()> {
        verify_ed25519(&self.0, message, &signature.0)
    }
}

impl Signature {
    pub fn from_slice(bytes: &[u8]) -> Result<Self> {
        Ok(Self(bytes.try_into().map_err(|_| Error::Format("signature"))?))
    }
}

impl HybridKey {
    pub(crate) fn from_seed(seed: Key) -> Self {
        Self { seed }
    }

    pub fn public(&self) -> HybridPublic {
        let mut out = Box::new([0; HYBRID_PUBLIC_LEN]);
        out[..KEY_LEN].copy_from_slice(self.ed25519().verifying_key().as_bytes());
        out[KEY_LEN..].copy_from_slice(self.ml_dsa().public_key().as_ref());
        HybridPublic(out)
    }

    /// Signs `message` for `purpose` with both keys.
    pub fn sign(&self, purpose: Purpose, message: &[u8]) -> Result<HybridSignature> {
        let message = purpose.framed(message);
        let mut out = Box::new([0; HYBRID_SIGNATURE_LEN]);
        out[..SIGNATURE_LEN].copy_from_slice(&self.ed25519().sign(&message).to_bytes());
        let written = self.ml_dsa().sign(&message, &mut out[SIGNATURE_LEN..]).map_err(|_| Error::Random)?;
        if written != ML_DSA_SIGNATURE_LEN {
            return Err(Error::Signature);
        }
        Ok(HybridSignature(out))
    }

    fn ed25519(&self) -> SigningKey {
        SigningKey::from_bytes(self.seed.derive(b"kastalia signing ed25519 v2").as_bytes())
    }

    fn ml_dsa(&self) -> PqdsaKeyPair {
        PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, self.seed.derive(b"kastalia signing ml-dsa-65 v2").as_bytes())
            .expect("32 bytes is a valid ML-DSA-65 seed")
    }
}

impl HybridPublic {
    pub fn from_slice(bytes: &[u8]) -> Result<Self> {
        let bytes: Box<[u8; HYBRID_PUBLIC_LEN]> = bytes.to_vec().into_boxed_slice().try_into().map_err(|_| Error::Format("signing key"))?;
        Ok(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_slice()
    }

    /// Checks both signatures over `message` for `purpose`.
    pub fn verify(&self, purpose: Purpose, message: &[u8], signature: &HybridSignature) -> Result<()> {
        let message = purpose.framed(message);
        let (classical, quantum) = self.0.split_at(KEY_LEN);
        let (first, second) = signature.0.split_at(SIGNATURE_LEN);
        verify_ed25519(classical.try_into().expect("32 bytes"), &message, first.try_into().expect("64 bytes"))?;
        UnparsedPublicKey::new(&ML_DSA_65, quantum).verify(&message, second).map_err(|_| Error::Signature)
    }

    /// The fingerprint of a Recovery Phrase's signing key.
    pub fn fingerprint(&self) -> Fingerprint {
        Fingerprint::of("phrase", self.as_bytes())
    }
}

impl fmt::Debug for HybridPublic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HybridPublic(..)")
    }
}

impl HybridSignature {
    pub fn from_slice(bytes: &[u8]) -> Result<Self> {
        Ok(Self(bytes.to_vec().into_boxed_slice().try_into().map_err(|_| Error::Format("signature"))?))
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_slice()
    }
}

impl fmt::Debug for HybridSignature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HybridSignature(..)")
    }
}

impl Purpose {
    fn name(self) -> &'static str {
        match self {
            Self::Enrollment => "device enrollment",
            Self::SignIn => "sign in",
            Self::KeyChange => "key change",
            Self::MemberList => "member list",
            Self::Join => "join",
        }
    }

    fn framed(self, message: &[u8]) -> Vec<u8> {
        Writer::default().bytes(b"kastalia signature v2").bytes(self.name().as_bytes()).bytes(message).finish()
    }
}

/* === Public Functions === */

/// What an account signs to enroll a device: its id and both of its public keys, so an enrollment
/// cannot be moved to another device or key.
pub fn enrollment(device: &str, signing: &DevicePublic, exchange: &ExchangePublic) -> Vec<u8> {
    Writer::default().bytes(device.as_bytes()).bytes(&signing.0).bytes(exchange.as_bytes()).finish()
}

/* === Private Functions === */

fn verify_ed25519(public: &[u8; KEY_LEN], message: &[u8], signature: &[u8; SIGNATURE_LEN]) -> Result<()> {
    let key = VerifyingKey::from_bytes(public).map_err(|_| Error::Signature)?;
    key.verify_strict(message, &ed25519_dalek::Signature::from_bytes(signature)).map_err(|_| Error::Signature)
}
