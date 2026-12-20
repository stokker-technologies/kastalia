/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Sealing a graph's operations, snapshots, presence and metadata under its graph key.
//
// The routing fields a server needs stay visible in the [`Header`] and are bound to the ciphertext
// as associated data, so a server cannot move a payload to another graph, operation or epoch.
// Each [`Kind`] seals under its own subkey of the graph key.
//
// Format, version 1: `0x01 | kind (1) | epoch (4, big-endian) | nonce (24) | ciphertext`.

/* === Imports === */

// Third Party Imports
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

// Local Imports
use crate::key::fill_random;
use crate::{Error, GraphKey, Result};

/* === Constants === */

const VERSION: u8 = 1;
const NONCE_LEN: usize = 24;

/// Bytes an envelope adds to its payload.
pub const OVERHEAD: usize = 1 + 1 + 4 + NONCE_LEN + 16;

/* === Structs === */

/// The clear fields of an envelope, which servers read to route, deduplicate and order it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header<'a> {
    /// The graph the payload belongs to.
    pub graph: &'a str,

    /// The operation, snapshot or message id, unique in the graph.
    pub id: &'a str,

    /// The device that wrote it.
    pub device: &'a str,

    /// The writer's clock, encoded by the caller (the HLC for operations).
    pub clock: &'a [u8],
}

/* === Enums === */

/// What an envelope carries. Each kind uses its own subkey, so bytes of one kind never open as another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Operation = 1,
    Snapshot = 2,
    Presence = 3,
    /// The graph's own name, title and settings that servers list but must not read.
    Metadata = 4,
}

/* === Implementations === */

impl Header<'_> {
    /// The canonical associated data: every field length-prefixed, after the format, kind and epoch.
    fn associated(&self, kind: Kind, epoch: u32) -> Vec<u8> {
        let mut out = b"kastalia envelope v1".to_vec();
        out.push(kind as u8);
        out.extend_from_slice(&epoch.to_be_bytes());
        for field in [self.graph.as_bytes(), self.id.as_bytes(), self.device.as_bytes(), self.clock] {
            out.extend_from_slice(&(field.len() as u32).to_be_bytes());
            out.extend_from_slice(field);
        }
        out
    }
}

impl Kind {
    fn from_byte(byte: u8) -> Result<Self> {
        Ok(match byte {
            1 => Self::Operation,
            2 => Self::Snapshot,
            3 => Self::Presence,
            4 => Self::Metadata,
            _ => return Err(Error::Format("envelope kind")),
        })
    }

    fn info(self) -> &'static [u8] {
        match self {
            Self::Operation => b"kastalia operations v1",
            Self::Snapshot => b"kastalia snapshots v1",
            Self::Presence => b"kastalia presence v1",
            Self::Metadata => b"kastalia metadata v1",
        }
    }
}

/* === Public Functions === */

/// Seals `payload` under `key` with a fresh random nonce.
pub fn seal(key: &GraphKey, kind: Kind, header: &Header<'_>, payload: &[u8]) -> Result<Vec<u8>> {
    let mut nonce = [0; NONCE_LEN];
    fill_random(&mut nonce)?;
    let aad = header.associated(kind, key.epoch);
    let sealed = cipher(key, kind)?.encrypt(&XNonce::from(nonce), Payload { msg: payload, aad: &aad }).map_err(|_| Error::Open)?;
    let mut out = Vec::with_capacity(OVERHEAD + payload.len());
    out.push(VERSION);
    out.push(kind as u8);
    out.extend_from_slice(&key.epoch.to_be_bytes());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// The kind and key epoch of sealed bytes, read without a key, so a reader picks the right key.
pub fn peek(sealed: &[u8]) -> Result<(Kind, u32)> {
    if sealed.len() < OVERHEAD || sealed[0] != VERSION {
        return Err(Error::Format("envelope"));
    }
    Ok((Kind::from_byte(sealed[1])?, u32::from_be_bytes(sealed[2..6].try_into().expect("four bytes"))))
}

/// What a device signs for sealed bytes: the clear header and the sealed bytes, so a signature
/// cannot be moved to another operation, device or graph.
pub fn signing_message(header: &Header<'_>, sealed: &[u8]) -> Vec<u8> {
    let mut out = b"kastalia envelope signature v1".to_vec();
    for field in [header.graph.as_bytes(), header.id.as_bytes(), header.device.as_bytes(), header.clock, sealed] {
        out.extend_from_slice(&(field.len() as u32).to_be_bytes());
        out.extend_from_slice(field);
    }
    out
}

/// Opens bytes made by [`seal`]; `keys` are the graph keys the reader holds, any epoch.
pub fn open(keys: &[GraphKey], kind: Kind, header: &Header<'_>, sealed: &[u8]) -> Result<Vec<u8>> {
    let (found, epoch) = peek(sealed)?;
    if found != kind {
        return Err(Error::Open);
    }
    let key = keys.iter().find(|key| key.epoch == epoch).ok_or(Error::Open)?;
    let nonce: [u8; NONCE_LEN] = sealed[6..6 + NONCE_LEN].try_into().expect("24 bytes");
    let aad = header.associated(kind, epoch);
    cipher(key, kind)?.decrypt(&XNonce::from(nonce), Payload { msg: &sealed[6 + NONCE_LEN..], aad: &aad }).map_err(|_| Error::Open)
}

/* === Private Functions === */

fn cipher(key: &GraphKey, kind: Kind) -> Result<XChaCha20Poly1305> {
    XChaCha20Poly1305::new_from_slice(key.key.derive(kind.info()).as_bytes()).map_err(|_| Error::Parameters)
}
