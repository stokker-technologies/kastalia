/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// `kastalia path`, on Windows only: puts the folder of `bin\kastalia.exe` on the person's `PATH` or takes
// it off. The setup runs it too, because NSIS strings cannot hold a long `PATH`.

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};

// Third Party Imports
use clap::{Args, Subcommand};
use windows_registry::{CURRENT_USER, Key, Type, Value};

// Local Imports
use crate::executable;

/* === Constants === */

const NAME: &str = "Path";

/// `ERROR_FILE_NOT_FOUND` as an `HRESULT`: the person has no `PATH` of their own yet.
const MISSING: i32 = 0x8007_0002_u32.cast_signed();

/* === Structs === */

#[derive(Args, Debug)]
pub struct Arguments {
    #[command(subcommand)]
    action: Action,
}

#[derive(Args, Debug)]
struct Folder {
    /// The folder, instead of this program's
    #[arg(hide = true)]
    folder: Option<PathBuf>,
}

/* === Enums === */

#[derive(Debug, Subcommand)]
enum Action {
    /// Make `kastalia` work in every new terminal
    Add(Folder),

    /// Undo `add`
    Remove(Folder),
}

/* === Public Functions === */

pub fn run(arguments: Arguments) -> Result<(), String> {
    let (folder, add) = match arguments.action {
        Action::Add(folder) => (folder.folder, true),
        Action::Remove(folder) => (folder.folder, false),
    };
    let folder = match folder {
        Some(folder) => folder,
        None => executable().ok().and_then(|exe| exe.parent().map(Path::to_owned)).ok_or("cannot find this program's folder")?,
    };
    let folder = folder.to_str().ok_or("the folder's name is not valid Unicode")?;
    let key = CURRENT_USER.create("Environment").map_err(|error| error.to_string())?;
    let changed = apply(&key, folder, add).map_err(|error| format!("cannot change the PATH: {error}"))?;
    if changed {
        announce();
    }
    println!(
        "{folder} is {}{}",
        if add { "on the PATH" } else { "not on the PATH" },
        if changed { "; terminals opened from now on see it" } else { " already" }
    );
    Ok(())
}

/* === Private Functions === */

/// Adds `folder` to the `PATH` in `key` or removes it, keeping the value's type so variables such as
/// `%USERPROFILE%` in it still expand. Returns whether anything changed.
fn apply(key: &Key, folder: &str, add: bool) -> windows_registry::Result<bool> {
    let (path, kind) = match key.get_value(NAME) {
        Ok(value) => {
            let kind = value.ty();
            (String::try_from(value)?, kind)
        }
        Err(error) if error.code().0 == MISSING => (String::new(), Type::ExpandString),
        Err(error) => return Err(error),
    };
    let Some(edited) = edit(&path, folder, add) else { return Ok(false) };
    let mut value = Value::from(edited.as_str());
    value.set_ty(kind);
    key.set_value(NAME, &value)?;
    Ok(true)
}

/// `path` with `folder` at its end, or without it, or `None` when it is so already. Every other entry
/// stays as it was written.
fn edit(path: &str, folder: &str, add: bool) -> Option<String> {
    let plain = |entry: &str| entry.trim().trim_matches('"').trim_end_matches(['\\', '/']).to_lowercase();
    let wanted = plain(folder);
    let present = path.split(';').any(|entry| plain(entry) == wanted);
    match (add, present) {
        (true, true) | (false, false) => None,
        (true, false) if path.is_empty() || path.ends_with(';') => Some(format!("{path}{folder}")),
        (true, false) => Some(format!("{path};{folder}")),
        (false, true) => Some(path.split(';').filter(|entry| plain(entry) != wanted).collect::<Vec<_>>().join(";")),
    }
}

/// Tells Explorer the environment changed, so terminals it starts from now on have the new `PATH`.
fn announce() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE};
    let name: Vec<u16> = "Environment\0".encode_utf16().collect();
    #[allow(unsafe_code)]
    // SAFETY: `name` is a NUL-terminated UTF-16 string that outlives the call, which waits for the answers.
    unsafe {
        SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, 0, name.as_ptr() as isize, SMTO_ABORTIFHUNG, 2000, std::ptr::null_mut());
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    const BIN: &str = r"C:\Users\a\AppData\Local\Kastalia\bin";

    #[test]
    fn a_folder_is_added_once_and_removed_alone() {
        let before = r"%USERPROFILE%\bin;C:\tools\";
        let after = edit(before, BIN, true).unwrap();
        assert_eq!(after, format!("{before};{BIN}"));
        assert_eq!(edit(&after, &format!(r"{}\", BIN.to_uppercase()), true), None);
        assert_eq!(edit(&after, BIN, false).unwrap(), before);
        assert_eq!(edit(before, BIN, false), None);
        assert_eq!(edit("", BIN, true).unwrap(), BIN);
    }

    #[test]
    fn the_registry_value_keeps_its_type() {
        let name = format!(r"Software\Kastalia Test {}", std::process::id());
        let key = CURRENT_USER.create(&name).unwrap();
        assert!(apply(&key, BIN, true).unwrap(), "no PATH yet");
        assert_eq!((key.get_string(NAME).unwrap().as_str(), key.get_type(NAME).unwrap()), (BIN, Type::ExpandString));
        key.set_string(NAME, r"C:\tools").unwrap();
        assert!(apply(&key, BIN, true).unwrap() && !apply(&key, BIN, true).unwrap());
        assert!(apply(&key, BIN, false).unwrap());
        assert_eq!((key.get_string(NAME).unwrap().as_str(), key.get_type(NAME).unwrap()), (r"C:\tools", Type::String));
        CURRENT_USER.remove_tree(&name).unwrap();
    }
}
