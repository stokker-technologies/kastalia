/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// How the running copy was installed, which decides whether it can update itself. The Windows setup,
// a macOS app bundle and an AppImage replace themselves; a system package (deb, rpm, MSI), a
// portable archive or a build from source only learn about the release and link to it.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};
use std::process::Command;

// Third Party Imports

// Local Imports
use crate::error::{Error, Result};

/* === Constants === */

/// The uninstaller the NSIS setup writes beside the app; its presence marks a setup install.
const UNINSTALLER: &str = "uninstall.exe";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Install {
    /// Installed by the Windows setup; the new setup runs passively and starts the app again.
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

    /// The install kind's name in feed keys, for installs that replace themselves.
    pub fn kind(&self) -> Option<&'static str> {
        match self {
            Self::Setup { .. } => Some("setup"),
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

    /// Puts the downloaded, verified update at `staged` in place and arranges for the app to start
    /// again once this process exits. The caller quits right after.
    pub fn apply(&self, staged: &Path) -> Result<()> {
        match self {
            Self::Setup { .. } => {
                // `/P` Runs the Setup With a Progress Bar Only and `/R` Starts the App When It Is Done.
                Command::new(staged).args(["/P", "/R"]).spawn()?;
                Ok(())
            }
            Self::App { bundle } => {
                replace_bundle(bundle, staged)?;
                relaunch(&["open", "-n"], bundle)
            }
            Self::AppImage { path } => {
                replace_file(path, staged)?;
                relaunch(&[], path)
            }
            Self::Package | Self::Portable => Err(Error::Unsupported("this install is updated by downloading the new release")),
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// Swaps `bundle` for the `.app` inside the gzipped tar at `archive`, keeping the old one until the
/// new one is in place.
fn replace_bundle(bundle: &Path, archive: &Path) -> Result<()> {
    let parent = bundle.parent().ok_or(Error::Unsupported("the app has no parent folder"))?;
    let name = bundle.file_name().ok_or(Error::Unsupported("the app has no name"))?.to_string_lossy().into_owned();
    let unpacked = parent.join(format!(".{name}.update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&unpacked);
    std::fs::create_dir_all(&unpacked).map_err(writable)?;
    let result = (|| {
        let file = std::fs::File::open(archive)?;
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
        tar.set_preserve_permissions(true);
        tar.unpack(&unpacked)?;
        let new = find_bundle(&unpacked, 2).ok_or(Error::Unsupported("the update holds no app bundle"))?;
        let old = parent.join(format!(".{name}.old-{}", std::process::id()));
        std::fs::rename(bundle, &old).map_err(writable)?;
        if let Err(error) = std::fs::rename(&new, bundle) {
            let _ = std::fs::rename(&old, bundle);
            return Err(writable(error));
        }
        let _ = std::fs::remove_dir_all(&old);
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&unpacked);
    result
}

/// The first `.app` folder at most `depth` levels into `folder`.
fn find_bundle(folder: &Path, depth: usize) -> Option<PathBuf> {
    let mut folders: Vec<PathBuf> =
        std::fs::read_dir(folder).ok()?.filter_map(|entry| entry.ok().map(|entry| entry.path())).filter(|path| path.is_dir()).collect();
    folders.sort();
    if let Some(bundle) = folders.iter().find(|path| path.extension().is_some_and(|ext| ext == "app")) {
        return Some(bundle.clone());
    }
    if depth <= 1 {
        return None;
    }
    folders.iter().find_map(|path| find_bundle(path, depth - 1))
}

/// Replaces the file at `path` with `staged` in one rename, executable.
fn replace_file(path: &Path, staged: &Path) -> Result<()> {
    let parent = path.parent().ok_or(Error::Unsupported("the app has no parent folder"))?;
    let name = path.file_name().ok_or(Error::Unsupported("the app has no name"))?.to_string_lossy().into_owned();
    let next = parent.join(format!(".{name}.update-{}", std::process::id()));
    std::fs::copy(staged, &next).map_err(writable)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o755))?;
    }
    if let Err(error) = std::fs::rename(&next, path) {
        let _ = std::fs::remove_file(&next);
        return Err(writable(error));
    }
    let _ = std::fs::remove_file(staged);
    Ok(())
}

/// Starts `target` with `launcher` once this process has exited, so two copies never share a graph.
fn relaunch(launcher: &[&str], target: &Path) -> Result<()> {
    if cfg!(windows) {
        return Err(Error::Unsupported("relaunching is done by the Windows setup"));
    }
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

    #[cfg(unix)]
    #[test]
    fn replaces_a_file_in_place() {
        let folder = tempfile::tempdir().unwrap();
        let (path, staged) = (folder.path().join("kastalia.AppImage"), folder.path().join("staged"));
        std::fs::write(&path, "old").unwrap();
        std::fs::write(&staged, "new").unwrap();
        replace_file(&path, &staged).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        assert!(!staged.exists());
    }

    #[test]
    fn swaps_a_bundle_for_the_one_in_the_archive() {
        let folder = tempfile::tempdir().unwrap();
        let bundle = folder.path().join("Kastalia.app");
        std::fs::create_dir_all(bundle.join("Contents")).unwrap();
        std::fs::write(bundle.join("Contents/version"), "old").unwrap();

        let source = folder.path().join("source/kastalia-0.1.1-macos-universal/Kastalia.app/Contents");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("version"), "new").unwrap();
        let archive = folder.path().join("update.tar.gz");
        let mut tar =
            tar::Builder::new(flate2::write::GzEncoder::new(std::fs::File::create(&archive).unwrap(), flate2::Compression::fast()));
        tar.append_dir_all("kastalia-0.1.1-macos-universal", folder.path().join("source/kastalia-0.1.1-macos-universal")).unwrap();
        tar.into_inner().unwrap().finish().unwrap();

        replace_bundle(&bundle, &archive).unwrap();
        assert_eq!(std::fs::read_to_string(bundle.join("Contents/version")).unwrap(), "new");
        let leftovers: Vec<_> = std::fs::read_dir(folder.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().starts_with('.'))
            .collect();
        assert!(leftovers.is_empty());
    }
}
