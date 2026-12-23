/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Recovery Phrase: its words, and its keys on each server.

/* === Imports === */

// Third Party Imports
use kastalia_crypto::phrase::{RecoveryPhrase, WORDS};
use kastalia_crypto::{AccountKey, Error, Purpose};

/* === Tests === */

#[test]
fn twelve_words_open_the_account_key_on_their_server_only() {
    let phrase = RecoveryPhrase::generate().unwrap();
    let words = phrase.words();
    assert_eq!(words.split(' ').count(), WORDS);
    let typed = RecoveryPhrase::parse(&format!("  {}\n", words.to_uppercase().replace(' ', "   "))).unwrap();
    let account = AccountKey::generate().unwrap();
    let locked = phrase.on("server-a").lock(&account).unwrap();
    assert_eq!(typed.on("server-a").unlock(&locked).unwrap().public(), account.public());
    assert!(matches!(typed.on("server-b").unlock(&locked), Err(Error::Open)));
    assert!(matches!(RecoveryPhrase::generate().unwrap().on("server-a").unlock(&locked), Err(Error::Open)));
}

#[test]
fn servers_cannot_match_a_person_by_the_phrases_keys() {
    let phrase = RecoveryPhrase::generate().unwrap();
    let (a, b) = (phrase.on("server-a").signing(), phrase.on("server-b").signing());
    assert_ne!(a.public().fingerprint(), b.public().fingerprint());
    let signature = a.sign(Purpose::SignIn, b"challenge").unwrap();
    phrase.on("server-a").signing().public().verify(Purpose::SignIn, b"challenge", &signature).unwrap();
    assert!(b.public().verify(Purpose::SignIn, b"challenge", &signature).is_err());
}

#[test]
fn a_mistyped_word_or_another_length_is_no_phrase() {
    let words = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    assert_eq!(RecoveryPhrase::parse(words).unwrap().words().as_str(), words);
    for wrong in [words.replace("about", "abandon"), words.replace("about", "abuot"), "abandon ability".into(), format!("{words} {words}")]
    {
        assert!(RecoveryPhrase::parse(&wrong).is_err(), "{wrong}");
    }
}
