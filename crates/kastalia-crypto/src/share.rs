/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Graph keys carried by a share link.
//!
//! A share link holds a random secret after `#`, which the app never sends anywhere. The keys the
//! graph had when the link was made are sealed under that secret and kept with the share code on
//! the server, which hands them to whoever redeems the code. Only someone holding the link can
//! open them, so a joiner can read the graph without its owner being online, and the server still
//! never sees a key.
//!
//! Format: version byte, 24-byte nonce, then XChaCha20-Poly1305 over each key as
//! [`GraphKey::to_bytes`], with the version and the graph id as associated data.

/* === Imports === */

// Third Party Imports
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use zeroize::Zeroizing;

// Local Imports
use crate::key::{KEY_LEN, fill_random};
use crate::{Error, GraphKey, Key, Result};

/* === Constants === */

const VERSION: u8 = 1;
const NONCE_LEN: usize = 24;
const INFO: &[u8] = b"kastalia share keys v1";

/// The most keys one link carries; a graph rotated more often than this shares its newest.
pub const MAX_KEYS: usize = 256;

/* === Public Functions === */

/// `keys` sealed under the link's `secret`, bound to `graph`.
pub fn seal_keys(secret: &Key, graph: &str, keys: &[GraphKey]) -> Result<Vec<u8>> {
    let keys = &keys[keys.len().saturating_sub(MAX_KEYS)..];
    let mut plain = Zeroizing::new(Vec::with_capacity(keys.len() * (4 + KEY_LEN)));
    for key in keys {
        plain.extend_from_slice(&key.to_bytes());
    }
    let mut nonce = [0; NONCE_LEN];
    fill_random(&mut nonce)?;
    let sealed = cipher(secret)?.encrypt(&XNonce::from(nonce), Payload { msg: &plain, aad: &aad(graph) }).map_err(|_| Error::Open)?;
    let mut out = Vec::with_capacity(1 + NONCE_LEN + sealed.len());
    out.push(VERSION);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// The keys in bytes made by [`seal_keys`], oldest epoch first.
pub fn open_keys(secret: &Key, graph: &str, sealed: &[u8]) -> Result<Vec<GraphKey>> {
    let [VERSION, rest @ ..] = sealed else { return Err(Error::Format("share keys")) };
    if rest.len() < NONCE_LEN {
        return Err(Error::Format("share keys"));
    }
    let nonce: [u8; NONCE_LEN] = rest[..NONCE_LEN].try_into().expect("24 bytes");
    let plain = Zeroizing::new(
        cipher(secret)?
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: &rest[NONCE_LEN..],
                    aad: &aad(graph),
                },
            )
            .map_err(|_| Error::Open)?,
    );
    if plain.len() % (4 + KEY_LEN) != 0 || plain.len() / (4 + KEY_LEN) > MAX_KEYS {
        return Err(Error::Format("share keys"));
    }
    let mut keys = plain.chunks(4 + KEY_LEN).map(GraphKey::from_bytes).collect::<Result<Vec<_>>>()?;
    keys.sort_by_key(|key| key.epoch);
    Ok(keys)
}

/* === Private Functions === */

fn aad(graph: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(INFO.len() + 1 + graph.len());
    aad.extend_from_slice(INFO);
    aad.push(VERSION);
    aad.extend_from_slice(graph.as_bytes());
    aad
}

fn cipher(secret: &Key) -> Result<XChaCha20Poly1305> {
    XChaCha20Poly1305::new_from_slice(secret.derive(INFO).as_bytes()).map_err(|_| Error::Parameters)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_opens_its_keys_for_its_graph_only() {
        let secret = Key::random().unwrap();
        let keys = [GraphKey::generate(9).unwrap(), GraphKey::generate(4).unwrap()];
        let sealed = seal_keys(&secret, "graph-a", &keys).unwrap();
        let opened = open_keys(&secret, "graph-a", &sealed).unwrap();
        assert_eq!(opened.iter().map(|key| key.epoch).collect::<Vec<_>>(), [4, 9]);
        assert_eq!(opened[1].key.as_bytes(), keys[0].key.as_bytes());
        assert!(open_keys(&secret, "graph-b", &sealed).is_err(), "bound to its graph");
        assert!(open_keys(&Key::random().unwrap(), "graph-a", &sealed).is_err(), "needs the link's secret");
        let mut tampered = sealed.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(open_keys(&secret, "graph-a", &tampered).is_err());
    }
}
