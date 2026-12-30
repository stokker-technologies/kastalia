/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// How the running copy was installed, which decides whether and how it updates itself. Updating has
// two steps, as in editors that update quietly in the background: `stage` unpacks a verified
// download next to the install while the app keeps running, and `finish` puts it in place when the
// app restarts or quits. A macOS bundle and an AppImage are swapped with renames; the Windows setup's
// files are swapped by a small helper once the app has exited, because Windows will not replace a
// running program. A system package (deb, rpm, MSI), a portable archive or a build from source only
// learn about the release and link to it.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};
use std::process::Command;

// Third Party Imports
use semver::Version;

// Local Imports
use crate::error::{Error, Result};
use crate::stage::{Staged, remove};

/* === Constants === */

/// The uninstaller the NSIS setup writes beside the app; its presence marks a setup install.
const UNINSTALLER: &str = "uninstall.exe";

/// The update helper's file name on Windows.
pub const HELPER: &str = concat!("kastalia-update-helper", ".exe");

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Install {
    /// Installed by the Windows setup into a folder the user owns; the helper swaps the files.
    Setup { exe: PathBuf },

    /// A macOS app bundle; the new bundle replaces it.
    App { bundle: PathBuf },

    /// A Linux AppImage; the new image replaces the file.
    AppImage { path: PathBuf },

    /// Installed by a system package manager or an MSI, which own the files.
    Package,

    /// A portable archive or a build from source.
    Portable,
}

/* === Traits === */

/* === Implementations === */

impl Install {
    /// The running copy's install.
    pub fn detect() -> Self {
        let Ok(exe) = std::env::current_exe() else { return Self::Portable };
        let exe = exe.canonicalize().unwrap_or(exe);
        let appimage = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|path| path.is_file());
        Self::classify(std::env::consts::OS, &exe, appimage, |path| path.exists())
    }

    /// The install `exe` belongs to on `os`; `exists` looks at the file system.
    pub fn classify(os: &str, exe: &Path, appimage: Option<PathBuf>, exists: impl Fn(&Path) -> bool) -> Self {
        match os {
            "windows" => {
                let folder = exe.parent().unwrap_or(Path::new(""));
                if exists(&folder.join(UNINSTALLER)) {
                    Self::Setup { exe: exe.to_owned() }
                } else if exe.to_string_lossy().to_ascii_lowercase().contains("\\program files") {
                    Self::Package
                } else {
                    Self::Portable
                }
            }
            "macos" => {
                let text = exe.to_string_lossy();
                // A Bundle Run From a Disk Image or Moved Aside by Gatekeeper Cannot Be Replaced.
                if text.starts_with("/Volumes/") || text.contains("/AppTranslocation/") {
                    return Self::Portable;
                }
                let bundle = exe.parent().and_then(Path::parent).filter(|contents| contents.ends_with("Contents")).and_then(Path::parent);
                match bundle {
                    Some(bundle)
                        if bundle.extension().is_some_and(|ext| ext == "app") && exe.parent().is_some_and(|dir| dir.ends_with("MacOS")) =>
                    {
                        Self::App { bundle: bundle.to_owned() }
                    }
                    _ => Self::Portable,
                }
            }
            _ => {
                if let Some(path) = appimage {
                    Self::AppImage { path }
                } else if exe.starts_with("/usr") || exe.starts_with("/opt") {
                    Self::Package
                } else {
                    Self::Portable
                }
            }
        }
    }

    /// The install kind's name in feed keys, for installs that replace themselves. The Windows setup
    /// takes `files`, a zip of the install folder, so the helper can swap them without running an
    /// installer.
    pub fn kind(&self) -> Option<&'static str> {
        match self {
            Self::Setup { .. } => Some("files"),
            Self::App { .. } => Some("app"),
            Self::AppImage { .. } => Some("appimage"),
            Self::Package | Self::Portable => None,
        }
    }

    /// Whether this install can apply an update itself.
    pub fn applies_itself(&self) -> bool {
        self.kind().is_some()
    }

    /// The feed keys this install takes its update from, best first.
    pub fn platform_keys(&self) -> Vec<String> {
        self.keys_for(std::env::consts::OS, std::env::consts::ARCH)
    }

    /// The feed keys for this install on `os` and `arch`: the exact build, then a universal one.
    pub fn keys_for(&self, os: &str, arch: &str) -> Vec<String> {
        self.kind().map(|kind| vec![format!("{os}-{arch}-{kind}"), format!("{os}-universal-{kind}")]).unwrap_or_default()
    }

    /// What an update replaces: the install folder, the bundle or the AppImage.
    pub fn target(&self) -> Option<PathBuf> {
        match self {
            Self::Setup { exe } => exe.parent().map(Path::to_owned),
            Self::App { bundle } => Some(bundle.clone()),
            Self::AppImage { path } => Some(path.clone()),
            Self::Package | Self::Portable => None,
        }
    }

    /// Unpacks the verified download at `download` for `version` so it is ready to go in, and
    /// records it in `folder` (the updates folder). The running app is untouched; an update staged
    /// earlier is dropped first. The download is deleted once unpacked.
    pub fn stage(&self, download: &Path, version: &Version, folder: &Path) -> Result<Staged> {
        if let Some(earlier) = Staged::load(folder) {
            earlier.discard();
        }
        let target = self.target().ok_or(Error::Unsupported("this install is updated by downloading the new release"))?;
        let staged = match self {
            Self::Setup { exe } => {
                let root = folder.join(version.to_string());
                remove(&root);
                std::fs::create_dir_all(&root)?;
                let result = (|| {
                    unzip(download, &root)?;
                    let name = exe.file_name().ok_or(Error::Unsupported("the app has no name"))?;
                    let files = find_folder(&root, 2, &|dir| dir.join(name).is_file() && dir.join(HELPER).is_file())
                        .ok_or(Error::Unsupported("the update does not hold this app and its update helper"))?;
                    Ok::<_, Error>(files)
                })();
                let files = result.inspect_err(|_| remove(&root))?;
                Staged {
                    version: version.clone(),
                    path: files,
                    target,
                    scratch: Some(root),
                    folder: folder.to_owned(),
                }
            }
            Self::App { bundle } => {
                let (parent, name) = parent_and_name(bundle)?;
                let scratch = parent.join(format!(".{name}.update"));
                remove(&scratch);
                std::fs::create_dir_all(&scratch).map_err(writable)?;
                let result = (|| {
                    let file = std::fs::File::open(download)?;
                    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
                    tar.set_preserve_permissions(true);
                    tar.unpack(&scratch)?;
                    find_folder(&scratch, 2, &|dir| dir.extension().is_some_and(|ext| ext == "app"))
                        .ok_or(Error::Unsupported("the update holds no app bundle"))
                })();
                let new = result.inspect_err(|_| remove(&scratch))?;
                Staged {
                    version: version.clone(),
                    path: new,
                    target,
                    scratch: Some(scratch),
                    folder: folder.to_owned(),
                }
            }
            Self::AppImage { path } => {
                let (parent, name) = parent_and_name(path)?;
                let next = parent.join(format!(".{name}.update"));
                std::fs::copy(download, &next).map_err(writable)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o755))?;
                }
                Staged {
                    version: version.clone(),
                    path: next,
                    target,
                    scratch: None,
                    folder: folder.to_owned(),
                }
            }
            Self::Package | Self::Portable => unreachable!("no target"),
        };
        std::fs::create_dir_all(folder)?;
        if let Err(error) = staged.save() {
            staged.discard();
            return Err(error);
        }
        let _ = std::fs::remove_file(download);
        Ok(staged)
    }

    /// The update staged in `folder` that this install at `current` should still take. One that is
    /// not newer (it is in already), belongs to another install, lost its files, or failed in the
    /// helper is dropped.
    pub fn pending(&self, folder: &Path, current: &Version) -> Option<Staged> {
        let staged = Staged::load(folder)?;
        let failed = staged.scratch.as_ref().is_some_and(|scratch| scratch.join(kastalia_update_helper::FAILED).exists());
        let usable = staged.version > *current && self.target().as_ref() == Some(&staged.target) && staged.path.exists() && !failed;
        if usable {
            return Some(staged);
        }
        // The Helper That Put It In May Still Be Ending; It Leaves Nothing That Matters Behind.
        if !self.helper_running(&staged) {
            staged.discard();
        }
        None
    }

    /// Whether the Windows helper is swapping `staged` in right now.
    pub fn helper_running(&self, staged: &Staged) -> bool {
        matches!(self, Self::Setup { .. }) && staged.scratch.as_deref().is_some_and(kastalia_update_helper::is_running)
    }

    /// Puts `staged` in place. On macOS and Linux that happens now, with renames, and is safe while
    /// the app runs; on Windows the helper does it once this process has exited. With `relaunch`,
    /// the new version starts once this process is gone, so the caller quits right after.
    /// `uninstall` names the Windows uninstall entry whose version follows the update.
    pub fn finish(&self, staged: &Staged, relaunch: bool, uninstall: &str) -> Result<()> {
        match self {
            Self::Setup { exe } => {
                let helper = staged.path.join(HELPER);
                let mut command = Command::new(&helper);
                command
                    .arg("--wait")
                    .arg(std::process::id().to_string())
                    .arg("--source")
                    .arg(&staged.path)
                    .arg("--target")
                    .arg(&staged.target)
                    .arg("--version")
                    .arg(staged.version.to_string())
                    .arg("--uninstall")
                    .arg(uninstall);
                if relaunch {
                    command.arg("--launch").arg(exe);
                }
                // The Marker Stays: the Next Launch Tells From It Whether the Helper Got the Update In.
                command.spawn()?;
                Ok(())
            }
            Self::App { bundle } => {
                swap_bundle(bundle, &staged.path)?;
                staged.discard();
                if relaunch { relaunch_after_exit(&["open", "-n"], bundle) } else { Ok(()) }
            }
            Self::AppImage { path } => {
                std::fs::rename(&staged.path, path).map_err(writable)?;
                staged.forget();
                if relaunch { relaunch_after_exit(&[], path) } else { Ok(()) }
            }
            Self::Package | Self::Portable => Err(Error::Unsupported("this install is updated by downloading the new release")),
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// The folder holding `path`, and `path`'s file name.
fn parent_and_name(path: &Path) -> Result<(&Path, String)> {
    let parent = path.parent().ok_or(Error::Unsupported("the app has no parent folder"))?;
    let name = path.file_name().ok_or(Error::Unsupported("the app has no name"))?.to_string_lossy().into_owned();
    Ok((parent, name))
}

/// Unpacks the zip at `archive` into `folder`, refusing entries that would land outside it.
fn unzip(archive: &Path, folder: &Path) -> Result<()> {
    let mut zip =
        zip::ZipArchive::new(std::fs::File::open(archive)?).map_err(|error| Error::Feed(format!("the update is not a zip: {error}")))?;
    zip.extract(folder).map_err(|error| Error::Feed(format!("cannot unpack the update: {error}")))
}

/// The first folder at most `depth` levels into `folder` (itself included) that `matches`.
fn find_folder(folder: &Path, depth: usize, matches: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    if matches(folder) {
        return Some(folder.to_owned());
    }
    if depth == 0 {
        return None;
    }
    let mut folders: Vec<PathBuf> =
        std::fs::read_dir(folder).ok()?.filter_map(|entry| entry.ok().map(|entry| entry.path())).filter(|path| path.is_dir()).collect();
    folders.sort();
    folders.iter().find_map(|path| find_folder(path, depth - 1, matches))
}

/// Swaps `bundle` for `new`, keeping the old one until the new one is in place.
fn swap_bundle(bundle: &Path, new: &Path) -> Result<()> {
    let (parent, name) = parent_and_name(bundle)?;
    let old = parent.join(format!(".{name}.old-{}", std::process::id()));
    std::fs::rename(bundle, &old).map_err(writable)?;
    if let Err(error) = std::fs::rename(new, bundle) {
        let _ = std::fs::rename(&old, bundle);
        return Err(writable(error));
    }
    remove(&old);
    Ok(())
}

/// Starts `target` with `launcher` once this process has exited, so two copies never share a graph.
fn relaunch_after_exit(launcher: &[&str], target: &Path) -> Result<()> {
    let script = r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; shift; exec "$@""#;
    Command::new("/bin/sh").args(["-c", script, "sh", &std::process::id().to_string()]).args(launcher).arg(target).spawn()?;
    Ok(())
}

/// A permission failure explained as the folder the app lives in.
fn writable(error: std::io::Error) -> Error {
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        Error::Unsupported("the folder the app is in cannot be written; download the update instead")
    } else {
        Error::Io(error)
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_installs_apart() {
        let none = |_: &Path| false;
        let all = |_: &Path| true;
        let exe = Path::new(r"C:\Users\a\AppData\Local\Kastalia\kastalia.exe");
        assert_eq!(Install::classify("windows", exe, None, all), Install::Setup { exe: exe.to_owned() });
        assert_eq!(Install::classify("windows", Path::new(r"C:\Program Files\Kastalia\kastalia.exe"), None, none), Install::Package);
        assert_eq!(Install::classify("windows", Path::new(r"D:\tools\kastalia\kastalia.exe"), None, none), Install::Portable);

        let mac = Path::new("/Applications/Kastalia.app/Contents/MacOS/kastalia");
        assert_eq!(
            Install::classify("macos", mac, None, none),
            Install::App {
                bundle: PathBuf::from("/Applications/Kastalia.app")
            }
        );
        assert_eq!(
            Install::classify("macos", Path::new("/Volumes/Kastalia/Kastalia.app/Contents/MacOS/kastalia"), None, none),
            Install::Portable
        );
        assert_eq!(Install::classify("macos", Path::new("/Users/a/src/target/release/kastalia"), None, none), Install::Portable);

        let image = PathBuf::from("/home/a/Apps/kastalia.AppImage");
        assert_eq!(
            Install::classify("linux", Path::new("/tmp/.mount_x/usr/bin/kastalia"), Some(image.clone()), none),
            Install::AppImage { path: image }
        );
        assert_eq!(Install::classify("linux", Path::new("/usr/bin/kastalia"), None, none), Install::Package);
        assert_eq!(Install::classify("linux", Path::new("/home/a/kastalia/kastalia"), None, none), Install::Portable);
    }

    #[test]
    fn keys_name_the_build_then_a_universal_one() {
        let app = Install::App {
            bundle: PathBuf::from("/Applications/Kastalia.app"),
        };
        assert_eq!(app.keys_for("macos", "aarch64"), ["macos-aarch64-app", "macos-universal-app"]);
        assert!(Install::Package.keys_for("linux", "x86_64").is_empty());
    }

    fn version() -> Version {
        Version::new(0, 1, 1)
    }

    #[cfg(unix)]
    #[test]
    fn stages_an_appimage_beside_it_and_swaps_it_on_finish() {
        let folder = tempfile::tempdir().unwrap();
        let (path, updates) = (folder.path().join("Kastalia.AppImage"), folder.path().join("updates"));
        let download = folder.path().join("download");
        std::fs::write(&path, "old").unwrap();
        std::fs::write(&download, "new").unwrap();
        let install = Install::AppImage { path: path.clone() };

        let staged = install.stage(&download, &version(), &updates).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old", "staging leaves the running copy alone");
        assert!(!download.exists());
        assert_eq!(install.pending(&updates, &Version::new(0, 1, 0)), Some(staged.clone()));

        install.finish(&staged, false, "Kastalia").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(install.pending(&updates, &Version::new(0, 1, 0)), None, "a finished update is no longer pending");
    }

    #[test]
    fn stages_a_bundle_and_swaps_it_on_finish() {
        let folder = tempfile::tempdir().unwrap();
        let bundle = folder.path().join("Kastalia.app");
        std::fs::create_dir_all(bundle.join("Contents")).unwrap();
        std::fs::write(bundle.join("Contents/version"), "old").unwrap();

        let source = folder.path().join("source/kastalia-0.1.1-universal-apple-darwin/Kastalia.app/Contents");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("version"), "new").unwrap();
        let archive = folder.path().join("update.tar.gz");
        let mut tar =
            tar::Builder::new(flate2::write::GzEncoder::new(std::fs::File::create(&archive).unwrap(), flate2::Compression::fast()));
        tar.append_dir_all("kastalia-0.1.1-universal-apple-darwin", folder.path().join("source/kastalia-0.1.1-universal-apple-darwin"))
            .unwrap();
        tar.into_inner().unwrap().finish().unwrap();

        let install = Install::App { bundle: bundle.clone() };
        let staged = install.stage(&archive, &version(), &folder.path().join("updates")).unwrap();
        assert_eq!(std::fs::read_to_string(bundle.join("Contents/version")).unwrap(), "old");
        install.finish(&staged, false, "Kastalia").unwrap();
        assert_eq!(std::fs::read_to_string(bundle.join("Contents/version")).unwrap(), "new");
        let leftovers: Vec<_> = std::fs::read_dir(folder.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().starts_with('.'))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn stages_windows_files_for_the_helper() {
        use std::io::Write as _;
        let folder = tempfile::tempdir().unwrap();
        let app = folder.path().join("app");
        std::fs::create_dir_all(&app).unwrap();
        let archive = folder.path().join("kastalia-0.1.1-x86_64-pc-windows-msvc.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        for name in ["kastalia.exe", HELPER, "organization/organization.toml"] {
            zip.start_file(format!("kastalia-0.1.1-x86_64-pc-windows-msvc/{name}"), zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(name.as_bytes()).unwrap();
        }
        zip.finish().unwrap();

        let install = Install::Setup { exe: app.join("kastalia.exe") };
        let updates = folder.path().join("updates");
        let staged = install.stage(&archive, &version(), &updates).unwrap();
        assert!(staged.path.ends_with("0.1.1/kastalia-0.1.1-x86_64-pc-windows-msvc"));
        assert_eq!(staged.target, app);
        assert!(staged.path.join("organization/organization.toml").is_file());
        assert!(install.pending(&updates, &Version::new(0, 1, 0)).is_some());

        // A Helper That Failed Marks It, and the Update Is Dropped Rather Than Tried on Every Launch.
        std::fs::write(staged.scratch.as_ref().unwrap().join(kastalia_update_helper::FAILED), "no").unwrap();
        assert!(install.pending(&updates, &Version::new(0, 1, 0)).is_none());
        assert!(!updates.join("0.1.1").exists());
    }

    #[test]
    fn drops_updates_that_are_in_or_belong_elsewhere() {
        let folder = tempfile::tempdir().unwrap();
        let (path, updates) = (folder.path().join("Kastalia.AppImage"), folder.path().join("updates"));
        std::fs::write(&path, "old").unwrap();
        let download = folder.path().join("download");
        std::fs::write(&download, "new").unwrap();
        let install = Install::AppImage { path: path.clone() };
        let staged = install.stage(&download, &version(), &updates).unwrap();

        let other = Install::AppImage {
            path: folder.path().join("Other.AppImage"),
        };
        assert!(other.pending(&updates, &Version::new(0, 1, 0)).is_none());
        assert!(!staged.path.exists(), "an update for another install is dropped");

        std::fs::write(&download, "new").unwrap();
        install.stage(&download, &version(), &updates).unwrap();
        assert!(install.pending(&updates, &version()).is_none(), "the running version already has it");
    }
}
