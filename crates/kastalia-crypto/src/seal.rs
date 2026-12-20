/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Sealing a secret to someone's X25519 public key: graph keys to member accounts, and the account
// key to a new device during approval. An ephemeral key agrees a one-time key with the recipient,
// so only the recipient's private key opens it.
//
// Format, version 1: `0x01 | ephemeral public key (32) | nonce (24) | XChaCha20-Poly1305 ciphertext`.
// The `context` names what is sealed and for which graph or device; it is authenticated, never stored.

/* === Imports === */

// Third Party Imports
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::Sha256;
use x25519_dalek::{PublicKey, SharedSecret, StaticSecret};
use zeroize::Zeroizing;

// Local Imports
use crate::key::{KEY_LEN, fill_random};
use crate::{Error, Result};

/* === Constants === */

const VERSION: u8 = 1;
const NONCE_LEN: usize = 24;
const HEADER_LEN: usize = 1 + KEY_LEN + NONCE_LEN;

/* === Public Functions === */

/// Seals `secret` so only the holder of `recipient`'s private key opens it, bound to `context`.
pub fn seal_to(recipient: &[u8; KEY_LEN], secret: &[u8], context: &[u8]) -> Result<Vec<u8>> {
    let mut seed = Zeroizing::new([0; KEY_LEN]);
    fill_random(seed.as_mut())?;
    let ephemeral = StaticSecret::from(*seed);
    let ephemeral_public = PublicKey::from(&ephemeral);
    let recipient = PublicKey::from(*recipient);
    let cipher = cipher(&ephemeral.diffie_hellman(&recipient), &ephemeral_public, &recipient, context)?;
    let mut nonce = [0; NONCE_LEN];
    fill_random(&mut nonce)?;
    let sealed = cipher.encrypt(&XNonce::from(nonce), Payload { msg: secret, aad: context }).map_err(|_| Error::Open)?;
    let mut out = Vec::with_capacity(HEADER_LEN + sealed.len());
    out.push(VERSION);
    out.extend_from_slice(ephemeral_public.as_bytes());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// A one-time X25519 key pair for a device waiting to be approved: it shows the public half in
/// its request, and opens the sealed account key with the private half.
pub fn request_key() -> Result<(Zeroizing<[u8; KEY_LEN]>, [u8; KEY_LEN])> {
    let mut seed = Zeroizing::new([0; KEY_LEN]);
    fill_random(seed.as_mut())?;
    let public = PublicKey::from(&StaticSecret::from(*seed)).to_bytes();
    Ok((seed, public))
}

/// Opens bytes sealed to the public half of `private` (a [`request_key`] seed).
pub fn open(private: &[u8; KEY_LEN], sealed: &[u8], context: &[u8]) -> Result<Vec<u8>> {
    open_with(&StaticSecret::from(*private), sealed, context)
}

/* === Crate Functions === */

pub(crate) fn open_with(private: &StaticSecret, sealed: &[u8], context: &[u8]) -> Result<Vec<u8>> {
    if sealed.len() < HEADER_LEN || sealed[0] != VERSION {
        return Err(Error::Format("sealed key"));
    }
    let ephemeral: [u8; KEY_LEN] = sealed[1..1 + KEY_LEN].try_into().expect("32 bytes");
    let ephemeral = PublicKey::from(ephemeral);
    let nonce: [u8; NONCE_LEN] = sealed[1 + KEY_LEN..HEADER_LEN].try_into().expect("24 bytes");
    let cipher = cipher(&private.diffie_hellman(&ephemeral), &ephemeral, &PublicKey::from(private), context)?;
    cipher.decrypt(&XNonce::from(nonce), Payload { msg: &sealed[HEADER_LEN..], aad: context }).map_err(|_| Error::Open)
}

/* === Private Functions === */

/// The one-time cipher from the agreement, salted with the ephemeral and recipient public keys
/// in that order, whichever side computes it.
fn cipher(shared: &SharedSecret, ephemeral: &PublicKey, recipient: &PublicKey, context: &[u8]) -> Result<XChaCha20Poly1305> {
    if !shared.was_contributory() {
        return Err(Error::Open);
    }
    let mut salt = [0; 2 * KEY_LEN];
    salt[..KEY_LEN].copy_from_slice(ephemeral.as_bytes());
    salt[KEY_LEN..].copy_from_slice(recipient.as_bytes());
    let mut info = b"kastalia seal v1".to_vec();
    info.extend_from_slice(context);
    let mut key = Zeroizing::new([0; KEY_LEN]);
    Hkdf::<Sha256>::new(Some(&salt), shared.as_bytes()).expand(&info, key.as_mut()).map_err(|_| Error::Parameters)?;
    XChaCha20Poly1305::new_from_slice(key.as_ref()).map_err(|_| Error::Parameters)
}
