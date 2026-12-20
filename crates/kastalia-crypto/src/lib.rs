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
// - An [`AccountKey`] holds a person's exchange (X25519) and signing (Ed25519) keys. It is random,
//   and leaves a device only wrapped: by an unlock key ([`unlock`]), such as one derived from an
//   encryption password, or sealed to another device approving it ([`seal`]).
// - A [`GraphKey`] seals a graph's operations ([`envelope`]) and blobs ([`blob`]). It is wrapped
//   to each member account with [`seal::seal_to`], and replaced by a new epoch when someone leaves.
// - A [`DeviceKey`] signs what a device writes, so servers and peers verify authorship of bytes
//   they cannot read.
//
// Server backups use [`backup`]: archives sealed to operator keys, so a server cannot read its own
// backups.
//
// The formats are versioned and pinned by the test vectors in `tests/integration/vectors.rs`.

/* === Modules === */

pub mod backup;
pub mod blob;
pub mod envelope;
pub mod error;
pub mod key;
pub mod seal;
pub mod share;
pub mod sign;
pub mod unlock;

/* === Re-Exports === */

pub use error::{Error, Result};
pub use key::{AccountKey, AccountPublic, GraphKey, Key, fingerprint};
pub use sign::{DeviceKey, DevicePublic, Signature, enrollment};
