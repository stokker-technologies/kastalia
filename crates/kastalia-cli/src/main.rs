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

/* === Private Functions === */

fn main() -> ExitCode {
    // The Graph Is Looked Up Here Too, So a Mistyped Name Is Reported in the Terminal, Which the App Has None Of.
    if let Err(code) = dispatch() {
        return code;
    }
    let Some(app) = app() else { return report("the Kastalia app is not installed beside this command") };
    let started =
        Command::new(&app).args(std::env::args_os().skip(1)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    match started {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => report(&format!("cannot start {}: {error}", app.display())),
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
