/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// End-to-end encryption for Kastalia graphs. Devices seal every operation, blob and presence
// message before it leaves, and servers store and relay the sealed bytes without a key.
//
// - An [`AccountKey`] holds a person's keys on one server, to receive graph keys ([`seal`]) and to
//   sign for their devices and graphs ([`sign`]). It is random, and leaves a device only locked with
//   the 12 words of the [`phrase::RecoveryPhrase`], or sealed to another device of the account,
//   which a short code adds ([`pair`]).
// - A [`GraphKey`] seals a graph's operations ([`envelope`]) and blobs ([`blob`]). It is sealed to
//   each member account, and replaced by a new epoch when someone leaves.
// - A [`DeviceKey`] signs what a device writes, so servers and peers verify authorship of bytes
//   they cannot read.
// - A graph's owner signs its member list ([`members`]), and an account signs every change of its own
//   keys ([`identity`]), so a server cannot decide who is handed a key.
//
// Keys are agreed with X25519 and ML-KEM-768 together (X-Wing), and what accounts vouch for is
// signed with Ed25519 and ML-DSA-65 together, so both have to be broken before anything opens.
//
// Server backups use [`backup`]: archives sealed to operator keys, so a server cannot read its own
// backups.
//
// The formats are versioned and pinned by the test vectors in `tests/integration/vectors.rs`.

/* === Modules === */

mod base32;
mod codec;
mod cpace;
mod secret;

pub mod backup;
pub mod blob;
pub mod envelope;
pub mod error;
pub mod fingerprint;
pub mod identity;
pub mod key;
pub mod link;
pub mod members;
pub mod pair;
pub mod phrase;
pub mod seal;
pub mod sign;
pub mod unlock;

/* === Re-Exports === */

pub use error::{Error, Result};
pub use fingerprint::Fingerprint;
pub use key::{AccountKey, AccountPublic, GraphKey, Key};
pub use sign::{DeviceKey, DevicePublic, HybridKey, HybridPublic, HybridSignature, Purpose, Signature, enrollment};
