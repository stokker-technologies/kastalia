/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Account, device and graph keys: sealing to members and devices, signatures of both kinds and an
// account's own sealed data.

/* === Imports === */

// Third Party Imports
use kastalia_crypto::{AccountKey, AccountPublic, DeviceKey, Error, GraphKey, HybridSignature, Purpose, Signature, enrollment, seal};

/* === Tests === */

#[test]
fn graph_key_sealed_to_a_member_opens_only_for_that_member() {
    let owner = AccountKey::generate().unwrap();
    let member = AccountKey::generate().unwrap();
    let graph = GraphKey::generate(3).unwrap();
    let sealed = member.public().exchange.seal(&graph.to_bytes(), b"graph g1").unwrap();
    assert_eq!(sealed.len(), graph.to_bytes().len() + seal::OVERHEAD);
    let opened = GraphKey::from_bytes(&member.open(&sealed, b"graph g1").unwrap()).unwrap();
    assert_eq!(opened, graph);
    assert_eq!(opened.fingerprint(), graph.fingerprint());
    assert_eq!(owner.open(&sealed, b"graph g1"), Err(Error::Open));
    assert_eq!(member.open(&sealed, b"graph g2"), Err(Error::Open));
}

#[test]
fn a_changed_sealed_key_does_not_open() {
    let member = AccountKey::generate().unwrap();
    let sealed = member.public().exchange.seal(b"secret", b"").unwrap();
    // One Bit in the ML-KEM Part, the X25519 Part, the Nonce and the Ciphertext.
    for at in [1, 1 + 1088, 1 + 1120, sealed.len() - 1] {
        let mut changed = sealed.clone();
        changed[at] ^= 1;
        assert_eq!(member.open(&changed, b""), Err(Error::Open), "byte {at}");
    }
    assert_eq!(member.open(&sealed[..10], b""), Err(Error::Format("sealed key")));
}

#[test]
fn a_new_account_key_reaches_one_device() {
    let (kept, lost) = (DeviceKey::generate().unwrap(), DeviceKey::generate().unwrap());
    let sealed = kept.exchange().public().seal(b"account key", b"account a1").unwrap();
    assert_eq!(kept.exchange().open(&sealed, b"account a1").unwrap(), b"account key");
    assert_eq!(lost.exchange().open(&sealed, b"account a1"), Err(Error::Open));
}

#[test]
fn an_accounts_own_data_needs_its_key_and_context() {
    let account = AccountKey::generate().unwrap();
    let sealed = account.seal_own(b"Dana's Laptop", b"device d1").unwrap();
    assert_eq!(account.open_own(&sealed, b"device d1").unwrap(), b"Dana's Laptop");
    assert_eq!(account.open_own(&sealed, b"device d2"), Err(Error::Open));
    assert_eq!(AccountKey::generate().unwrap().open_own(&sealed, b"device d1"), Err(Error::Open));
}

#[test]
fn device_signatures_refuse_other_bytes_or_keys() {
    let device = DeviceKey::generate().unwrap();
    let signature = device.sign(b"envelope");
    device.public().verify(b"envelope", &signature).unwrap();
    assert_eq!(device.public().verify(b"envelope!", &signature), Err(Error::Signature));
    assert_eq!(DeviceKey::generate().unwrap().public().verify(b"envelope", &signature), Err(Error::Signature));
    assert!(Signature::from_slice(&[0; 10]).is_err());
}

#[test]
fn an_account_signature_needs_both_halves_and_its_purpose() {
    let account = AccountKey::generate().unwrap();
    let device = DeviceKey::generate().unwrap();
    let message = enrollment("d1", &device.public(), &device.exchange().public());
    let signature = account.sign(Purpose::Enrollment, &message).unwrap();
    let public = AccountPublic::from_slice(&account.public().to_bytes()).unwrap();
    assert_eq!(public, account.public());
    assert_eq!(public.fingerprint(), account.public().fingerprint());
    public.verify(Purpose::Enrollment, &message, &signature).unwrap();
    assert_eq!(public.verify(Purpose::Join, &message, &signature), Err(Error::Signature), "made for another purpose");
    let other = enrollment("d2", &device.public(), &device.exchange().public());
    assert_eq!(public.verify(Purpose::Enrollment, &other, &signature), Err(Error::Signature));
    // Breaking Either Half Breaks It.
    for at in [0, 64, signature.as_bytes().len() - 1] {
        let mut changed = signature.as_bytes().to_vec();
        changed[at] ^= 1;
        let changed = HybridSignature::from_slice(&changed).unwrap();
        assert_eq!(public.verify(Purpose::Enrollment, &message, &changed), Err(Error::Signature), "byte {at}");
    }
}

#[test]
fn rotation_moves_to_the_next_epoch_with_a_new_key() {
    let first = GraphKey::generate(0).unwrap();
    let second = first.rotate().unwrap();
    assert_eq!(second.epoch, 1);
    assert_ne!(second.key, first.key);
    assert_ne!(second.fingerprint(), first.fingerprint());
}

#[test]
fn fingerprints_are_six_groups_of_five_digits() {
    let print = AccountKey::generate().unwrap().public().fingerprint().to_string();
    assert_eq!(print.len(), 6 * 5 + 5);
    assert!(print.split(' ').all(|group| group.len() == 5 && group.bytes().all(|byte| byte.is_ascii_digit())));
}
