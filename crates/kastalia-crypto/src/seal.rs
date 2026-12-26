/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Sealing a secret to someone's public key: graph keys to members and links, an account key to a
// device, and archive keys to a server's operator. The keys are X-Wing, which agrees a one-time key
// with X25519 and ML-KEM-768 together: it holds as long as either of them does.
//
// Format, version 2: `0x02 | X-Wing ciphertext (1120) | nonce (24) | XChaCha20-Poly1305 ciphertext`.
// The `context` names what is sealed and for which graph or device; it is authenticated, never stored.

/* === Imports === */

// Standard Library Imports
use std::fmt;

// Third Party Imports
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use x_wing::{CIPHERTEXT_SIZE, Ciphertext, DecapsulationKey, ENCAPSULATION_KEY_SIZE, ENCAPSULATION_RANDOMNESS_SIZE, EncapsulationKey};
use x_wing::{Decapsulate, Decapsulator, KeyExport};
use zeroize::{Zeroize, Zeroizing};

// Local Imports
use crate::key::{KEY_LEN, Key, fill_random};
use crate::{Error, Result};

/* === Constants === */

const VERSION: u8 = 2;
const NONCE_LEN: usize = 24;
const HEADER_LEN: usize = 1 + CIPHERTEXT_SIZE + NONCE_LEN;

/// Length of an [`ExchangePublic`] in bytes.
pub const EXCHANGE_PUBLIC_LEN: usize = ENCAPSULATION_KEY_SIZE;

/// Bytes sealing adds to a secret.
pub const OVERHEAD: usize = HEADER_LEN + 16;

/* === Structs === */

/// The private half of an X-Wing key pair, rebuilt from its 32-byte seed.
#[derive(Clone)]
pub struct ExchangeSecret(DecapsulationKey);

/// The public half of an X-Wing key pair, which anything can be sealed to.
#[derive(Clone, PartialEq, Eq)]
pub struct ExchangePublic(Box<[u8; EXCHANGE_PUBLIC_LEN]>);

/* === Implementations === */

impl ExchangeSecret {
    pub fn generate() -> Result<Self> {
        Ok(Self::from_seed(&Key::random()?))
    }

    pub fn from_seed(seed: &Key) -> Self {
        Self(DecapsulationKey::from(*seed.as_bytes()))
    }

    pub fn public(&self) -> ExchangePublic {
        let mut out = Box::new([0; EXCHANGE_PUBLIC_LEN]);
        out.copy_from_slice(&self.0.encapsulation_key().to_bytes());
        ExchangePublic(out)
    }

    /// Opens bytes sealed to this key's public half with the same `context`.
    pub fn open(&self, sealed: &[u8], context: &[u8]) -> Result<Vec<u8>> {
        if sealed.len() < HEADER_LEN || sealed[0] != VERSION {
            return Err(Error::Format("sealed key"));
        }
        let (exchange, rest) = sealed[1..].split_at(CIPHERTEXT_SIZE);
        let (nonce, body) = rest.split_at(NONCE_LEN);
        let mut ciphertext = Ciphertext::default();
        ciphertext.copy_from_slice(exchange);
        let mut shared = self.0.decapsulate(&ciphertext);
        let cipher = cipher(&shared, exchange, &self.public(), context);
        shared[..].zeroize();
        let nonce: [u8; NONCE_LEN] = nonce.try_into().expect("24 bytes");
        cipher?.decrypt(&XNonce::from(nonce), Payload { msg: body, aad: context }).map_err(|_| Error::Open)
    }
}

impl ExchangePublic {
    pub fn from_slice(bytes: &[u8]) -> Result<Self> {
        EncapsulationKey::try_from(bytes).map_err(|_| Error::Format("exchange key"))?;
        Ok(Self(bytes.to_vec().into_boxed_slice().try_into().map_err(|_| Error::Format("exchange key"))?))
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_slice()
    }

    /// Seals `secret` so only the holder of the private half opens it, bound to `context`.
    pub fn seal(&self, secret: &[u8], context: &[u8]) -> Result<Vec<u8>> {
        let recipient = EncapsulationKey::try_from(self.as_bytes()).map_err(|_| Error::Format("exchange key"))?;
        let mut randomness = Zeroizing::new([0; ENCAPSULATION_RANDOMNESS_SIZE]);
        fill_random(randomness.as_mut())?;
        let (exchange, mut shared) = recipient.encapsulate_deterministic(&(*randomness).into());
        let cipher = cipher(&shared, &exchange, self, context);
        shared[..].zeroize();
        let mut nonce = [0; NONCE_LEN];
        fill_random(&mut nonce)?;
        let sealed = cipher?.encrypt(&XNonce::from(nonce), Payload { msg: secret, aad: context }).map_err(|_| Error::Open)?;
        let mut out = Vec::with_capacity(HEADER_LEN + sealed.len());
        out.push(VERSION);
        out.extend_from_slice(&exchange);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&sealed);
        Ok(out)
    }
}

impl fmt::Debug for ExchangePublic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ExchangePublic(..)")
    }
}

/* === Private Functions === */

/// The one-time cipher from the agreed key, bound to the exchange, the recipient and the context.
fn cipher(shared: &[u8], exchange: &[u8], recipient: &ExchangePublic, context: &[u8]) -> Result<XChaCha20Poly1305> {
    let mut salt = Sha256::new();
    salt.update(exchange);
    salt.update(recipient.as_bytes());
    let mut info = b"kastalia seal v2".to_vec();
    info.extend_from_slice(context);
    let mut key = Zeroizing::new([0; KEY_LEN]);
    Hkdf::<Sha256>::new(Some(&salt.finalize()), shared).expand(&info, key.as_mut()).map_err(|_| Error::Parameters)?;
    XChaCha20Poly1305::new_from_slice(key.as_ref()).map_err(|_| Error::Parameters)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex<const N: usize>(text: &str) -> [u8; N] {
        let bytes: Vec<u8> = (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect();
        bytes.try_into().unwrap()
    }

    /// The first vector of draft-connolly-cfrg-xwing-kem; the long values are compared by SHA-256.
    #[test]
    fn the_x_wing_drafts_vector() {
        let secret = ExchangeSecret::from_seed(&Key::from_bytes(unhex("7f9c2ba4e88f827d616045507605853ed73b8093f6efbc88eb1a6eacfa66ef26")));
        assert_eq!(
            Sha256::digest(secret.public().as_bytes())[..],
            unhex::<32>("2e816deebcd76c5c80d0cd2d174478871658e8e2ff42bc9d4a6e486372e856bb")
        );
        let randomness: [u8; ENCAPSULATION_RANDOMNESS_SIZE] = unhex(
            "3cb1eea988004b93103cfb0aeefd2a686e01fa4a58e8a3639ca8a1e3f9ae57e2\
             35b8cc873c23dc62b8d260169afa2f75ab916a58d974918835d25e6a435085b2",
        );
        let recipient = EncapsulationKey::try_from(secret.public().as_bytes()).unwrap();
        let (exchange, shared) = recipient.encapsulate_deterministic(&randomness.into());
        assert_eq!(Sha256::digest(&exchange[..])[..], unhex::<32>("17cd532d657e44c897ca6583e548a5424fc70bf54f99515a4d2bcf99e3469f33"));
        assert_eq!(shared[..], unhex::<32>("d2df0522128f09dd8e2c92b1e905c793d8f57a54c3da25861f10bf4ca613e384"));
        assert_eq!(secret.0.decapsulate(&exchange)[..], shared[..]);
    }
}
