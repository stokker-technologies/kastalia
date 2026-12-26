/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Remote credentials: the OS keychain, or this session only when there is none. A machine without one,
// such as a server, can keep them in a file instead, once the person asked for that.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, HashMap};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

// Third Party Imports

// Local Imports
use crate::Result;

/* === Constants === */

/// The keychain service every Kastalia credential is filed under.
pub const SERVICE: &str = "kastalia";

/// The file that holds secrets where there is no keychain, in the config directory.
const SECRETS: &str = "secrets.toml";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The OS keychain: Credential Manager on Windows, Keychain on macOS, the Secret Service on Linux.
/// When it cannot be reached, secrets are kept for this session only, unless [`Self::or_file`] made a
/// file for them on this machine.
pub struct Keychain {
    session: Session,
    file: SecretFile,

    /// Whether saving a secret may make the file, which someone asked for.
    allowed: bool,

    /// Whether new secrets go to the file even though there is a keychain.
    insecure: bool,
}

/// Secrets in a file only this account can read. It is used once it exists, and never made unasked.
struct SecretFile(PathBuf);

/// Secrets in memory, gone when the app quits.
#[derive(Default)]
pub struct Session {
    secrets: Mutex<HashMap<String, String>>,
}

/* === Enums === */

/// Where a secret was saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Saved {
    Keychain,

    /// There is no keychain, and this machine keeps secrets in a file instead.
    File,

    /// No keychain could be reached; the secret lasts until the app quits.
    Session,
}

/* === Traits === */

/// A store of secrets by key.
pub trait Secrets: Send + Sync {
    fn get(&self, key: &str) -> Option<String>;

    fn set(&self, key: &str, secret: &str) -> Result<Saved>;

    fn delete(&self, key: &str) -> Result<()>;

    /// Where the secret `key` is kept, or `None` when there is none.
    fn place(&self, key: &str) -> Option<Saved>;
}

/* === Implementations === */

impl Default for Keychain {
    fn default() -> Self {
        Self::beside(&crate::config_dir())
    }
}

impl Keychain {
    fn beside(config: &Path) -> Self {
        Self {
            session: Session::default(),
            file: SecretFile(config.join(SECRETS)),
            allowed: false,
            insecure: false,
        }
    }

    /// Lets this machine keep secrets in a file when it has no keychain. The first secret saved makes
    /// the file, so that a login that comes to nothing leaves none.
    pub fn or_file() -> Self {
        Self { allowed: true, ..Self::default() }
    }

    /// Saves new secrets in the file instead of the keychain, for a machine whose keychain is locked
    /// when nobody is at it.
    pub fn insecure() -> Self {
        Self { insecure: true, ..Self::or_file() }
    }

    /// The file secrets go to where there is no keychain, whether or not it exists.
    pub fn file(&self) -> &Path {
        &self.file.0
    }

    /// Whether this machine has a keychain this account can use now.
    pub fn is_reachable() -> bool {
        let probe = keyring::Entry::new(SERVICE, "probe").and_then(|entry| entry.get_password());
        matches!(probe, Ok(_) | Err(keyring::Error::NoEntry))
    }

    /// Saves a secret in the file, or answers `false` when this machine keeps none there.
    fn save_in_file(&self, key: &str, secret: &str) -> Result<bool> {
        if self.allowed && !self.file.0.exists() {
            self.file.write(&BTreeMap::new())?;
        }
        self.file.change(|secrets| drop(secrets.insert(key.to_owned(), secret.to_owned())))
    }
}

impl SecretFile {
    fn read(&self) -> Result<BTreeMap<String, String>> {
        let text = std::fs::read_to_string(&self.0)?;
        toml::from_str(&text).map_err(|_| crate::Error::Keychain(format!("{} is damaged", self.0.display())))
    }

    /// Replaces the file through a temporary one that is private from the moment it exists.
    fn write(&self, secrets: &BTreeMap<String, String>) -> Result<()> {
        if let Some(folder) = self.0.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let temporary = self.0.with_extension("toml.tmp");
        match std::fs::remove_file(&temporary) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        let mut file = create_private(&temporary)?;
        file.write_all(toml::to_string(secrets)?.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, &self.0)?;
        Ok(())
    }

    fn get(&self, key: &str) -> Option<String> {
        self.read().ok()?.remove(key)
    }

    /// Changes the file, or answers `false` when this machine has none.
    fn change(&self, change: impl FnOnce(&mut BTreeMap<String, String>)) -> Result<bool> {
        if !self.0.exists() {
            return Ok(false);
        }
        let mut secrets = self.read()?;
        change(&mut secrets);
        self.write(&secrets)?;
        Ok(true)
    }

    /// Takes a secret out that the keychain holds now, and the file with it once nothing is left.
    fn moved_out(&self, key: &str) -> Result<()> {
        if !self.0.exists() {
            return Ok(());
        }
        let mut secrets = self.read()?;
        secrets.remove(key);
        if secrets.is_empty() {
            return Ok(std::fs::remove_file(&self.0)?);
        }
        self.write(&secrets)
    }
}

impl Secrets for Keychain {
    fn get(&self, key: &str) -> Option<String> {
        self.session
            .get(key)
            .or_else(|| keyring::Entry::new(SERVICE, key).and_then(|entry| entry.get_password()).ok())
            .or_else(|| self.file.get(key))
    }

    fn place(&self, key: &str) -> Option<Saved> {
        if self.session.get(key).is_some() {
            return Some(Saved::Session);
        }
        let held = keyring::Entry::new(SERVICE, key).and_then(|entry| entry.get_password()).is_ok();
        if held { Some(Saved::Keychain) } else { self.file.get(key).map(|_| Saved::File) }
    }

    fn set(&self, key: &str, secret: &str) -> Result<Saved> {
        if self.insecure && self.save_in_file(key, secret)? {
            self.session.delete(key)?;
            // An Older Copy in the Keychain Would Be Found First.
            let _ = keyring::Entry::new(SERVICE, key).and_then(|entry| entry.delete_credential());
            return Ok(Saved::File);
        }
        match keyring::Entry::new(SERVICE, key).and_then(|entry| entry.set_password(secret)) {
            Ok(()) => {
                self.session.delete(key)?;
                // Logging In Again Moves a Secret Out of the File, as a Keychain Is Safer.
                self.file.moved_out(key)?;
                Ok(Saved::Keychain)
            }
            Err(error) => {
                if self.save_in_file(key, secret)? {
                    self.session.delete(key)?;
                    return Ok(Saved::File);
                }
                tracing::warn!(%error, "no keychain; keeping the secret for this session");
                self.session.set(key, secret)
            }
        }
    }

    fn delete(&self, key: &str) -> Result<()> {
        self.session.delete(key)?;
        let filed = self.file.change(|secrets| drop(secrets.remove(key)))?;
        match keyring::Entry::new(SERVICE, key).and_then(|entry| entry.delete_credential()) {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) if filed => Ok(()),
            Err(error) => Err(crate::Error::Keychain(error.to_string())),
        }
    }
}

impl Secrets for Session {
    fn get(&self, key: &str) -> Option<String> {
        self.secrets.lock().ok()?.get(key).cloned()
    }

    fn set(&self, key: &str, secret: &str) -> Result<Saved> {
        if let Ok(mut secrets) = self.secrets.lock() {
            secrets.insert(key.to_owned(), secret.to_owned());
        }
        Ok(Saved::Session)
    }

    fn place(&self, key: &str) -> Option<Saved> {
        self.get(key).map(|_| Saved::Session)
    }

    fn delete(&self, key: &str) -> Result<()> {
        if let Ok(mut secrets) = self.secrets.lock() {
            secrets.remove(key);
        }
        Ok(())
    }
}

/* === Public Functions === */

/// The keychain entry that holds this device's account and device keys for `account` on the server
/// at `url`.
pub fn identity_key(url: &str, account: &str) -> String {
    format!("identity|{url}|{account}")
}

/* === Private Functions === */

/// Creates a file only this account can read.
#[cfg(not(windows))]
fn create_private(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// Creates a file only this account can read. Its access list names this account alone and takes
/// nothing from the folder, which other accounts may be able to read.
#[cfg(windows)]
fn create_private(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::{ffi::OsStrExt as _, io::FromRawHandle as _};
    use windows_sys::Win32::Foundation::{GENERIC_WRITE, INVALID_HANDLE_VALUE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::{CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL};

    let access: Vec<u16> = format!("D:P(A;;FA;;;{})", account_sid()?).encode_utf16().chain([0]).collect();
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut descriptor = std::ptr::null_mut();
    // SAFETY: Both Strings Are NUL-Terminated and Outlive the Calls. The Descriptor Is Allocated by the
    // First Call, Only Read by the Second and Freed Once With LocalFree. The Handle Is Checked and Owned
    // by the Returned File Alone.
    #[allow(unsafe_code)]
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(access.as_ptr(), SDDL_REVISION_1, &mut descriptor, std::ptr::null_mut())
            == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let handle = CreateFileW(wide.as_ptr(), GENERIC_WRITE, 0, &attributes, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, std::ptr::null_mut());
        // Read Before LocalFree Can Replace It.
        let error = std::io::Error::last_os_error();
        LocalFree(descriptor);
        if handle == INVALID_HANDLE_VALUE { Err(error) } else { Ok(std::fs::File::from_raw_handle(handle)) }
    }
}

/// The security identifier of the account this program runs as, such as `S-1-5-21-…-1001`.
#[cfg(windows)]
fn account_sid() -> std::io::Result<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    // A TOKEN_USER and the Longest Identifier, 68 Bytes, in Words So That It Is Aligned.
    let mut buffer = [0u64; 32];
    let mut token = std::ptr::null_mut();
    let mut raw: *mut u16 = std::ptr::null_mut();
    // SAFETY: The Token Handle Is Closed Once. The Buffer Is Aligned for TOKEN_USER and Its Size Is
    // Passed, and the Identifier Inside It Is Used While It Lives. The String Is Allocated by the Call,
    // Read Up to Its NUL and Then Freed With LocalFree.
    #[allow(unsafe_code)]
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut length = 0;
        let read = GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), size_of_val(&buffer) as u32, &mut length);
        let error = std::io::Error::last_os_error();
        CloseHandle(token);
        if read == 0 {
            return Err(error);
        }
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        if ConvertSidToStringSidW(user.User.Sid, &mut raw) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let length = (0..).take_while(|index| *raw.add(*index) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(raw, length));
        LocalFree(raw.cast());
        Ok(sid)
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_file_is_private_and_only_used_once_allowed() {
        let folder = tempfile::tempdir().unwrap();
        let mut keychain = Keychain::beside(&folder.path().join("config"));
        let path = keychain.file().to_owned();
        assert!(!keychain.save_in_file("server|a|b", "token").unwrap() && !path.exists(), "never made unasked");
        keychain.allowed = true;
        assert!(keychain.save_in_file("server|a|b", "token").unwrap());
        assert!(keychain.save_in_file("server|c|d", "other").unwrap());
        let file = &keychain.file;
        assert_eq!(file.get("server|a|b").as_deref(), Some("token"), "a second secret keeps the first");
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&path).unwrap().permissions()) & 0o777, 0o600);
        // One Entry, This Account's, and None From the Folder.
        #[cfg(windows)]
        {
            let listed = std::process::Command::new("icacls").arg(&path).output().unwrap();
            let listed = String::from_utf8_lossy(&listed.stdout).into_owned();
            assert!(listed.matches(":(").count() == 1 && listed.contains(":(F)"), "{listed}");
        }
        file.moved_out("server|a|b").unwrap();
        assert_eq!((file.get("server|a|b"), file.get("server|c|d").as_deref()), (None, Some("other")));
        file.moved_out("server|c|d").unwrap();
        assert!(!path.exists(), "no empty file stays behind");
        std::fs::write(&path, "not toml").unwrap();
        assert!(file.change(|_| ()).is_err(), "a damaged file is not overwritten");
    }
}
