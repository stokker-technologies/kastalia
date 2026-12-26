/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// CPace, a password-authenticated key exchange: two sides that share a short code agree a strong
// key, and someone in between gets one guess at the code per try and learns nothing else.
//
// This is the initiator-responder form of draft-irtf-cfrg-cpace over ristretto255 with SHA-512, on
// the group code Kastalia already uses for Ed25519, and is pinned by the draft's test vectors.

/* === Imports === */

// Third Party Imports
use curve25519_dalek::ristretto::{CompressedRistretto, RistrettoPoint};
use curve25519_dalek::scalar::Scalar;
use curve25519_dalek::traits::IsIdentity;
use sha2::{Digest, Sha512};
use zeroize::Zeroizing;

// Local Imports
use crate::key::fill_random;
use crate::{Error, Result};

/* === Constants === */

const DSI: &[u8] = b"CPaceRistretto255";
const DSI_ISK: &[u8] = b"CPaceRistretto255_ISK";

/// The input block size of SHA-512.
const BLOCK: usize = 128;

/// Length of a share in bytes.
pub(crate) const SHARE_LEN: usize = 32;

/* === Type Aliases === */

pub(crate) type Share = [u8; SHARE_LEN];

/* === Structs === */

/// One side of an exchange that has sent its share.
pub(crate) struct Side {
    scalar: Zeroizing<Scalar>,
    session: Vec<u8>,

    /// What the other side needs.
    pub(crate) share: Share,
}

/* === Implementations === */

impl Side {
    /// Starts an exchange over `code`. Both sides pass the same `channel` and `session`.
    pub(crate) fn start(code: &[u8], channel: &[u8], session: &[u8]) -> Result<Self> {
        let mut wide = Zeroizing::new([0; 64]);
        fill_random(wide.as_mut())?;
        Ok(Self::with_scalar(code, channel, session, Scalar::from_bytes_mod_order_wide(&wide)))
    }

    fn with_scalar(code: &[u8], channel: &[u8], session: &[u8], scalar: Scalar) -> Self {
        let share = (generator(code, channel, session) * scalar).compress().to_bytes();
        Self {
            scalar: Zeroizing::new(scalar),
            session: session.to_vec(),
            share,
        }
    }

    /// The agreed key for the side that sent the first share, given the other's share and the data
    /// that came with it.
    pub(crate) fn finish_first(self, theirs: &Share, their_data: &[u8]) -> Result<Zeroizing<[u8; 64]>> {
        let shared = self.agree(theirs)?;
        Ok(isk(&self.session, &shared, (&self.share, b""), (theirs, their_data)))
    }

    /// The agreed key for the side that answered with `data`.
    pub(crate) fn finish_second(self, theirs: &Share, data: &[u8]) -> Result<Zeroizing<[u8; 64]>> {
        let shared = self.agree(theirs)?;
        Ok(isk(&self.session, &shared, (theirs, b""), (&self.share, data)))
    }

    fn agree(&self, theirs: &Share) -> Result<Zeroizing<[u8; 32]>> {
        let point = CompressedRistretto(*theirs).decompress().ok_or(Error::Open)?;
        let shared = point * *self.scalar;
        if shared.is_identity() {
            return Err(Error::Open);
        }
        Ok(Zeroizing::new(shared.compress().to_bytes()))
    }
}

/* === Private Functions === */

fn generator(code: &[u8], channel: &[u8], session: &[u8]) -> RistrettoPoint {
    let mut text = Zeroizing::new(Vec::new());
    put(&mut text, DSI);
    put(&mut text, code);
    let padding = (BLOCK - 1).saturating_sub(text.len());
    put(&mut text, &vec![0; padding]);
    put(&mut text, channel);
    put(&mut text, session);
    RistrettoPoint::from_uniform_bytes(&Sha512::digest(text.as_slice()).into())
}

fn isk(session: &[u8], shared: &[u8; 32], first: (&Share, &[u8]), second: (&Share, &[u8])) -> Zeroizing<[u8; 64]> {
    let mut text = Zeroizing::new(Vec::new());
    for part in [DSI_ISK, session, shared, first.0, first.1, second.0, second.1] {
        put(&mut text, part);
    }
    Zeroizing::new(Sha512::digest(text.as_slice()).into())
}

/// Appends `part` with its length in LEB128 in front.
fn put(text: &mut Vec<u8>, part: &[u8]) {
    let mut length = part.len();
    while length >= 0x80 {
        text.push((length & 0x7f) as u8 | 0x80);
        length >>= 7;
    }
    text.push(length as u8);
    text.extend_from_slice(part);
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex<const N: usize>(text: &str) -> [u8; N] {
        let bytes: Vec<u8> = (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect();
        bytes.try_into().unwrap()
    }

    /// The draft's vectors for ristretto255 and SHA-512, with the associated data the draft gives
    /// each side.
    #[test]
    fn the_drafts_vectors() {
        let channel = b"\x0bA_initiator\x0bB_responder";
        let session: [u8; 16] = unhex("7e4b4791d6a8ef019b936c79fb7f2c57");
        assert_eq!(
            generator(b"Password", channel, &session).compress().to_bytes(),
            unhex("222b6b195fe84b1652badb6f6a3ae3d24341e7306967f0b8115b40d5698c7e56")
        );
        let first = unhex("da3d23700a9e5699258aef94dc060dfda5ebb61f02a5ea77fad53f4ff0976d08");
        let second = unhex("d2316b454718c35362d83d69df6320f38578ed5984651435e2949762d900b80d");
        let first = Side::with_scalar(b"Password", channel, &session, Scalar::from_canonical_bytes(first).unwrap());
        let second = Side::with_scalar(b"Password", channel, &session, Scalar::from_canonical_bytes(second).unwrap());
        assert_eq!(first.share, unhex("d6bac480f2c386c394efc7c47adb9925dcd2630b64f240c50f8d0eec482b9157"));
        assert_eq!(second.share, unhex("3ea7e0b19560d7c0b0f5734f63b955286dfa8232b5ebe63324e2d9e7433f7258"));
        let shared = unhex("80b69a8a76457ab6a4d7f887a4bf6b55a2f80ac19c333f917a05fc9887c8b40f");
        assert_eq!(*first.agree(&second.share).unwrap(), shared);
        assert_eq!(*second.agree(&first.share).unwrap(), shared);
        assert_eq!(
            *isk(&session, &shared, (&first.share, b"ADa"), (&second.share, b"ADb")),
            unhex(
                "b69effbf61b51d56401c0f65601abe428de8206feaaf0e32198896dcae7b35cd\
                 2b38950a39dfd5d4a79164614c2984f7daa460b588c1e80c3fa2068af7900447"
            )
        );
    }

    #[test]
    fn the_same_code_agrees_and_another_does_not() {
        let start = |code: &[u8]| Side::start(code, b"channel", b"session").unwrap();
        let (first, second) = (start(b"MJHT"), start(b"MJHT"));
        let (ours, theirs) = (first.share, second.share);
        assert_eq!(*first.finish_first(&theirs, b"data").unwrap(), *second.finish_second(&ours, b"data").unwrap());
        let (first, second) = (start(b"MJHT"), start(b"MJHU"));
        let (ours, theirs) = (first.share, second.share);
        assert_ne!(*first.finish_first(&theirs, b"data").unwrap(), *second.finish_second(&ours, b"data").unwrap());
    }

    #[test]
    fn a_share_that_is_no_point_or_the_neutral_one_ends_it() {
        for share in [[0; 32], [0xff; 32]] {
            assert!(Side::start(b"MJHT", b"", b"").unwrap().finish_first(&share, b"").is_err());
        }
    }
}
