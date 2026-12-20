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
use kastalia_crypto::unlock::{self, Params};
use kastalia_crypto::{AccountKey, DeviceKey, GraphKey, Key, fingerprint};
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
    let account = AccountKey::from_seed(Key::from_bytes([1; 32]));
    let public = account.public();
    assert_eq!(hex(&public.exchange), "60171509db12797d9ddc6eec04e955893892377871dc4813b60ec1f2aad2da64");
    assert_eq!(hex(&public.signing), "9e66941dc630cb61b77a69ebaed651561d5435ddce6401c3be62e6c0a1f6e868");
    assert_eq!(fingerprint(&[&public.signing]), "43748 99371 53791 53352 41962 99224");
}

#[test]
fn device_key_from_a_seed() {
    assert_eq!(
        hex(&DeviceKey::from_seed(Key::from_bytes([2; 32])).public().0),
        "8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394"
    );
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
