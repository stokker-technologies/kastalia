/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Sealing bytes under a symmetric key both sides already have. The formats that need no more than
// that share this one: account data for a person's own devices, the locked account key, and the
// name of a device that is being added.
//
// Format, version 2: `0x02 | nonce (24) | XChaCha20-Poly1305 ciphertext`, with the version and the
// caller's context as associated data.

/* === Imports === */

// Third Party Imports
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

// Local Imports
use crate::key::fill_random;
use crate::{Error, Key, Result};

/* === Constants === */

const VERSION: u8 = 2;
const NONCE_LEN: usize = 24;

/* === Crate Functions === */

pub(crate) fn seal(key: &Key, data: &[u8], context: &[u8]) -> Result<Vec<u8>> {
    let mut nonce = [0; NONCE_LEN];
    fill_random(&mut nonce)?;
    let sealed = cipher(key)?.encrypt(&XNonce::from(nonce), Payload { msg: data, aad: &associated(context) }).map_err(|_| Error::Open)?;
    let mut out = Vec::with_capacity(1 + NONCE_LEN + sealed.len());
    out.push(VERSION);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    Ok(out)
}

pub(crate) fn open(key: &Key, sealed: &[u8], context: &[u8]) -> Result<Vec<u8>> {
    let [VERSION, rest @ ..] = sealed else { return Err(Error::Format("sealed data")) };
    let (nonce, body) = rest.split_at_checked(NONCE_LEN).ok_or(Error::Format("sealed data"))?;
    let nonce: [u8; NONCE_LEN] = nonce.try_into().expect("24 bytes");
    cipher(key)?.decrypt(&XNonce::from(nonce), Payload { msg: body, aad: &associated(context) }).map_err(|_| Error::Open)
}

/* === Private Functions === */

fn associated(context: &[u8]) -> Vec<u8> {
    [&[VERSION], context].concat()
}

fn cipher(key: &Key) -> Result<XChaCha20Poly1305> {
    XChaCha20Poly1305::new_from_slice(key.as_bytes()).map_err(|_| Error::Parameters)
}
