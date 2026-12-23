/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Share links and machine tokens. Both are 32 random bytes that never reach the server, with the
// fingerprint of the graph's owner, so whoever holds one knows whose member list to believe.
//
// The secret stands for a key pair of its own. The owner puts its fingerprint on the member list and
// seals the graph's keys to it, so a newcomer can read the graph while the owner is offline, and the
// owner can replace the graph key without making a new link. A person's link signs the account that
// joined with it ([`joined`]), so the server cannot put an account of its own in that place. A
// machine's token is the machine's account key.

/* === Imports === */

// Third Party Imports
use sha2::{Digest, Sha256};

// Local Imports
use crate::codec::Writer;
use crate::fingerprint::Fingerprint;
use crate::identity::Identity;
use crate::key::KEY_LEN;
use crate::sign::Purpose;
use crate::{AccountKey, AccountPublic, Error, HybridSignature, Key, Result, base32};

/* === Constants === */

const LEN: usize = 2 * KEY_LEN;

/* === Structs === */

/// The secret inside a share link or a machine's token.
#[derive(Clone)]
pub struct LinkSecret {
    secret: Key,

    /// The account key of the graph's owner when the link was made.
    pub owner: Fingerprint,
}

/* === Implementations === */

impl LinkSecret {
    pub fn generate(owner: Fingerprint) -> Result<Self> {
        Ok(Self { secret: Key::random()?, owner })
    }

    /// The secret as text: letters and digits only, so it survives being pasted anywhere.
    pub fn encode(&self) -> String {
        base32::encode(&[self.secret.as_bytes().as_slice(), self.owner.as_bytes()].concat())
    }

    pub fn decode(text: &str) -> Result<Self> {
        let bytes = base32::decode(&text.trim().to_lowercase()).filter(|bytes| bytes.len() == LEN).ok_or(Error::Format("link"))?;
        let (secret, owner) = bytes.split_at(KEY_LEN);
        Ok(Self {
            secret: Key::from_slice(secret)?,
            owner: Fingerprint::from_slice(owner)?,
        })
    }

    /// What redeems the link at the server, which learns nothing else about the secret from it.
    pub fn code(&self) -> String {
        base32::encode(self.secret.derive(b"kastalia link code v2").as_bytes())
    }

    /// The id the server and the member list know the link by.
    pub fn id(&self) -> String {
        id(&self.code())
    }

    /// The id of the machine's account: the token has it, so it needs no other name for itself.
    pub fn account(&self) -> String {
        let id = self.secret.derive(b"kastalia machine account v2");
        id.as_bytes()[..16].iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// The link's own key pair, or the machine's account key.
    pub fn key(&self) -> AccountKey {
        AccountKey::from_seed(self.secret.derive(b"kastalia link key v2"))
    }
}

impl std::fmt::Debug for LinkSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LinkSecret(..)")
    }
}

/* === Public Functions === */

/// The id of the link that `code` redeems: a hash, which is all a server stores of a code.
pub fn id(code: &str) -> String {
    base32::encode(&Sha256::digest(code.as_bytes()))
}

/// The link's word that the account `id` with `keys` joined `graph` with it.
pub fn join(link: &AccountKey, graph: &str, id: &str, keys: &Identity) -> Result<HybridSignature> {
    link.sign(Purpose::Join, &joined(graph, id, keys))
}

/// Checks [`join`] against the public half of the link's key.
pub fn verify_join(link: &AccountPublic, graph: &str, id: &str, keys: &Identity, signature: &HybridSignature) -> Result<()> {
    link.verify(Purpose::Join, &joined(graph, id, keys), signature)
}

/* === Private Functions === */

fn joined(graph: &str, id: &str, keys: &Identity) -> Vec<u8> {
    keys.write(Writer::default().bytes(graph.as_bytes()).bytes(id.as_bytes())).finish()
}
