/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// How an account's keys change without a server being able to change them.
//
// An account's keys form a numbered chain of signed changes. The Recovery Phrase proves the owner:
// a change signed by the phrase everyone already trusts is accepted at once. The account key alone
// proves little, because a thief with a lost device has it too, so what it signs is accepted only
// after a person compared the new fingerprint, and the phrase can overrule it.

/* === Imports === */

// Local Imports
use crate::codec::{Reader, Writer};
use crate::fingerprint::Fingerprint;
use crate::sign::{HybridKey, HybridPublic, HybridSignature, Purpose};
use crate::{AccountKey, AccountPublic, Error, Result};

/* === Constants === */

const VERSION: u8 = 1;
const WHAT: &str = "key change";
const SIGNED_BY_PHRASE: u8 = 1;
const SIGNED_BY_ACCOUNT: u8 = 2;

/* === Structs === */

/// The keys of an account that a device or a member list trusts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    /// How many changes led here; 0 for the keys the account was made with.
    pub number: u64,

    /// The account key's fingerprint.
    pub account: Fingerprint,

    /// The fingerprint of the Recovery Phrase's signing key; machines have none.
    pub phrase: Option<Fingerprint>,

    /// A newer phrase that only the account key vouched for. It counts in everyday use, but what it
    /// signs has to be checked by hand once.
    pub unconfirmed: Option<Fingerprint>,
}

/// One change of an account's keys: what they are from now on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyChange {
    /// The account's id.
    pub id: String,

    /// One more than the change before it.
    pub number: u64,

    pub account: Fingerprint,
    pub phrase: Fingerprint,
}

/* === Enums === */

/// Who signed a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signer {
    /// The Recovery Phrase whose signing key has this fingerprint.
    Phrase(Fingerprint),

    /// The account key with this fingerprint.
    Account(Fingerprint),
}

/// Where a chain of changes leads from the keys someone trusts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Followed {
    /// To these keys, vouched for all the way.
    Trusted(Identity),

    /// To these keys, with a new account key that the trusted phrase did not sign. Whoever trusts
    /// the old keys compares the new fingerprint with its owner first, then trusts them.
    Check(Identity),
}

/* === Implementations === */

impl Identity {
    /// The keys an account is made with.
    pub fn new(account: &AccountPublic, phrase: Option<&HybridPublic>) -> Self {
        Self {
            number: 0,
            account: account.fingerprint(),
            phrase: phrase.map(HybridPublic::fingerprint),
            unconfirmed: None,
        }
    }

    /// The phrase in use: the newest one, confirmed or not.
    pub fn current_phrase(&self) -> Option<Fingerprint> {
        self.unconfirmed.or(self.phrase)
    }

    /// These keys once a person compared their fingerprints with the owner.
    pub fn confirmed(self) -> Self {
        Self {
            phrase: self.current_phrase(),
            unconfirmed: None,
            ..self
        }
    }

    /// Follows the signed `changes` of the account `id`, oldest first, from these keys. Changes
    /// already known are skipped. Fails when one is missing or signed by a key it cannot be.
    pub fn follow(&self, id: &str, changes: &[Vec<u8>]) -> Result<Followed> {
        let mut good = self.clone();
        let mut latest = self.clone();
        let mut check = false;
        for signed in changes {
            let (change, signer) = KeyChange::verify(signed)?;
            if change.id != id {
                return Err(Error::Signature);
            }
            if change.number <= self.number {
                continue;
            }
            if change.number != latest.number + 1 {
                return Err(Error::Format("chain of key changes"));
            }
            let trusted = matches!(signer, Signer::Phrase(phrase) if good.phrase == Some(phrase));
            if trusted {
                good = Self {
                    number: change.number,
                    account: change.account,
                    phrase: Some(change.phrase),
                    unconfirmed: None,
                };
                latest = good.clone();
                check = false;
                continue;
            }
            let known = match signer {
                Signer::Phrase(phrase) => latest.unconfirmed == Some(phrase),
                Signer::Account(account) => latest.account == account,
            };
            if !known {
                return Err(Error::Signature);
            }
            check |= change.account != latest.account;
            latest = Self {
                number: change.number,
                account: change.account,
                phrase: good.phrase,
                unconfirmed: Some(change.phrase).filter(|phrase| good.phrase != Some(*phrase)),
            };
        }
        Ok(if check { Followed::Check(latest) } else { Followed::Trusted(latest) })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.write(Writer::default()).finish()
    }

    pub fn from_slice(bytes: &[u8]) -> Result<Self> {
        let mut reader = Reader::new(bytes, "account keys");
        let identity = Self::read(&mut reader)?;
        reader.finish()?;
        Ok(identity)
    }

    pub(crate) fn write(&self, writer: Writer) -> Writer {
        let print = |writer: Writer, print: Fingerprint| writer.print(&print);
        writer.number(self.number).print(&self.account).optional(self.phrase, print).optional(self.unconfirmed, print)
    }

    pub(crate) fn read(reader: &mut Reader<'_>) -> Result<Self> {
        Ok(Self {
            number: reader.number()?,
            account: reader.print()?,
            phrase: reader.optional(Reader::print)?,
            unconfirmed: reader.optional(Reader::print)?,
        })
    }
}

impl KeyChange {
    /// The change signed with a Recovery Phrase, which proves the owner.
    pub fn signed_by_phrase(&self, phrase: &HybridKey) -> Result<Vec<u8>> {
        let body = self.body();
        let signature = phrase.sign(Purpose::KeyChange, &body)?;
        Ok(Self::signed(&body, SIGNED_BY_PHRASE, phrase.public().as_bytes(), &signature))
    }

    /// The change signed with the account key it replaces, for someone without the phrase.
    pub fn signed_by_account(&self, account: &AccountKey) -> Result<Vec<u8>> {
        let body = self.body();
        let signature = account.sign(Purpose::KeyChange, &body)?;
        Ok(Self::signed(&body, SIGNED_BY_ACCOUNT, &account.public().to_bytes(), &signature))
    }

    /// Checks a signed change's own signature and returns it with who signed it. Whether that signer
    /// may change the account is for [`Identity::follow`] or the server to say.
    pub fn verify(signed: &[u8]) -> Result<(Self, Signer)> {
        let mut reader = Reader::new(signed, WHAT);
        let body = reader.bytes()?;
        let kind = reader.byte()?;
        let public = reader.bytes()?;
        let signature = HybridSignature::from_slice(reader.bytes()?)?;
        reader.finish()?;
        let signer = match kind {
            SIGNED_BY_PHRASE => {
                let public = HybridPublic::from_slice(public)?;
                public.verify(Purpose::KeyChange, body, &signature)?;
                Signer::Phrase(public.fingerprint())
            }
            SIGNED_BY_ACCOUNT => {
                let public = AccountPublic::from_slice(public)?;
                public.verify(Purpose::KeyChange, body, &signature)?;
                Signer::Account(public.fingerprint())
            }
            _ => return Err(Error::Format(WHAT)),
        };
        let mut reader = Reader::new(body, WHAT);
        if reader.byte()? != VERSION {
            return Err(Error::Format(WHAT));
        }
        let change = Self {
            id: reader.text()?,
            number: reader.number()?,
            account: reader.print()?,
            phrase: reader.print()?,
        };
        reader.finish()?;
        Ok((change, signer))
    }

    fn body(&self) -> Vec<u8> {
        Writer::default().byte(VERSION).bytes(self.id.as_bytes()).number(self.number).print(&self.account).print(&self.phrase).finish()
    }

    fn signed(body: &[u8], kind: u8, public: &[u8], signature: &HybridSignature) -> Vec<u8> {
        Writer::default().bytes(body).byte(kind).bytes(public).bytes(signature.as_bytes()).finish()
    }
}
