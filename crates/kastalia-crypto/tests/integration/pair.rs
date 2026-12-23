/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Adding a device with a code: both devices check each other, and a code is good for one try.

/* === Imports === */

// Third Party Imports
use kastalia_crypto::Error;
use kastalia_crypto::pair::DeviceCode;

/* === Tests === */

#[test]
fn the_typed_code_hands_over_the_account_key() {
    let shown = DeviceCode::generate("WDJB").unwrap();
    let text = shown.show();
    assert_eq!(text.len(), 9);
    let typed = DeviceCode::parse(&text.to_lowercase().replace('-', " ")).unwrap();
    assert_eq!(typed.locator, "WDJB");
    let approver = typed.approve().unwrap();
    let (answer, waiting) = shown.answer(&approver.share(), b"Laptop, Windows").unwrap();
    let joiner = approver.check(&answer).unwrap();
    assert_eq!(joiner.details, b"Laptop, Windows");
    let grant = joiner.grant(b"the account key").unwrap();
    assert_eq!(waiting.open(&grant).unwrap().as_slice(), b"the account key");
    for at in [8, grant.len() - 1] {
        let mut changed = grant.clone();
        changed[at] ^= 1;
        assert!(waiting.open(&changed).is_err(), "byte {at}");
    }
}

#[test]
fn a_wrong_code_shows_nothing_of_the_new_device() {
    let shown = DeviceCode::parse("WDJB-MJHT").unwrap();
    let approver = DeviceCode::parse("WDJB-MJHU").unwrap().approve().unwrap();
    let (answer, _) = shown.answer(&approver.share(), b"Laptop").unwrap();
    assert!(matches!(approver.check(&answer), Err(Error::Open)));
}

#[test]
fn a_server_cannot_swap_the_new_devices_key_or_the_grant() {
    // It Answers With a Key of Its Own, Without Knowing the Code.
    let approver = DeviceCode::parse("WDJB-MJHT").unwrap().approve().unwrap();
    let (forged, _) = DeviceCode::generate("WDJB").unwrap().answer(&approver.share(), b"Laptop").unwrap();
    assert!(matches!(approver.check(&forged), Err(Error::Open)));

    // It Plays the Approving Device and Grants a Key It Knows.
    let shown = DeviceCode::parse("WDJB-MJHT").unwrap();
    let server = DeviceCode::parse("WDJB-ZZZZ").unwrap().approve().unwrap();
    let (_, waiting) = shown.answer(&server.share(), b"Laptop").unwrap();
    let other = DeviceCode::parse("WDJB-ZZZZ").unwrap();
    let approver = DeviceCode::parse("WDJB-ZZZZ").unwrap().approve().unwrap();
    let (answer, _) = other.answer(&approver.share(), b"Laptop").unwrap();
    let grant = approver.check(&answer).unwrap().grant(b"a key of the server's").unwrap();
    assert!(matches!(waiting.open(&grant), Err(Error::Open)));
}

#[test]
fn codes_have_two_halves_of_four_letters() {
    for wrong in ["", "WDJB", "WDJB-MJH", "WDJB-MJHTX", "WDJB-MJH0", "WDJB-MJHI", "WDJÖ-MJHT"] {
        assert!(DeviceCode::parse(wrong).is_err(), "{wrong}");
    }
}
