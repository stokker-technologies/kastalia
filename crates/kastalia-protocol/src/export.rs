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
use std::collections::HashSet;
use std::io::{Error, ErrorKind, Result};
use std::path::{Component, Path, PathBuf};

/* === Constants === */

/// The file of an exported website that names its others, one on each line. The next export to the
/// same folder deletes those it does not write again, so a page that is no longer public goes.
pub const WEBSITE_FILES: &str = "website-files.txt";

/* === Structs === */

/// Writes the files of one export to where it goes, creating folders as needed.
pub struct Writer {
    target: PathBuf,
    folder: bool,

    /// The files a website exported here before is made of.
    earlier: Vec<String>,

    /// The files written so far, in lowercase, as some systems take names that differ in case for one.
    written: HashSet<String>,
}

/* === Implementations === */

impl Writer {
    /// A folder export puts every file under `target` by its path; a single document goes to
    /// `target` itself, and the files it links to beside it.
    pub fn new(target: &Path, folder: bool) -> Self {
        let earlier = if folder { std::fs::read_to_string(target.join(WEBSITE_FILES)).unwrap_or_default() } else { String::new() };
        Self {
            target: target.to_owned(),
            folder,
            earlier: earlier.lines().map(str::to_owned).collect(),
            written: HashSet::new(),
        }
    }

    /// Writes the next file. A `path` that leads out of the target is refused, since a server sent it.
    pub fn write(&mut self, path: &str, bytes: &[u8]) -> Result<()> {
        if !is_inside(path) {
            return Err(Error::new(ErrorKind::InvalidData, format!("the export names a file outside its folder: {path}")));
        }
        let file = match (self.folder, self.written.is_empty()) {
            (true, _) => self.target.join(path),
            (false, true) => self.target.clone(),
            (false, false) => self.target.parent().unwrap_or(Path::new("")).join(path),
        };
        let named = |error: Error| Error::new(error.kind(), format!("{}: {error}", file.display()));
        if let Some(parent) = file.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(named)?;
        }
        std::fs::write(&file, bytes).map_err(named)?;
        self.written.insert(path.to_lowercase());
        Ok(())
    }

    /// Ends the export once all its files are written. A website that replaced an earlier one deletes
    /// the earlier files it does not have, and the folders that leaves empty; no other file is touched.
    pub fn finish(self) -> Result<()> {
        if !self.written.contains(WEBSITE_FILES) {
            return Ok(());
        }
        for path in self.earlier.iter().filter(|path| is_inside(path) && !self.written.contains(&path.to_lowercase())) {
            let file = self.target.join(path);
            match std::fs::remove_file(&file) {
                Err(error) if error.kind() != ErrorKind::NotFound => {
                    return Err(Error::new(
                        error.kind(),
                        format!("cannot delete {}, which is no longer exported: {error}", file.display()),
                    ));
                }
                _ => {}
            }
            // Removing a Folder That Still Holds Something Fails, Which Ends the Climb.
            let mut above = file.parent();
            while let Some(folder) = above.filter(|folder| *folder != self.target && std::fs::remove_dir(folder).is_ok()) {
                above = folder.parent();
            }
        }
        Ok(())
    }
}

/* === Private Functions === */

/// Whether `path` stays inside the folder it is joined to.
fn is_inside(path: &str) -> bool {
    !path.is_empty() && Path::new(path).components().all(|part| matches!(part, Component::Normal(_)))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_goes_to_its_target_and_a_folder_under_it() {
        let root = tempfile::tempdir().unwrap();
        let document = root.path().join("out/Plans.md");
        let mut writer = Writer::new(&document, false);
        writer.write("page.md", b"text").unwrap();
        writer.write("assets/plan.png", b"image").unwrap();
        writer.finish().unwrap();
        assert_eq!(std::fs::read(&document).unwrap(), b"text");
        assert_eq!(std::fs::read(root.path().join("out/assets/plan.png")).unwrap(), b"image");
        let folder = root.path().join("all");
        Writer::new(&folder, true).write("pages/Plans.md", b"text").unwrap();
        assert_eq!(std::fs::read(folder.join("pages/Plans.md")).unwrap(), b"text");
    }

    #[test]
    fn a_path_out_of_the_target_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("all");
        for path in ["", "../escaped", "/escaped", "pages/../../escaped"] {
            assert!(Writer::new(&folder, true).write(path, b"x").is_err(), "{path:?}");
        }
        assert!(!root.path().join("escaped").exists());
    }

    #[test]
    fn a_website_deletes_the_pages_it_no_longer_has_and_nothing_else() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("site");
        let export = |files: &[&str]| {
            let mut writer = Writer::new(&folder, true);
            files.iter().for_each(|file| writer.write(file, b"x").unwrap());
            writer.finish()
        };
        std::fs::write(root.path().join("outside.txt"), b"mine").unwrap();
        export(&["index.html", "work/plan/secret.html"]).unwrap();
        let list = "index.html\nwork/plan/secret.html\n../outside.txt\nassets/Old.png\n";
        std::fs::write(folder.join(WEBSITE_FILES), list).unwrap();
        std::fs::write(folder.join("CNAME"), b"mine").unwrap();
        export(&["pages/Plans.md"]).unwrap();
        assert!(folder.join("work/plan/secret.html").exists(), "Markdown exported there leaves the website");
        export(&["index.html", "assets/old.png", WEBSITE_FILES]).unwrap();
        assert!(!folder.join("work").exists());
        for kept in ["index.html", "assets/old.png", "CNAME", "../outside.txt"] {
            assert!(folder.join(kept).exists(), "{kept}");
        }
    }
}
