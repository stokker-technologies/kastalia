/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A folder store keeps each blob once, under its hash, and refuses damaged or foreign ones.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fs;

// Third Party Imports

// Local Imports
use kastalia_blobs::{BlobStore, Error, Folder, Memory, hash};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[test]
fn equal_bytes_share_one_blob() {
    let directory = tempfile::tempdir().unwrap();
    let store = Folder::new(directory.path().join("graph.files"));
    let first = store.put(b"hello").unwrap();
    assert_eq!(store.put(b"hello").unwrap(), first, "storing again changes nothing");
    assert_eq!(first, hash(b"hello"));
    assert_eq!(store.get(&first).unwrap(), b"hello");
    let path = store.local_path(&first).unwrap();
    assert_eq!(path, directory.path().join("graph.files").join(&first[..2]).join(&first));
    let entries = fs::read_dir(path.parent().unwrap()).unwrap().count();
    assert_eq!(entries, 1, "no temporary file is left behind");
}

#[test]
fn missing_damaged_and_foreign_blobs_are_refused() {
    let directory = tempfile::tempdir().unwrap();
    let store = Folder::new(directory.path());
    let missing = hash(b"never stored");
    assert!(!store.has(&missing).unwrap());
    assert!(matches!(store.get(&missing), Err(Error::Missing(_))));
    assert!(matches!(store.get("../secrets"), Err(Error::InvalidHash(_))));

    let stored = store.put(b"original").unwrap();
    fs::write(store.local_path(&stored).unwrap(), b"tampered").unwrap();
    assert!(matches!(store.get(&stored), Err(Error::Corrupt(_))));
}

#[test]
fn memory_stores_write_files_for_viewers() {
    let store = Memory::default();
    let stored = store.put(b"in memory").unwrap();
    assert!(store.has(&stored).unwrap());
    assert_eq!(fs::read(store.local_path(&stored).unwrap()).unwrap(), b"in memory");
}
