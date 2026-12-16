/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Blob roots as Harmos storage layouts: the stamp, refusals and the fingerprint `storage.lock` pins.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fs;
use std::path::Path;
use std::sync::Arc;

// Third Party Imports
use harmos_storage::conformance::formats::{self, LayoutConformance, StorageConformance};
use harmos_storage::{IncompatibleReason, OpenOutcome, StorageLayout};

// Local Imports
use kastalia_blobs::layout::{STAMP, stamp};
use kastalia_blobs::{BlobStore, Error, Folder, Memory};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(future)
}

/* === Tests === */

#[test]
fn released_layouts_match_the_storage_lock() {
    let directory = tempfile::tempdir().unwrap();
    let conformance = StorageConformance {
        lock: Path::new(env!("CARGO_MANIFEST_DIR")).join("storage.lock"),
        layouts: vec![
            LayoutConformance {
                fresh: Arc::new(Folder::open(directory.path().join("files")).unwrap()),
                upgraded: Vec::new(),
            },
            LayoutConformance {
                fresh: Arc::new(Memory::default()),
                upgraded: Vec::new(),
            },
        ],
        histories: Vec::new(),
        objects: None,
    };
    let report = block_on(formats::check(conformance)).unwrap();
    assert!(report.is_clean(), "{report}");
}

#[test]
fn opening_stamps_new_and_released_roots() {
    let directory = tempfile::tempdir().unwrap();
    let fresh = Folder::open(directory.path().join("new")).unwrap();
    assert_eq!(fresh.open_outcome(), OpenOutcome::Current);
    assert_eq!(fs::read_to_string(directory.path().join("new").join(STAMP)).unwrap(), stamp());

    // Releases Before Stamps Wrote Layout 1 Without One; It Opens as Current and Gains the Stamp.
    let released = directory.path().join("released");
    let hash = Folder::new(&released).put(b"kept").unwrap();
    assert!(!released.join(STAMP).exists());
    let opened = Folder::open(&released).unwrap();
    assert_eq!(opened.open_outcome(), OpenOutcome::Current);
    assert_eq!(fs::read_to_string(released.join(STAMP)).unwrap(), stamp());
    assert_eq!(opened.get(&hash).unwrap(), b"kept");
    assert_eq!(opened.list().unwrap(), vec![hash], "the stamp is never listed as a blob");
}

#[test]
fn newer_and_foreign_roots_are_refused_untouched() {
    let directory = tempfile::tempdir().unwrap();
    for (text, reason) in [("kastalia.blobs 2\n", IncompatibleReason::Newer), ("other.format 1\n", IncompatibleReason::Unrecognized)] {
        let root = directory.path().join(reason.to_string().replace(' ', "-"));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join(STAMP), text).unwrap();
        for result in [Folder::open(&root), Folder::open_read_only(&root)] {
            match result {
                Err(Error::Incompatible(refusal)) => assert_eq!(refusal.reason, reason),
                other => panic!("expected a refusal, got {other:?}"),
            }
        }
        assert_eq!(fs::read_to_string(root.join(STAMP)).unwrap(), text, "a refused root keeps its stamp");
    }
}

#[test]
fn read_only_roots_are_never_stamped() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("files");
    let reader = Folder::open_read_only(&root).unwrap();
    assert_eq!(reader.open_outcome(), OpenOutcome::Current);
    assert!(!root.exists());
}
