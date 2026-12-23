/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Recovery Phrase: 12 words that prove who owns an account when every device is lost, and open
// the copy of the account key the server keeps.
//
// The words stand for 128 random bits. Each server gets its own keys from them, bound to the
// server's permanent id, so one phrase can serve several servers without them being able to match
// a person by keys:
//
// - a signing key, whose public half the server stores, signs in and signs changes of the account key;
// - a lock, which seals the account key for the server to keep.
//
// Neither the words nor what is made from them is ever sent or stored.

/* === Imports === */

// Third Party Imports
use zeroize::Zeroizing;

// Local Imports
use crate::codec::Writer;
use crate::key::{KEY_LEN, fill_random};
use crate::sign::HybridKey;
use crate::{AccountKey, Error, Key, Result, secret};

/* === Constants === */

const ENTROPY_LEN: usize = 16;
const LOCKED: &[u8] = b"kastalia locked account key v2";

/// How many words a phrase has.
pub const WORDS: usize = 12;

/* === Structs === */

/// The 12 words, wiped from memory when dropped.
pub struct RecoveryPhrase(Zeroizing<[u8; ENTROPY_LEN]>);

/// What a phrase is on one server.
pub struct PhraseKey {
    root: Key,
}

/* === Implementations === */

impl RecoveryPhrase {
    pub fn generate() -> Result<Self> {
        let mut entropy = Zeroizing::new([0; ENTROPY_LEN]);
        fill_random(entropy.as_mut())?;
        Ok(Self(entropy))
    }

    /// The phrase typed words stand for. Case, extra spaces and line breaks do not matter, and the
    /// checksum catches a mistyped word before anything is asked of the server.
    pub fn parse(words: &str) -> Result<Self> {
        let words = Zeroizing::new(words.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>().join(" "));
        let mnemonic =
            bip39::Mnemonic::parse_in_normalized(bip39::Language::English, &words).map_err(|_| Error::Format("Recovery Phrase"))?;
        let entropy = Zeroizing::new(mnemonic.to_entropy());
        Ok(Self(Zeroizing::new(entropy.as_slice().try_into().map_err(|_| Error::Format("Recovery Phrase"))?)))
    }

    /// The words, from the BIP-39 English list.
    pub fn words(&self) -> Zeroizing<String> {
        Zeroizing::new(bip39::Mnemonic::from_entropy(self.0.as_slice()).expect("16 bytes is a valid entropy length").to_string())
    }

    /// The phrase's keys on the server whose permanent id is `server`.
    pub fn on(&self, server: &str) -> PhraseKey {
        let mut padded = Zeroizing::new([0; KEY_LEN]);
        padded[..ENTROPY_LEN].copy_from_slice(self.0.as_slice());
        PhraseKey {
            root: Key::from_bytes(*padded).derive(&[b"kastalia recovery phrase v2 ", server.as_bytes()].concat()),
        }
    }
}

impl std::fmt::Debug for RecoveryPhrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RecoveryPhrase(..)")
    }
}

impl PhraseKey {
    /// The key that signs in and signs changes of the account key.
    pub fn signing(&self) -> HybridKey {
        HybridKey::from_seed(self.root.derive(b"signing"))
    }

    /// The account key, locked for the server to keep.
    pub fn lock(&self, account: &AccountKey) -> Result<Vec<u8>> {
        secret::seal(&self.root.derive(b"lock"), account.seed().as_bytes(), LOCKED)
    }

    /// Opens what [`PhraseKey::lock`] locked.
    pub fn unlock(&self, locked: &[u8]) -> Result<AccountKey> {
        let seed = Zeroizing::new(secret::open(&self.root.derive(b"lock"), locked, LOCKED)?);
        Ok(AccountKey::from_seed(Key::from_slice(&seed)?))
    }
}

/* === Public Functions === */

/// What a phrase signs to sign in: the server's one-time `request`, and the address the device
/// connected to, so a server that is asked cannot pass the answer on to another.
pub fn proof(request: &str, address: &str) -> Vec<u8> {
    Writer::default().bytes(request.as_bytes()).bytes(address.trim_end_matches('/').to_lowercase().as_bytes()).finish()
}
