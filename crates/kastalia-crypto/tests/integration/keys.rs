/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Account keys: sealing graph keys to members, approving a device and password unlock.

/* === Imports === */

// Third Party Imports
use kastalia_crypto::unlock::{self, Method, Params};
use kastalia_crypto::{AccountKey, DeviceKey, Error, GraphKey, Key, Signature, fingerprint, seal};

/* === Constants === */

/// Cheap Argon2id parameters so tests stay fast; the format records them.
const FAST: Params = Params { memory_kib: 64, passes: 1, lanes: 1 };

/* === Tests === */

#[test]
fn graph_key_sealed_to_a_member_opens_only_for_that_member() {
    let owner = AccountKey::generate().unwrap();
    let member = AccountKey::generate().unwrap();
    let graph = GraphKey::generate(3).unwrap();
    let sealed = seal::seal_to(&member.public().exchange, &graph.to_bytes(), b"graph g1").unwrap();
    let opened = GraphKey::from_bytes(&member.open(&sealed, b"graph g1").unwrap()).unwrap();
    assert_eq!(opened, graph);
    assert_eq!(owner.open(&sealed, b"graph g1"), Err(Error::Open));
    assert_eq!(member.open(&sealed, b"graph g2"), Err(Error::Open));
}

#[test]
fn approving_a_device_hands_it_the_account_key() {
    let account = AccountKey::generate().unwrap();
    let (private, public) = seal::request_key().unwrap();
    let sealed = seal::seal_to(&public, account.seed().as_bytes(), b"approve device d2").unwrap();
    let seed = seal::open(&private, &sealed, b"approve device d2").unwrap();
    assert_eq!(AccountKey::from_seed(Key::from_slice(&seed).unwrap()).public(), account.public());
}

#[test]
fn a_changed_sealed_key_does_not_open() {
    let member = AccountKey::generate().unwrap();
    let mut sealed = seal::seal_to(&member.public().exchange, b"secret", b"").unwrap();
    let last = sealed.len() - 1;
    sealed[last] ^= 1;
    assert_eq!(member.open(&sealed, b""), Err(Error::Open));
    assert_eq!(member.open(&sealed[..10], b""), Err(Error::Format("sealed key")));
}

#[test]
fn password_unlocks_the_account_and_a_wrong_one_does_not() {
    let account = AccountKey::generate().unwrap();
    let wrapped = unlock::wrap_with_password(&account, "correct horse battery staple", FAST).unwrap();
    assert_eq!(unlock::method(&wrapped).unwrap(), Method::Password);
    let opened = unlock::unwrap_with_password(&wrapped, "correct horse battery staple").unwrap();
    assert_eq!(opened.public(), account.public());
    assert!(matches!(unlock::unwrap_with_password(&wrapped, "wrong"), Err(Error::Open)));
}

#[test]
fn changing_cost_parameters_in_the_wrapped_bytes_is_refused() {
    let account = AccountKey::generate().unwrap();
    let mut wrapped = unlock::wrap_with_password(&account, "pw", FAST).unwrap();
    wrapped[5] ^= 1;
    assert!(unlock::unwrap_with_password(&wrapped, "pw").is_err());
}

#[test]
fn a_secret_such_as_a_passkey_output_unlocks_too() {
    let account = AccountKey::generate().unwrap();
    let secret = Key::random().unwrap();
    let wrapped = unlock::wrap_with_secret(&account, &secret).unwrap();
    assert_eq!(unlock::method(&wrapped).unwrap(), Method::Secret);
    assert_eq!(unlock::unwrap_with_secret(&wrapped, &secret).unwrap().public(), account.public());
    assert!(unlock::unwrap_with_secret(&wrapped, &Key::random().unwrap()).is_err());
    assert!(unlock::unwrap_with_password(&wrapped, "pw").is_err());
}

#[test]
fn signatures_verify_and_refuse_other_bytes_or_keys() {
    let device = DeviceKey::generate().unwrap();
    let signature = device.sign(b"envelope");
    device.public().verify(b"envelope", &signature).unwrap();
    assert_eq!(device.public().verify(b"envelope!", &signature), Err(Error::Signature));
    assert_eq!(DeviceKey::generate().unwrap().public().verify(b"envelope", &signature), Err(Error::Signature));
    let account = AccountKey::generate().unwrap();
    let enrollment = account.sign(&device.public().0);
    account.public().verify(&device.public().0, &enrollment).unwrap();
    assert_eq!(account.public().verify(b"other", &enrollment), Err(Error::Signature));
    assert!(Signature::from_slice(&[0; 10]).is_err());
}

#[test]
fn rotation_moves_to_the_next_epoch_with_a_new_key() {
    let first = GraphKey::generate(0).unwrap();
    let second = first.rotate().unwrap();
    assert_eq!(second.epoch, 1);
    assert_ne!(second.key, first.key);
}

#[test]
fn fingerprints_are_six_groups_of_five_digits_and_order_matters() {
    let a = AccountKey::generate().unwrap().public();
    let b = AccountKey::generate().unwrap().public();
    let print = fingerprint(&[&a.signing, &b.signing]);
    assert_eq!(print.len(), 6 * 5 + 5);
    assert!(print.split(' ').all(|group| group.len() == 5 && group.bytes().all(|byte| byte.is_ascii_digit())));
    assert_ne!(print, fingerprint(&[&b.signing, &a.signing]));
}

#[test]
fn recovery_words_stand_for_the_kit_secret_and_catch_a_typo() {
    let secret = Key::random().unwrap();
    let words = unlock::recovery_words(&secret);
    assert_eq!(words.split(' ').count(), 24);
    let typed = format!("  {}\n", words.to_uppercase().replace(' ', "   "));
    assert_eq!(unlock::recovery_secret(&typed).unwrap().as_bytes(), secret.as_bytes());
    let mut swapped: Vec<&str> = words.split(' ').collect();
    swapped.swap(0, 1);
    let swapped = swapped.join(" ");
    if swapped != words {
        assert!(unlock::recovery_secret(&swapped).is_err() || unlock::recovery_secret(&swapped).unwrap().as_bytes() != secret.as_bytes());
    }
    assert!(unlock::recovery_secret("abandon abandon").is_err(), "twelve words or fewer are not a kit");
    let account = AccountKey::generate().unwrap();
    let wrapped = unlock::wrap_with_secret(&account, &unlock::recovery_secret(&words).unwrap()).unwrap();
    assert_eq!(unlock::unwrap_with_secret(&wrapped, &secret).unwrap().public(), account.public());
}
