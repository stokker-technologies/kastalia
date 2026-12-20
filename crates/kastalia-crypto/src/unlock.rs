/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Wrapping the account key for storage on servers and in the keychain. Whatever unlocks an
// account (an encryption password today; a passkey or a printed recovery secret later) produces
// a 256-bit unlock key, and the account key is stored sealed under it. Changing the password
// re-wraps only the account key: graph keys and data stay as they are.
//
// Format, version 1: `0x01 | method (1) | method parameters | nonce (24) | ciphertext of the seed`.
// For a password the parameters are Argon2id `memory KiB (4) | passes (4) | lanes (4) | salt (16)`.

/* === Imports === */

// Third Party Imports
use argon2::{Algorithm, Argon2, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use zeroize::Zeroizing;

// Local Imports
use crate::key::{KEY_LEN, fill_random};
use crate::{AccountKey, Error, Key, Result};

/* === Constants === */

const VERSION: u8 = 1;
const NONCE_LEN: usize = 24;
const SALT_LEN: usize = 16;

/* === Structs === */

/// Argon2id cost for password unlock keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Params {
    pub memory_kib: u32,
    pub passes: u32,
    pub lanes: u32,
}

/* === Enums === */

/// What produces the unlock key, recorded in the wrapped bytes so a client knows what to ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Method {
    /// An encryption password through Argon2id.
    Password = 1,

    /// A 256-bit secret from elsewhere: a passkey's PRF output or a printed recovery secret.
    Secret = 2,
}

/* === Implementations === */

impl Default for Params {
    /// 64 MiB, three passes, one lane: about half a second on a laptop, once per new device.
    fn default() -> Self {
        Self {
            memory_kib: 64 * 1024,
            passes: 3,
            lanes: 1,
        }
    }
}

/* === Public Functions === */

/// The account key sealed under a key derived from `password`.
pub fn wrap_with_password(account: &AccountKey, password: &str, params: Params) -> Result<Vec<u8>> {
    let mut salt = [0; SALT_LEN];
    fill_random(&mut salt)?;
    let key = password_key(password, &salt, params)?;
    let mut header = vec![VERSION, Method::Password as u8];
    for value in [params.memory_kib, params.passes, params.lanes] {
        header.extend_from_slice(&value.to_be_bytes());
    }
    header.extend_from_slice(&salt);
    finish(header, &key, account)
}

/// The account key from bytes made by [`wrap_with_password`].
pub fn unwrap_with_password(wrapped: &[u8], password: &str) -> Result<AccountKey> {
    let (method, rest) = split_method(wrapped)?;
    if method != Method::Password || rest.len() < 12 + SALT_LEN {
        return Err(Error::Format("wrapped account key"));
    }
    let number = |at: usize| u32::from_be_bytes(rest[at..at + 4].try_into().expect("four bytes"));
    let params = Params {
        memory_kib: number(0),
        passes: number(4),
        lanes: number(8),
    };
    let key = password_key(password, &rest[12..12 + SALT_LEN], params)?;
    open(wrapped, 2 + 12 + SALT_LEN, &key)
}

/// The account key sealed under `secret`, such as a passkey's PRF output.
pub fn wrap_with_secret(account: &AccountKey, secret: &Key) -> Result<Vec<u8>> {
    finish(vec![VERSION, Method::Secret as u8], &secret.derive(b"kastalia unlock secret v1"), account)
}

/// The account key from bytes made by [`wrap_with_secret`].
pub fn unwrap_with_secret(wrapped: &[u8], secret: &Key) -> Result<AccountKey> {
    let (method, _) = split_method(wrapped)?;
    if method != Method::Secret {
        return Err(Error::Format("wrapped account key"));
    }
    open(wrapped, 2, &secret.derive(b"kastalia unlock secret v1"))
}

/// A Recovery Kit's secret as 24 words from the BIP-39 English list: 256 bits plus a checksum, so
/// a mistyped word is caught before anything is asked of the server.
pub fn recovery_words(secret: &Key) -> String {
    bip39::Mnemonic::from_entropy(secret.as_bytes()).expect("32 bytes is a valid entropy length").to_string()
}

/// The secret 24 recovery words stand for. Case, extra spaces and line breaks do not matter.
pub fn recovery_secret(words: &str) -> Result<Key> {
    let words = words.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>().join(" ");
    let mnemonic = bip39::Mnemonic::parse_in_normalized(bip39::Language::English, &words).map_err(|_| Error::Format("recovery words"))?;
    let entropy = Zeroizing::new(mnemonic.to_entropy());
    if entropy.len() != KEY_LEN {
        return Err(Error::Format("recovery words"));
    }
    Key::from_slice(&entropy)
}

/// Which method unlocks `wrapped`, so the app asks for a password or a passkey.
pub fn method(wrapped: &[u8]) -> Result<Method> {
    split_method(wrapped).map(|(method, _)| method)
}

/// The Argon2id key for `password` and `salt`.
pub fn password_key(password: &str, salt: &[u8], params: Params) -> Result<Key> {
    let params = argon2::Params::new(params.memory_kib, params.passes, params.lanes, Some(KEY_LEN)).map_err(|_| Error::Parameters)?;
    let mut out = Zeroizing::new([0; KEY_LEN]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, out.as_mut())
        .map_err(|_| Error::Parameters)?;
    Ok(Key::from_bytes(*out))
}

/* === Private Functions === */

fn split_method(wrapped: &[u8]) -> Result<(Method, &[u8])> {
    match wrapped {
        [VERSION, 1, rest @ ..] => Ok((Method::Password, rest)),
        [VERSION, 2, rest @ ..] => Ok((Method::Secret, rest)),
        _ => Err(Error::Format("wrapped account key")),
    }
}

/// Appends a nonce and the sealed seed to `header`, which is authenticated as associated data.
fn finish(mut header: Vec<u8>, key: &Key, account: &AccountKey) -> Result<Vec<u8>> {
    let mut nonce = [0; NONCE_LEN];
    fill_random(&mut nonce)?;
    let sealed = cipher(key)?
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: account.seed().as_bytes(),
                aad: &header,
            },
        )
        .map_err(|_| Error::Open)?;
    header.extend_from_slice(&nonce);
    header.extend_from_slice(&sealed);
    Ok(header)
}

fn open(wrapped: &[u8], header_len: usize, key: &Key) -> Result<AccountKey> {
    if wrapped.len() < header_len + NONCE_LEN {
        return Err(Error::Format("wrapped account key"));
    }
    let nonce: [u8; NONCE_LEN] = wrapped[header_len..header_len + NONCE_LEN].try_into().expect("24 bytes");
    let seed = Zeroizing::new(
        cipher(key)?
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: &wrapped[header_len + NONCE_LEN..],
                    aad: &wrapped[..header_len],
                },
            )
            .map_err(|_| Error::Open)?,
    );
    Ok(AccountKey::from_seed(Key::from_slice(&seed)?))
}

fn cipher(key: &Key) -> Result<XChaCha20Poly1305> {
    XChaCha20Poly1305::new_from_slice(key.as_bytes()).map_err(|_| Error::Parameters)
}
