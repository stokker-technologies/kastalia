/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Pinned outputs for fixed inputs. A change here changes the stored format and breaks every
// existing graph, so update these only together with a format version.

/* === Imports === */

// Third Party Imports
use kastalia_crypto::blob::{self, BlobKey};
use kastalia_crypto::phrase::RecoveryPhrase;
use kastalia_crypto::unlock::{self, Params};
use kastalia_crypto::{AccountKey, DeviceKey, GraphKey, Key};
use sha2::{Digest, Sha256};

/* === Functions === */

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn graph() -> GraphKey {
    GraphKey { epoch: 0, key: Key::from_bytes([7; 32]) }
}

/* === Tests === */

#[test]
fn account_keys_from_a_seed() {
    let public = AccountKey::from_seed(Key::from_bytes([1; 32])).public();
    assert_eq!(public.to_bytes().len(), 3200);
    assert_eq!(public.fingerprint().to_string(), "21088 66461 17752 97949 94578 10908");
}

#[test]
fn device_key_from_a_seed() {
    let device = DeviceKey::from_seed(Key::from_bytes([2; 32]));
    assert_eq!(hex(&device.public().0), "55ca87002c94fef5b84f47ee1d82c0e8b1a13eef2812f428a994815bdc08ce3d");
    assert_eq!(
        hex(&Sha256::digest(device.exchange().public().as_bytes())),
        "2126d22407fe7310ae38962498dc3b39b0cec818935a464646b7b204849d18a2"
    );
}

#[test]
fn phrase_keys_from_words() {
    let phrase =
        RecoveryPhrase::parse("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap();
    assert_eq!(phrase.on("server").signing().public().fingerprint().to_string(), "24730 78996 67396 86121 88864 63070");
}

#[test]
fn graph_key_fingerprint() {
    assert_eq!(graph().fingerprint().to_string(), "16499 64049 68080 94701 78986 70729");
}

#[test]
fn subkey_derivation() {
    assert_eq!(
        hex(Key::from_bytes([3; 32]).derive(b"kastalia operations v1").as_bytes()),
        "f3a91b5426ee448b3383651e806e1c7757d30c4ae16734d25548e0eb0df1bc9f"
    );
}

#[test]
fn password_key() {
    let params = Params { memory_kib: 64, passes: 1, lanes: 1 };
    assert_eq!(
        hex(unlock::password_key("password", &[9; 16], params).unwrap().as_bytes()),
        "1debe6a6f894853ad871192263003f5ea66b302e253da74a28f0fb5ed296ef41"
    );
}

#[test]
fn blob_ciphertext() {
    let plain = vec![42u8; 70_000];
    let key = BlobKey::new(&graph(), &Sha256::digest(&plain)).unwrap();
    assert_eq!(hex(&Sha256::digest(blob::seal(&key, &plain).unwrap())), "0e5a9ee497fe2c427bc4ae9de073fd5bd655ab224376f227acdaced2b6bac7b6");
}

#[test]
fn blob_locator() {
    let plain = vec![42u8; 70_000];
    assert_eq!(blob::locator(&graph(), &Sha256::digest(&plain)), "1fa205efec304c8683fc977bd0a36c9f5ca6871ceba2c14a4888af49b8bfde71");
}
