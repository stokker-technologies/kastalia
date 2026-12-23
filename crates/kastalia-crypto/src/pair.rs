/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Adding a device with one short code, such as WDJB-MJHT, over a server neither device trusts.
//
// The first half of the code finds the new device through the server. The second half is a secret
// the new device makes and never sends. Whoever types the code on a device of the account runs
// CPace over that secret ([`crate::cpace`]), which only authenticates, in both directions:
//
// 1. The approving device sends its share.
// 2. The new device answers once with its own share, a one-time X-Wing key, its name, and a proof
//    that covers all of it.
// 3. The approving device checks the proof, shows the name, and once the person agrees seals the
//    account key to the one-time key, with a proof that covers what it sealed.
// 4. The new device refuses a key without that proof, so a server cannot give it a key of its own.
//
// Each code is good for one try on either side, so a server that guesses is right once in a million.
// The account key itself is protected by X-Wing, not by the code.

/* === Imports === */

// Third Party Imports
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

// Local Imports
use crate::codec::{Reader, Writer};
use crate::cpace::{SHARE_LEN, Share, Side};
use crate::key::{KEY_LEN, Key, fill_random};
use crate::seal::{ExchangePublic, ExchangeSecret};
use crate::{Error, Result, secret};

/* === Constants === */

/// The 32 letters and digits of a code; those people mix up are left out.
pub const LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// How many letters each half of a code has.
pub const HALF: usize = 4;

const CHANNEL: &[u8] = b"kastalia add device v2";
const WHAT: &str = "device code answer";
const DETAILS: &[u8] = b"details";

/* === Structs === */

/// A code: the half that finds the new device, and the half only the two devices know.
#[derive(Clone, PartialEq, Eq)]
pub struct DeviceCode {
    /// Finds the waiting device at the server.
    pub locator: String,
    secret: Zeroizing<String>,
}

/// The new device after it answered, waiting for the account key.
pub struct Waiting {
    exchange: ExchangeSecret,
    keys: Agreed,
}

/// The approving device, waiting for the new one's answer.
pub struct Approver {
    side: Side,
}

/// A new device whose code was right.
pub struct Joiner {
    exchange: ExchangePublic,
    keys: Agreed,

    /// What the new device says about itself, such as its name.
    pub details: Vec<u8>,
}

/// The key both devices agreed, and all that was said so far.
struct Agreed {
    key: Key,
    transcript: [u8; 32],
}

/* === Implementations === */

impl DeviceCode {
    /// A code with a new secret for the `locator` the server gave out.
    pub fn generate(locator: &str) -> Result<Self> {
        Ok(Self {
            locator: half(locator)?,
            secret: Zeroizing::new(random_half()?),
        })
    }

    /// The code someone typed. Case, spaces and the dash do not matter.
    pub fn parse(typed: &str) -> Result<Self> {
        let letters: Zeroizing<String> = Zeroizing::new(typed.chars().filter(|letter| !letter.is_whitespace() && *letter != '-').collect());
        let (locator, secret) = letters.split_at_checked(HALF).ok_or(Error::Format("device code"))?;
        Ok(Self {
            locator: half(locator)?,
            secret: Zeroizing::new(half(secret)?),
        })
    }

    /// The code as shown, such as `WDJB-MJHT`.
    pub fn show(&self) -> String {
        format!("{}-{}", self.locator, *self.secret)
    }

    /// The new device's answer to the approving device's `share`, with what it says about itself.
    /// The code is used up: a wrong share means a wrong guess, and the next try needs a new code.
    pub fn answer(self, share: &[u8], details: &[u8]) -> Result<(Vec<u8>, Waiting)> {
        let theirs: Share = share.try_into().map_err(|_| Error::Format(WHAT))?;
        let side = self.side()?;
        let ours = side.share;
        let exchange = ExchangeSecret::generate()?;
        let public = exchange.public();
        let keys = Agreed::new(&*side.finish_second(&theirs, public.as_bytes())?, &theirs, &ours, &public);
        let details = secret::seal(&keys.key.derive(DETAILS), details, &keys.transcript)?;
        let proof = keys.proof(b"new device", &details);
        let answer = Writer::default().bytes(&ours).bytes(public.as_bytes()).bytes(&details).bytes(proof.as_bytes()).finish();
        Ok((answer, Waiting { exchange, keys }))
    }

    /// Starts approving the device that shows this code.
    pub fn approve(self) -> Result<Approver> {
        Ok(Approver { side: self.side()? })
    }

    fn side(&self) -> Result<Side> {
        Side::start(self.secret.as_bytes(), CHANNEL, self.locator.as_bytes())
    }
}

impl Approver {
    /// What the new device needs to answer.
    pub fn share(&self) -> [u8; SHARE_LEN] {
        self.side.share
    }

    /// Checks the new device's answer. Fails with [`Error::Open`] when the code was wrong, or when
    /// the server put something else in its place; either way the code is used up.
    pub fn check(self, answer: &[u8]) -> Result<Joiner> {
        let mut reader = Reader::new(answer, WHAT);
        let theirs: Share = reader.bytes()?.try_into().map_err(|_| Error::Format(WHAT))?;
        let exchange = ExchangePublic::from_slice(reader.bytes()?)?;
        let details = reader.bytes()?;
        let proof = reader.bytes()?;
        reader.finish()?;
        let ours = self.side.share;
        let keys = Agreed::new(&*self.side.finish_first(&theirs, exchange.as_bytes())?, &ours, &theirs, &exchange);
        keys.check(b"new device", details, proof)?;
        let details = secret::open(&keys.key.derive(DETAILS), details, &keys.transcript)?;
        Ok(Joiner { exchange, keys, details })
    }
}

impl Joiner {
    /// Seals `payload`, the account key and what goes with it, for the new device alone.
    pub fn grant(&self, payload: &[u8]) -> Result<Vec<u8>> {
        let sealed = self.exchange.seal(payload, &self.keys.transcript)?;
        let proof = self.keys.proof(b"approving device", &sealed);
        Ok(Writer::default().bytes(&sealed).bytes(proof.as_bytes()).finish())
    }
}

impl Waiting {
    /// Opens what [`Joiner::grant`] sealed, after checking that it came from the device the code was
    /// typed on.
    pub fn open(&self, grant: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let mut reader = Reader::new(grant, "device grant");
        let sealed = reader.bytes()?;
        let proof = reader.bytes()?;
        reader.finish()?;
        self.keys.check(b"approving device", sealed, proof)?;
        self.exchange.open(sealed, &self.keys.transcript).map(Zeroizing::new)
    }
}

impl Agreed {
    fn new(agreed: &[u8; 64], first: &Share, second: &Share, exchange: &ExchangePublic) -> Self {
        let (key, _) = agreed.split_at(KEY_LEN);
        let transcript = Writer::default().bytes(CHANNEL).bytes(first).bytes(second).bytes(exchange.as_bytes()).finish();
        Self {
            key: Key::from_slice(key).expect("32 bytes"),
            transcript: Sha256::digest(transcript).into(),
        }
    }

    /// A MAC over everything said so far and `message`, for the device `who`.
    fn proof(&self, who: &[u8], message: &[u8]) -> Key {
        self.key.derive(&Writer::default().bytes(b"proof").bytes(who).bytes(&self.transcript).bytes(&Sha256::digest(message)).finish())
    }

    fn check(&self, who: &[u8], message: &[u8], proof: &[u8]) -> Result<()> {
        if self.proof(who, message).as_bytes().ct_eq(proof).into() { Ok(()) } else { Err(Error::Open) }
    }
}

/* === Public Functions === */

/// Four random letters: a locator, or a code's secret half.
pub fn random_half() -> Result<String> {
    let mut bytes = Zeroizing::new([0; HALF]);
    fill_random(bytes.as_mut())?;
    Ok(bytes.iter().map(|byte| char::from(LETTERS[usize::from(byte % 32)])).collect())
}

/* === Private Functions === */

/// Four letters in their canonical form.
fn half(text: &str) -> Result<String> {
    let letters = text.to_ascii_uppercase();
    if letters.len() == HALF && letters.bytes().all(|letter| LETTERS.contains(&letter)) {
        Ok(letters)
    } else {
        Err(Error::Format("device code"))
    }
}
