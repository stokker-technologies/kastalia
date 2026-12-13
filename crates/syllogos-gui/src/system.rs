/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The operating system's file opener and Downloads folder.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};

// Third Party Imports

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/// What opening a file with the system's default app did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opening {
    /// The default app took the file.
    Done,
    /// No app is registered for the file's type.
    NoApp,
    /// The system refused for another reason.
    Failed,
}

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Opens `path` with the default app for its type, and says whether one took it.
#[cfg(windows)]
pub fn open(path: &Path) -> Opening {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{SE_ERR_NOASSOC, ShellExecuteW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |text: &std::ffi::OsStr| text.encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    let (verb, file) = (wide("open".as_ref()), wide(path.as_os_str()));
    // SAFETY: Both Strings Are NUL-Terminated UTF-16 That Outlive the Call, and Null Means No Window,
    // Parameters or Working Folder, as ShellExecuteW Documents.
    #[allow(unsafe_code)]
    let result =
        unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
    // ShellExecuteW Returns a Value Above 32 on Success and an Error Code Otherwise.
    match result as usize {
        code if code > 32 => Opening::Done,
        code if code == SE_ERR_NOASSOC as usize => Opening::NoApp,
        _ => Opening::Failed,
    }
}

/// Opens `path` with the default app for its type, and says whether one took it.
#[cfg(not(windows))]
pub fn open(path: &Path) -> Opening {
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    match std::process::Command::new(opener).arg(path).status() {
        Ok(status) if status.success() => Opening::Done,
        Ok(_) => Opening::NoApp,
        Err(_) => Opening::Failed,
    }
}

/// The user's Downloads folder.
#[cfg(windows)]
pub fn downloads() -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath};
    let mut raw: *mut u16 = std::ptr::null_mut();
    // SAFETY: The Folder Id Is a Static GUID and `raw` Receives a Shell-Allocated, NUL-Terminated
    // String, Read Up to Its NUL and Then Freed With CoTaskMemFree, as the Function Documents.
    #[allow(unsafe_code)]
    let found = unsafe {
        let result = SHGetKnownFolderPath(&FOLDERID_Downloads, 0, std::ptr::null_mut(), &mut raw);
        let path = (result >= 0 && !raw.is_null()).then(|| {
            let length = (0..).take_while(|index| *raw.add(*index) != 0).count();
            PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(raw, length)))
        });
        CoTaskMemFree(raw.cast());
        path
    };
    found.unwrap_or_else(|| home().join("Downloads"))
}

/// The user's Downloads folder.
#[cfg(not(windows))]
pub fn downloads() -> PathBuf {
    std::env::var_os("XDG_DOWNLOAD_DIR").map(PathBuf::from).unwrap_or_else(|| home().join("Downloads"))
}

/* === Private Functions === */

fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/* === Tests === */
