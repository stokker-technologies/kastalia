/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Where an export's files go on disk. The app writes them itself, and the Rust SDK writes what a
// server streams to it; both place them here, so an export looks the same whoever asked for it.

/* === Imports === */

// Standard Library Imports
use std::io::{Error, ErrorKind, Result};
use std::path::{Component, Path};

/* === Public Functions === */

/// Writes one exported file under `target`, creating folders as needed. A folder export puts every
/// file under `target` by its `path`; a single document goes to `target` itself when `first`, and
/// the files it links to beside it. A `path` that leads out of there is refused, since a server
/// sent it.
pub fn place(target: &Path, folder: bool, first: bool, path: &str, bytes: &[u8]) -> Result<()> {
    let inside = Path::new(path);
    if path.is_empty() || !inside.components().all(|part| matches!(part, Component::Normal(_))) {
        return Err(Error::new(ErrorKind::InvalidData, format!("the export names a file outside its folder: {path}")));
    }
    let file = match (folder, first) {
        (true, _) => target.join(inside),
        (false, true) => target.to_owned(),
        (false, false) => target.parent().unwrap_or(Path::new("")).join(inside),
    };
    let named = |error: Error| Error::new(error.kind(), format!("{}: {error}", file.display()));
    if let Some(parent) = file.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(named)?;
    }
    std::fs::write(&file, bytes).map_err(named)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_goes_to_its_target_and_a_folder_under_it() {
        let root = tempfile::tempdir().unwrap();
        let document = root.path().join("out/Plans.md");
        place(&document, false, true, "page.md", b"text").unwrap();
        place(&document, false, false, "assets/plan.png", b"image").unwrap();
        assert_eq!(std::fs::read(&document).unwrap(), b"text");
        assert_eq!(std::fs::read(root.path().join("out/assets/plan.png")).unwrap(), b"image");
        let folder = root.path().join("all");
        place(&folder, true, true, "pages/Plans.md", b"text").unwrap();
        assert_eq!(std::fs::read(folder.join("pages/Plans.md")).unwrap(), b"text");
    }

    #[test]
    fn a_path_out_of_the_target_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("all");
        for path in ["", "../escaped", "/escaped", "pages/../../escaped"] {
            assert!(place(&folder, true, true, path, b"x").is_err(), "{path:?}");
        }
        assert!(!root.path().join("escaped").exists());
    }
}
