/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Encrypting files. Each file has its own key, derived from the graph key and the hash of its
// plaintext, so one file stored twice in a graph seals to the same bytes and deduplicates, while
// equal files in different graphs share nothing. The file operation carries the plaintext hash
// inside its sealed payload, so members find the key and servers never learn it.
//
// The bytes are sealed in chunks of 64 KiB, so a reader can open any chunk alone to seek in
// audio or video, and a truncated, extended or reordered file fails to open.
//
// Format, version 1: `"KBL1" | chunk ciphertexts`; each chunk is at most 64 KiB of plaintext plus a
// 16-byte tag, sealed with nonce `prefix (19) | chunk index (4, big-endian) | last flag (1)`, where
// the prefix comes from the file key. An empty file is one empty last chunk.

/* === Imports === */

// Standard Library Imports
use std::io::{Read, Write};

// Third Party Imports
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

// Local Imports
use crate::{Error, GraphKey, Key, Result};

/* === Constants === */

const MAGIC: &[u8; 4] = b"KBL1";
const TAG_LEN: usize = 16;
const PREFIX_LEN: usize = 19;

/// Plaintext bytes per chunk.
pub const CHUNK: usize = 64 * 1024;

/// Ciphertext bytes per full chunk.
pub const SEALED_CHUNK: usize = CHUNK + TAG_LEN;

/// Bytes before the first chunk.
pub const HEADER_LEN: usize = MAGIC.len();

/* === Structs === */

/// The key of one file in one graph.
pub struct BlobKey {
    cipher: XChaCha20Poly1305,
    prefix: [u8; PREFIX_LEN],
}

/* === Implementations === */

impl BlobKey {
    /// The key for the file whose plaintext SHA-256 is `plaintext_hash`, sealed under `graph`.
    pub fn new(graph: &GraphKey, plaintext_hash: &[u8]) -> Result<Self> {
        let mut info = b"kastalia blob v1".to_vec();
        info.extend_from_slice(plaintext_hash);
        Self::from_key(&graph.key.derive(&info))
    }

    /// A key for bytes that are not a graph's file, such as a backup archive under its own random key.
    pub fn from_key(key: &Key) -> Result<Self> {
        let mut prefix = [0; PREFIX_LEN];
        prefix.copy_from_slice(&key.derive(b"kastalia blob nonce v1").as_bytes()[..PREFIX_LEN]);
        let cipher = XChaCha20Poly1305::new_from_slice(key.derive(b"kastalia blob cipher v1").as_bytes()).map_err(|_| Error::Parameters)?;
        Ok(Self { cipher, prefix })
    }

    fn nonce(&self, index: u32, last: bool) -> XNonce {
        let mut nonce = [0; 24];
        nonce[..PREFIX_LEN].copy_from_slice(&self.prefix);
        nonce[PREFIX_LEN..PREFIX_LEN + 4].copy_from_slice(&index.to_be_bytes());
        nonce[23] = u8::from(last);
        XNonce::from(nonce)
    }

    /// Seals one chunk of at most [`CHUNK`] bytes.
    pub fn seal_chunk(&self, index: u32, last: bool, plaintext: &[u8]) -> Result<Vec<u8>> {
        debug_assert!(plaintext.len() <= CHUNK);
        self.cipher.encrypt(&self.nonce(index, last), Payload { msg: plaintext, aad: MAGIC }).map_err(|_| Error::Open)
    }

    /// Opens one sealed chunk; `last` must say whether it is the file's final chunk.
    pub fn open_chunk(&self, index: u32, last: bool, sealed: &[u8]) -> Result<Vec<u8>> {
        self.cipher.decrypt(&self.nonce(index, last), Payload { msg: sealed, aad: MAGIC }).map_err(|_| Error::Open)
    }
}

/* === Public Functions === */

/// Where a file is stored on a server: a keyed hash of its plaintext hash under one graph key
/// epoch, as 64 hex digits. Members find a file from the hash in its operation; the server learns
/// neither the hash nor whether two graphs hold the same file.
pub fn locator(graph: &GraphKey, plaintext_hash: &[u8]) -> String {
    let mut info = b"kastalia blob locator v1".to_vec();
    info.extend_from_slice(plaintext_hash);
    graph.key.derive(&info).as_bytes().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Size of the sealed file for `plaintext_len` bytes.
pub fn sealed_len(plaintext_len: u64) -> u64 {
    let chunks = plaintext_len.div_ceil(CHUNK as u64).max(1);
    HEADER_LEN as u64 + plaintext_len + chunks * TAG_LEN as u64
}

/// Where chunk `index` starts in the sealed file, for range reads.
pub fn chunk_offset(index: u32) -> u64 {
    HEADER_LEN as u64 + u64::from(index) * SEALED_CHUNK as u64
}

/// Seals a whole file held in memory.
pub fn seal(key: &BlobKey, plaintext: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(sealed_len(plaintext.len() as u64) as usize);
    seal_stream(key, plaintext, &mut out)?;
    Ok(out)
}

/// Opens a whole sealed file held in memory.
pub fn open(key: &BlobKey, sealed: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(sealed.len());
    open_stream(key, sealed, &mut out)?;
    Ok(out)
}

/// Seals `reader` into `writer` with memory for two chunks.
pub fn seal_stream(key: &BlobKey, mut reader: impl Read, mut writer: impl Write) -> Result<()> {
    writer.write_all(MAGIC).map_err(|_| Error::Format("blob output"))?;
    let mut current = read_full(&mut reader, CHUNK)?;
    let mut index = 0u32;
    loop {
        let next = if current.len() == CHUNK { read_full(&mut reader, CHUNK)? } else { Vec::new() };
        let last = next.is_empty();
        writer.write_all(&key.seal_chunk(index, last, &current)?).map_err(|_| Error::Format("blob output"))?;
        if last {
            return Ok(());
        }
        current = next;
        index = index.checked_add(1).ok_or(Error::Format("blob size"))?;
    }
}

/// Opens `reader` into `writer`. On failure `writer` may hold the chunks that opened before it.
pub fn open_stream(key: &BlobKey, mut reader: impl Read, mut writer: impl Write) -> Result<()> {
    let magic = read_full(&mut reader, MAGIC.len())?;
    if magic != MAGIC {
        return Err(Error::Format("blob"));
    }
    let mut current = read_full(&mut reader, SEALED_CHUNK)?;
    let mut index = 0u32;
    loop {
        if current.len() < TAG_LEN {
            return Err(Error::Open);
        }
        let next = if current.len() == SEALED_CHUNK { read_full(&mut reader, SEALED_CHUNK)? } else { Vec::new() };
        let last = next.is_empty();
        let plaintext = key.open_chunk(index, last, &current)?;
        writer.write_all(&plaintext).map_err(|_| Error::Format("blob output"))?;
        if last {
            return Ok(());
        }
        current = next;
        index = index.checked_add(1).ok_or(Error::Format("blob size"))?;
    }
}

/* === Private Functions === */

/// Reads up to `len` bytes, fewer only at the end of the input.
fn read_full(reader: &mut impl Read, len: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(len);
    reader.take(len as u64).read_to_end(&mut out).map_err(|_| Error::Format("blob input"))?;
    Ok(out)
}
