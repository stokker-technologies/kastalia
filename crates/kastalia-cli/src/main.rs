/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The command line without the app, installed on Windows as `bin\kastalia.exe`. It runs every command
// itself and starts the app to open a graph.

/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};

// Local Imports
use kastalia_cli::{dispatch, executable, report};

/* === Constants === */

/// The system allocator, counting what a Typst worker holds so a snippet cannot exhaust memory.
#[global_allocator]
static ALLOCATOR: kastalia_math::snippet::Limited = kastalia_math::snippet::Limited;

/* === Private Functions === */

fn main() -> ExitCode {
    if let Some(code) = kastalia_cli::worker() {
        return code;
    }
    // The Graph Is Looked Up Here Too, So a Mistyped Name Is Reported in the Terminal, Which the App Has None Of.
    if let Err(code) = dispatch() {
        return code;
    }
    let Some(app) = app() else { return report("the Kastalia app is not installed beside this command") };
    #[cfg(windows)]
    keep_streams();
    let started =
        Command::new(&app).args(std::env::args_os().skip(1)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    match started {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => report(&format!("cannot start {}: {error}", app.display())),
    }
}

/// Keeps this program's standard streams out of the app. Windows hands every inheritable handle to a new
/// process, even one given null streams, so a script reading this output would wait until the app closes.
#[cfg(windows)]
fn keep_streams() {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    for handle in [std::io::stdin().as_raw_handle(), std::io::stdout().as_raw_handle(), std::io::stderr().as_raw_handle()] {
        #[allow(unsafe_code)]
        // SAFETY: The call only clears a flag on this process's own handle, and fails on a missing one.
        unsafe {
            SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
        }
    }
}

/// The app's executable: in the folder above when this is installed in `bin`, else beside this one.
fn app() -> Option<PathBuf> {
    let exe = executable().ok()?;
    let folder = exe.parent()?;
    let folder = if folder.ends_with("bin") { folder.parent()? } else { folder };
    let app = folder.join(format!("kastalia{}", std::env::consts::EXE_SUFFIX));
    (app.is_file() && app != exe).then_some(app)
}
