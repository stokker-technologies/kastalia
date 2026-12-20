/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Encrypting server backups to operator keys. The server holds only the public recipients, so a
// stolen server or bucket cannot read old backups; the operator keeps the secret offline and
// passes it only to a restore.
//
// Each archive gets a random key, sealed to every recipient with [`crate::seal::seal_to`], and its
// bytes are sealed in chunks like a blob, so archives of any size stream with fixed memory.
//
// Format, version 1: `"KBK1" | recipient count (1) | per recipient: length (2, big-endian) |
// sealed archive key | blob-format chunks (see [`crate::blob`])`.
//
// Keys print as `kastalia-backup-public-<base32>` and `KASTALIA-BACKUP-SECRET-<base32>`.

/* === Imports === */

// Standard Library Imports
use std::io::{Read, Write};

// Local Imports
use crate::blob::{self, BlobKey};
use crate::key::KEY_LEN;
use crate::{Error, Key, Result};

/* === Constants === */

const MAGIC: &[u8; 4] = b"KBK1";
const CONTEXT: &[u8] = b"kastalia backup v1";
const PUBLIC_PREFIX: &str = "kastalia-backup-public-";
const SECRET_PREFIX: &str = "KASTALIA-BACKUP-SECRET-";
const BASE32: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

/* === Structs === */

/// An operator's backup secret: an X25519 private key.
pub struct BackupSecret(Key);

/// The public half, which the server's settings list as a recipient.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackupRecipient([u8; KEY_LEN]);

/* === Implementations === */

impl BackupSecret {
    pub fn generate() -> Result<Self> {
        Ok(Self(Key::random()?))
    }

    pub fn recipient(&self) -> BackupRecipient {
        BackupRecipient(x25519_dalek::PublicKey::from(&self.private()).to_bytes())
    }

    fn private(&self) -> x25519_dalek::StaticSecret {
        x25519_dalek::StaticSecret::from(*self.0.as_bytes())
    }

    /// The secret as text, for the operator to keep.
    pub fn encode(&self) -> String {
        format!("{SECRET_PREFIX}{}", base32(self.0.as_bytes()).to_uppercase())
    }

    pub fn decode(text: &str) -> Result<Self> {
        let body = text.trim().strip_prefix(SECRET_PREFIX).ok_or(Error::Format("backup secret"))?;
        Ok(Self(Key::from_slice(&unbase32(&body.to_lowercase()).ok_or(Error::Format("backup secret"))?)?))
    }
}

impl BackupRecipient {
    pub fn encode(&self) -> String {
        format!("{PUBLIC_PREFIX}{}", base32(&self.0))
    }

    pub fn decode(text: &str) -> Result<Self> {
        let body = text.trim().strip_prefix(PUBLIC_PREFIX).ok_or(Error::Format("backup recipient"))?;
        let bytes = unbase32(body).ok_or(Error::Format("backup recipient"))?;
        Ok(Self(bytes.try_into().map_err(|_| Error::Format("backup recipient"))?))
    }
}

/* === Public Functions === */

/// Seals `reader` into `writer` for `recipients`; any one of their secrets opens it.
pub fn seal_stream(recipients: &[BackupRecipient], reader: impl Read, mut writer: impl Write) -> Result<()> {
    if recipients.is_empty() || recipients.len() > usize::from(u8::MAX) {
        return Err(Error::Format("backup recipients"));
    }
    let key = Key::random()?;
    let mut header = MAGIC.to_vec();
    header.push(recipients.len() as u8);
    for recipient in recipients {
        let sealed = crate::seal::seal_to(&recipient.0, key.as_bytes(), CONTEXT)?;
        header.extend_from_slice(&(sealed.len() as u16).to_be_bytes());
        header.extend_from_slice(&sealed);
    }
    writer.write_all(&header).map_err(|_| Error::Format("backup output"))?;
    blob::seal_stream(&BlobKey::from_key(&key)?, reader, writer)
}

/// Opens bytes made by [`seal_stream`] with one recipient's secret.
pub fn open_stream(secret: &BackupSecret, mut reader: impl Read, writer: impl Write) -> Result<()> {
    let mut magic = [0; 5];
    reader.read_exact(&mut magic).map_err(|_| Error::Format("backup"))?;
    if &magic[..4] != MAGIC {
        return Err(Error::Format("backup"));
    }
    let private = secret.private();
    let mut key = None;
    for _ in 0..magic[4] {
        let mut length = [0; 2];
        reader.read_exact(&mut length).map_err(|_| Error::Format("backup"))?;
        let mut sealed = vec![0; usize::from(u16::from_be_bytes(length))];
        reader.read_exact(&mut sealed).map_err(|_| Error::Format("backup"))?;
        if key.is_none() {
            key = crate::seal::open_with(&private, &sealed, CONTEXT).ok();
        }
    }
    let key = Key::from_slice(&key.ok_or(Error::Open)?)?;
    blob::open_stream(&BlobKey::from_key(&key)?, reader, writer)
}

/* === Private Functions === */

fn base32(bytes: &[u8]) -> String {
    let mut out = String::new();
    let (mut buffer, mut bits) = (0u32, 0u32);
    for byte in bytes {
        buffer = (buffer << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(BASE32[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(BASE32[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn unbase32(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut buffer, mut bits) = (0u32, 0u32);
    for character in text.bytes() {
        let value = BASE32.iter().position(|candidate| *candidate == character)? as u32;
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}
