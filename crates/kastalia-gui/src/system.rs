/* ***
 *
 * kastalia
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

/// Keeps a program the app starts from opening a console window.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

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

/// Opens `path` with the default app for its type, and says whether one took it. This blocks, and on
/// Windows dispatches window messages meanwhile, so call it only off the main thread.
#[cfg(windows)]
pub fn open(path: &Path) -> Opening {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize};
    use windows_sys::Win32::UI::Shell::{SE_ERR_NOASSOC, ShellExecuteW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    // Asked to Open a Type With No App, Windows Shows Its App Picker and Reports Success, So the
    // Association Is Checked First. Folders Have None and Open in Explorer.
    if !path.is_dir() && !has_app(path) {
        return Opening::NoApp;
    }
    let wide = |text: &std::ffi::OsStr| text.encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    let (verb, file) = (wide("open".as_ref()), wide(path.as_os_str()));
    // SAFETY: Both Strings Are NUL-Terminated UTF-16 That Outlive the Call, and Null Means No Window,
    // Parameters or Working Folder, as ShellExecuteW Documents. Some Shell Handlers Need COM on the
    // Calling Thread, and Only an Initialization That Succeeded Is Undone.
    #[allow(unsafe_code)]
    let result = unsafe {
        let com = CoInitializeEx(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32);
        let result = ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
        if com >= 0 {
            CoUninitialize();
        }
        result
    };
    // ShellExecuteW Returns a Value Above 32 on Success and an Error Code Otherwise.
    match result as usize {
        code if code > 32 => Opening::Done,
        code if code == SE_ERR_NOASSOC as usize => Opening::NoApp,
        _ => Opening::Failed,
    }
}

/// Opens `path` with the default app for its type, and says whether one took it. This blocks, and on
/// Windows dispatches window messages meanwhile, so call it only off the main thread.
#[cfg(not(windows))]
pub fn open(path: &Path) -> Opening {
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    match std::process::Command::new(opener).arg(path).status() {
        Ok(status) if status.success() => Opening::Done,
        Ok(_) => Opening::NoApp,
        Err(_) => Opening::Failed,
    }
}

/// Sends `text` to the default printer without writing it to a file. This blocks, so call it only
/// off the main thread.
pub fn print(text: &str) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let failed = |_| "This computer has no printer to use.".to_owned();
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt as _;
        let mut command = Command::new("powershell");
        command.args(["-NoProfile", "-NonInteractive", "-Command", "$ErrorActionPreference = 'Stop'; $input | Out-Printer"]);
        command.creation_flags(CREATE_NO_WINDOW);
        command
    };
    #[cfg(not(windows))]
    let mut command = Command::new("lp");
    let mut printing = command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(failed)?;
    if let Some(mut input) = printing.stdin.take() {
        std::io::Write::write_all(&mut input, text.as_bytes()).map_err(failed)?;
    }
    match printing.wait().map_err(failed)?.success() {
        true => Ok(()),
        false => Err("The printer did not take the page.".to_owned()),
    }
}

/// The user's Downloads folder.
#[cfg(windows)]
pub fn downloads() -> PathBuf {
    kastalia_registry::known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_Downloads).unwrap_or_else(|| home().join("Downloads"))
}

/// The user's Downloads folder.
#[cfg(not(windows))]
pub fn downloads() -> PathBuf {
    std::env::var_os("XDG_DOWNLOAD_DIR").map(PathBuf::from).unwrap_or_else(|| home().join("Downloads"))
}

/* === Private Functions === */

/// Whether an app is registered to open files with `path`'s extension. The app's name is asked for,
/// not its command, because Store apps such as Photos have no command.
#[cfg(windows)]
fn has_app(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{ASSOCF_INIT_IGNOREUNKNOWN, ASSOCSTR_FRIENDLYAPPNAME, AssocQueryStringW};
    let Some(extension) = path.extension() else { return false };
    let dotted: Vec<u16> = std::ffi::OsStr::new(".").encode_wide().chain(extension.encode_wide()).chain(Some(0)).collect();
    let mut length = 0_u32;
    // SAFETY: The Extension Is NUL-Terminated UTF-16 That Outlives the Call; a Null Output Buffer With a
    // Length Pointer Asks Only for the App Name's Length, as AssocQueryStringW Documents.
    #[allow(unsafe_code)]
    let result = unsafe {
        AssocQueryStringW(
            ASSOCF_INIT_IGNOREUNKNOWN,
            ASSOCSTR_FRIENDLYAPPNAME,
            dotted.as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
            &mut length,
        )
    };
    result >= 0 && length > 1
}

fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[::core::prelude::v1::test]
    fn types_without_an_app_are_told_apart() {
        // Which Types Have an App Depends on the Machine (CI Runners Have Few), So Only Types No
        // Machine Can Open Are Checked.
        assert!(!super::has_app(std::path::Path::new("data.kastalia-no-such-type")));
        assert!(!super::has_app(std::path::Path::new("README")), "a name with no extension has no app");
    }
}
