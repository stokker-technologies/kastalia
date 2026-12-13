/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Minisign keys and signatures in the shape cargo-packager's signer writes them: the key and each
// `.sig` file are the minisign text, base64-encoded once more. The signed trusted comment names the
// file (`timestamp:<secs>\tfile:<name>`), which ties a signature to one release's asset.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fmt;

// Third Party Imports
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use minisign_verify::{PublicKey, Signature, StreamVerifier};

// Local Imports
use crate::error::{Error, Result};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The public key every update must be signed with.
#[derive(Clone)]
pub struct Key(PublicKey);

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Key {
    /// Reads a key as cargo-packager writes it (base64 of the minisign key file), as the minisign
    /// key file itself, or as the bare base64 key line.
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        if text.is_empty() {
            return Err(Error::Signature("the public key is empty".into()));
        }
        if let Some(key) = decode_box(text).and_then(|boxed| PublicKey::decode(&boxed).ok()) {
            return Ok(Self(key));
        }
        PublicKey::decode(text).or_else(|_| PublicKey::from_base64(text)).map(Self).map_err(Into::into)
    }

    /// A verifier to feed the signed bytes into as they arrive.
    pub fn verifier<'a>(&'a self, signature: &'a Signature) -> Result<StreamVerifier<'a>> {
        self.0.verify_stream(signature).map_err(Into::into)
    }

    /// Checks `bytes` against `signature` in one go.
    pub fn verify(&self, bytes: &[u8], signature: &Signature) -> Result<()> {
        self.0.verify(bytes, signature, false).map_err(Into::into)
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(..)")
    }
}

/* === Public Functions === */

/// Reads a signature as cargo-packager writes it (base64 of the minisign signature file), or the
/// minisign signature file itself.
pub fn signature(text: &str) -> Result<Signature> {
    let text = text.trim();
    match decode_box(text) {
        Some(boxed) => Signature::decode(&boxed).map_err(Into::into),
        None => Signature::decode(text).map_err(Into::into),
    }
}

/// The file name a signature's trusted comment names, if it names one.
pub fn signed_file(signature: &Signature) -> Option<&str> {
    signature.trusted_comment().split('\t').find_map(|field| field.strip_prefix("file:"))
}

/* === Private Functions === */

/// The text inside one more layer of base64, when `text` is that.
fn decode_box(text: &str) -> Option<String> {
    let bytes = STANDARD.decode(text).ok()?;
    let boxed = String::from_utf8(bytes).ok()?;
    boxed.starts_with("untrusted comment:").then_some(boxed)
}

/* === Tests === */
