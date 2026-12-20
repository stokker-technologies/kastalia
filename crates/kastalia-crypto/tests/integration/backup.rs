/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Backup archives open with any recipient's secret and with no other key.

/* === Imports === */

// Third Party Imports
use kastalia_crypto::Error;
use kastalia_crypto::backup::{self, BackupRecipient, BackupSecret};

/* === Tests === */

#[test]
fn any_recipient_opens_an_archive_and_others_cannot() {
    let (first, second, stranger) =
        (BackupSecret::generate().unwrap(), BackupSecret::generate().unwrap(), BackupSecret::generate().unwrap());
    let plain: Vec<u8> = (0..200_000u32).map(|index| index as u8).collect();
    let mut sealed = Vec::new();
    backup::seal_stream(&[first.recipient(), second.recipient()], plain.as_slice(), &mut sealed).unwrap();
    for secret in [&first, &second] {
        let mut opened = Vec::new();
        backup::open_stream(secret, sealed.as_slice(), &mut opened).unwrap();
        assert_eq!(opened, plain);
    }
    assert_eq!(backup::open_stream(&stranger, sealed.as_slice(), &mut Vec::new()), Err(Error::Open));
    let cut = &sealed[..sealed.len() - 100];
    assert!(backup::open_stream(&first, cut, &mut Vec::new()).is_err());
}

#[test]
fn keys_survive_their_text_form() {
    let secret = BackupSecret::generate().unwrap();
    let text = secret.encode();
    assert!(text.starts_with("KASTALIA-BACKUP-SECRET-"));
    assert_eq!(BackupSecret::decode(&text).unwrap().recipient(), secret.recipient());
    let public = secret.recipient().encode();
    assert!(public.starts_with("kastalia-backup-public-"));
    assert_eq!(BackupRecipient::decode(&public).unwrap(), secret.recipient());
    assert!(BackupRecipient::decode("kastalia-backup-public-!!").is_err());
    assert!(BackupSecret::decode(&public).is_err());
}

#[test]
fn an_archive_needs_a_recipient() {
    assert!(backup::seal_stream(&[], &b"x"[..], &mut Vec::new()).is_err());
}
