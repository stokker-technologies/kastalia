/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Following an account's key changes: what the phrase proves, and what a stolen account key cannot.

/* === Imports === */

// Third Party Imports
use kastalia_crypto::identity::{Followed, Identity, KeyChange};
use kastalia_crypto::phrase::RecoveryPhrase;
use kastalia_crypto::{AccountKey, Error, HybridKey};

/* === Structs === */

/// The keys of one account at one time.
struct Keys {
    account: AccountKey,
    phrase: HybridKey,
}

/* === Implementations === */

impl Keys {
    fn new() -> Self {
        Self {
            account: AccountKey::generate().unwrap(),
            phrase: RecoveryPhrase::generate().unwrap().on("server").signing(),
        }
    }

    fn identity(&self) -> Identity {
        Identity::new(&self.account.public(), Some(&self.phrase.public()))
    }
}

/* === Functions === */

fn change(number: u64, account: &Keys, phrase: &Keys) -> KeyChange {
    KeyChange {
        id: "anna".into(),
        number,
        account: account.account.public().fingerprint(),
        phrase: phrase.phrase.public().fingerprint(),
    }
}

/* === Tests === */

#[test]
fn a_change_the_phrase_signed_is_trusted_at_once() {
    let (old, new) = (Keys::new(), Keys::new());
    let changes =
        [change(1, &new, &old).signed_by_phrase(&old.phrase).unwrap(), change(2, &new, &new).signed_by_phrase(&old.phrase).unwrap()];
    let Followed::Trusted(found) = old.identity().follow("anna", &changes).unwrap() else { panic!("the phrase signed all of it") };
    assert_eq!(found, Identity { number: 2, ..new.identity() });
    assert_eq!(found.follow("anna", &changes).unwrap(), Followed::Trusted(found.clone()), "known changes are skipped");
    assert_eq!(Identity::from_slice(&found.to_bytes()).unwrap(), found);
}

#[test]
fn a_new_account_key_without_the_phrase_needs_a_check_and_the_phrase_overrules_it() {
    let (old, thief) = (Keys::new(), Keys::new());
    let stolen = change(1, &thief, &thief).signed_by_account(&old.account).unwrap();
    let Followed::Check(claimed) = old.identity().follow("anna", std::slice::from_ref(&stolen)).unwrap() else {
        panic!("the account key proves nothing about a new one")
    };
    assert_eq!(claimed.clone().confirmed(), Identity { number: 1, ..thief.identity() });
    let back = change(2, &old, &old).signed_by_phrase(&old.phrase).unwrap();
    let found = old.identity().follow("anna", &[stolen, back]).unwrap();
    assert_eq!(found, Followed::Trusted(Identity { number: 2, ..old.identity() }));
}

#[test]
fn a_phrase_replaced_without_the_old_one_is_checked_when_it_first_signs_a_new_key() {
    let (old, new, later) = (Keys::new(), Keys::new(), Keys::new());
    let replaced = change(1, &old, &new).signed_by_account(&old.account).unwrap();
    let Followed::Trusted(found) = old.identity().follow("anna", &[replaced]).unwrap() else { panic!("the account key did not change") };
    assert_eq!(found.phrase, old.identity().phrase);
    assert_eq!(found.unconfirmed, new.identity().phrase);
    assert_eq!(found.current_phrase(), new.identity().phrase);
    let lost = change(2, &later, &new).signed_by_phrase(&new.phrase).unwrap();
    assert!(matches!(found.follow("anna", std::slice::from_ref(&lost)).unwrap(), Followed::Check(_)));
    assert!(matches!(found.confirmed().follow("anna", &[lost]).unwrap(), Followed::Trusted(_)));
}

#[test]
fn a_chain_with_a_gap_a_stranger_or_another_account_is_refused() {
    let (old, new) = (Keys::new(), Keys::new());
    let trusted = old.identity();
    let gap = change(2, &new, &old).signed_by_phrase(&old.phrase).unwrap();
    assert_eq!(trusted.follow("anna", &[gap]), Err(Error::Format("chain of key changes")));
    for signed in [change(1, &new, &new).signed_by_phrase(&new.phrase), change(1, &new, &new).signed_by_account(&new.account)] {
        assert_eq!(trusted.follow("anna", &[signed.unwrap()]), Err(Error::Signature));
    }
    let good = change(1, &new, &old).signed_by_phrase(&old.phrase).unwrap();
    assert_eq!(trusted.follow("ben", std::slice::from_ref(&good)), Err(Error::Signature));
    let mut changed = good;
    changed[20] ^= 1;
    assert!(trusted.follow("anna", &[changed]).is_err());
}
