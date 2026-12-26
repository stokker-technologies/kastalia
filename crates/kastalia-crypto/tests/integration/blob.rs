/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Blobs: chunked sealing, deduplication inside a graph and refusal of cut or reordered files.

/* === Imports === */

// Third Party Imports
use kastalia_crypto::blob::{self, BlobKey, CHUNK, SEALED_CHUNK};
use kastalia_crypto::{Error, GraphKey};

/* === Functions === */

fn bytes(len: usize) -> Vec<u8> {
    (0..len).map(|index| (index * 31 % 251) as u8).collect()
}

/* === Tests === */

#[test]
fn files_of_every_boundary_size_round_trip() {
    let graph = GraphKey::generate(0).unwrap();
    for len in [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 3 * CHUNK, 3 * CHUNK + 17] {
        let plain = bytes(len);
        let key = BlobKey::new(&graph, b"hash").unwrap();
        let sealed = blob::seal(&key, &plain).unwrap();
        assert_eq!(sealed.len() as u64, blob::sealed_len(len as u64), "length for {len}");
        assert_eq!(blob::open(&key, &sealed).unwrap(), plain, "round trip for {len}");
    }
}

#[test]
fn one_file_seals_to_the_same_bytes_in_a_graph_and_differently_elsewhere() {
    let graph = GraphKey::generate(0).unwrap();
    let plain = bytes(1000);
    let a = blob::seal(&BlobKey::new(&graph, b"h").unwrap(), &plain).unwrap();
    let b = blob::seal(&BlobKey::new(&graph, b"h").unwrap(), &plain).unwrap();
    let other = blob::seal(&BlobKey::new(&GraphKey::generate(0).unwrap(), b"h").unwrap(), &plain).unwrap();
    assert_eq!(a, b);
    assert_ne!(a, other);
}

#[test]
fn a_cut_extended_or_reordered_file_fails() {
    let graph = GraphKey::generate(0).unwrap();
    let key = BlobKey::new(&graph, b"h").unwrap();
    let sealed = blob::seal(&key, &bytes(3 * CHUNK)).unwrap();
    // Dropping the last chunk leaves a full chunk not marked last.
    assert_eq!(blob::open(&key, &sealed[..sealed.len() - SEALED_CHUNK]), Err(Error::Open));
    let mut extended = sealed.clone();
    extended.extend_from_slice(&[0; 20]);
    assert_eq!(blob::open(&key, &extended), Err(Error::Open));
    let mut swapped = sealed.clone();
    let (first, second) = (blob::chunk_offset(0) as usize, blob::chunk_offset(1) as usize);
    let chunk: Vec<u8> = swapped[first..second].to_vec();
    swapped.copy_within(second..second + SEALED_CHUNK, first);
    swapped[second..second + SEALED_CHUNK].copy_from_slice(&chunk);
    assert_eq!(blob::open(&key, &swapped), Err(Error::Open));
    assert!(blob::open(&BlobKey::new(&graph, b"other").unwrap(), &sealed).is_err());
}

#[test]
fn any_chunk_opens_alone_for_seeking() {
    let graph = GraphKey::generate(0).unwrap();
    let key = BlobKey::new(&graph, b"h").unwrap();
    let plain = bytes(2 * CHUNK + 5);
    let sealed = blob::seal(&key, &plain).unwrap();
    let start = blob::chunk_offset(1) as usize;
    let middle = key.open_chunk(1, false, &sealed[start..start + SEALED_CHUNK]).unwrap();
    assert_eq!(middle, plain[CHUNK..2 * CHUNK]);
    let last = key.open_chunk(2, true, &sealed[blob::chunk_offset(2) as usize..]).unwrap();
    assert_eq!(last, plain[2 * CHUNK..]);
    assert!(key.open_chunk(1, true, &sealed[start..start + SEALED_CHUNK]).is_err());
}
