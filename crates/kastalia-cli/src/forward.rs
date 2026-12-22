/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The programs from before `kastalia mcp` and `kastalia serve`. Agents' settings and scripts may still
// start them, so each passes its arguments on to the command that replaced it.

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

// Local Imports
use crate::{executable, report};

/* === Public Functions === */

/// Runs `kastalia <command>` with this process's arguments, input and output, and returns its exit code.
pub fn forward(command: &str) -> ExitCode {
    let exe = match executable() {
        Ok(exe) => exe,
        Err(error) => return report(&format!("cannot find this program: {error}")),
    };
    let Some(program) = exe.parent().and_then(program) else {
        return report(&format!("the kastalia program is missing beside {}", exe.display()));
    };
    eprintln!("kastalia-{command} is now `kastalia {command}`; this name will go away in a later release");
    let mut forwarded = Command::new(&program);
    forwarded.arg(command).args(std::env::args_os().skip(1));
    // On Unix the Command Takes This Process Over, So Signals and Its Exit Code Need No Relaying.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        let error = forwarded.exec();
        report(&format!("cannot start {}: {error}", program.display()))
    }
    #[cfg(not(unix))]
    match forwarded.status() {
        Ok(status) => ExitCode::from(status.code().and_then(|code| u8::try_from(code).ok()).unwrap_or(1)),
        Err(error) => report(&format!("cannot start {}: {error}", program.display())),
    }
}

/* === Private Functions === */

/// The command line installed in `folder`: `bin\kastalia.exe` on Windows, a build's `kastalia-cli`,
/// or the app itself.
fn program(folder: &Path) -> Option<PathBuf> {
    let suffix = std::env::consts::EXE_SUFFIX;
    let names = [format!("bin/kastalia{suffix}"), format!("kastalia-cli{suffix}"), format!("kastalia{suffix}")];
    names.iter().map(|name| folder.join(name)).find(|path| path.is_file())
}
