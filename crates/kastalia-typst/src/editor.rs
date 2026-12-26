/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Launch an editor directly. In particular, do not pass a project path to code.cmd.

/* === Imports === */

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{Error, Result};

/* === Enums === */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Editor {
    System,
    Zed,
    VsCode,
}

/* === Public Functions === */

/// Opens an existing directory with a single absolute path argument.
pub fn open(folder: &Path, editor: Editor) -> Result<()> {
    if !crate::directory(folder)? {
        return Err(std::io::Error::from(std::io::ErrorKind::NotFound).into());
    }
    let path = std::path::absolute(folder)?;
    let program = executable(editor).ok_or(Error::NotInstalled(editor))?;
    Command::new(program).arg(path).spawn()?;
    Ok(())
}

/* === Private Functions === */

fn executable(editor: Editor) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    #[cfg(windows)]
    let name = {
        if editor == Editor::System {
            return std::env::var_os("WINDIR").map(|root| PathBuf::from(root).join("explorer.exe"));
        }
        let (app, exe) = if editor == Editor::Zed { ("Zed", "Zed.exe") } else { ("Microsoft VS Code", "Code.exe") };
        for key in ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(root) = std::env::var_os(key) {
                let root = PathBuf::from(root);
                let folder = if key == "LOCALAPPDATA" { root.join("Programs") } else { root };
                candidates.push(folder.join(app).join(exe));
            }
        }
        exe
    };
    #[cfg(not(windows))]
    let name = {
        #[cfg(target_os = "macos")]
        {
            if editor == Editor::System {
                return Some("/usr/bin/open".into());
            }
            let bundle =
                if editor == Editor::Zed { "Zed.app/Contents/MacOS/zed" } else { "Visual Studio Code.app/Contents/MacOS/Electron" };
            candidates.push(Path::new("/Applications").join(bundle));
            if let Some(home) = std::env::var_os("HOME") {
                candidates.push(PathBuf::from(home).join("Applications").join(bundle));
            }
        }
        match editor {
            Editor::System => "xdg-open",
            Editor::Zed => "zed",
            Editor::VsCode => "code",
        }
    };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path).filter(|dir| dir.is_absolute()) {
            candidates.push(dir.join(name));
            #[cfg(windows)]
            if editor == Editor::VsCode
                && dir.ends_with("bin")
                && let Some(parent) = dir.parent()
            {
                candidates.push(parent.join(name));
            }
        }
    }
    candidates.into_iter().find(|candidate| candidate.is_file())
}
