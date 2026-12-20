/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Envelopes: payloads open only under their own header, kind and epoch.

/* === Imports === */

// Third Party Imports
use kastalia_crypto::envelope::{self, Header, Kind, OVERHEAD};
use kastalia_crypto::{Error, GraphKey};

/* === Constants === */

const HEADER: Header<'static> = Header {
    graph: "g1",
    id: "op-7",
    device: "d1",
    clock: b"\x00\x01",
};

/* === Tests === */

#[test]
fn a_payload_opens_with_its_header_and_any_held_epoch() {
    let old = GraphKey::generate(0).unwrap();
    let new = old.rotate().unwrap();
    let sealed = envelope::seal(&new, Kind::Operation, &HEADER, b"set title").unwrap();
    assert_eq!(sealed.len(), OVERHEAD + 9);
    assert_eq!(envelope::peek(&sealed).unwrap(), (Kind::Operation, 1));
    assert_eq!(envelope::open(&[old.clone(), new.clone()], Kind::Operation, &HEADER, &sealed).unwrap(), b"set title");
    assert_eq!(envelope::open(&[old], Kind::Operation, &HEADER, &sealed), Err(Error::Open));
}

#[test]
fn moving_a_payload_to_another_header_or_kind_fails() {
    let key = GraphKey::generate(0).unwrap();
    let sealed = envelope::seal(&key, Kind::Operation, &HEADER, b"payload").unwrap();
    let keys = [key];
    for header in [
        Header { graph: "g2", ..HEADER },
        Header { id: "op-8", ..HEADER },
        Header { device: "d2", ..HEADER },
        Header { clock: b"\x00\x02", ..HEADER },
    ] {
        assert_eq!(envelope::open(&keys, Kind::Operation, &header, &sealed), Err(Error::Open));
    }
    assert_eq!(envelope::open(&keys, Kind::Presence, &HEADER, &sealed), Err(Error::Open));
    let mut relabelled = sealed.clone();
    relabelled[1] = Kind::Presence as u8;
    assert_eq!(envelope::open(&keys, Kind::Presence, &HEADER, &relabelled), Err(Error::Open));
}

#[test]
fn changed_or_short_bytes_fail() {
    let key = GraphKey::generate(0).unwrap();
    let mut sealed = envelope::seal(&key, Kind::Snapshot, &HEADER, b"snapshot").unwrap();
    let keys = [key];
    let middle = sealed.len() - 3;
    sealed[middle] ^= 0x80;
    assert_eq!(envelope::open(&keys, Kind::Snapshot, &HEADER, &sealed), Err(Error::Open));
    assert_eq!(envelope::open(&keys, Kind::Snapshot, &HEADER, &sealed[..OVERHEAD - 1]), Err(Error::Format("envelope")));
}

#[test]
fn sealing_twice_gives_different_bytes() {
    let key = GraphKey::generate(0).unwrap();
    let a = envelope::seal(&key, Kind::Metadata, &HEADER, b"title").unwrap();
    let b = envelope::seal(&key, Kind::Metadata, &HEADER, b"title").unwrap();
    assert_ne!(a, b);
}
