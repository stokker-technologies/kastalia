/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The update helper's entry point; see the library for what it does. It runs with no window and logs
// to `helper.log` beside the staged update.

// No Console Window Opens for It on Windows.
#![windows_subsystem = "windows"]

/* === Imports === */

// Standard Library Imports
use std::fs::OpenOptions;
use std::process::ExitCode;

// Third Party Imports

// Local Imports
use kastalia_update_helper::Plan;

/* === Private Functions === */

fn main() -> ExitCode {
    let plan = match Plan::parse(std::env::args_os().skip(1)) {
        Ok(plan) => plan,
        Err(error) => {
            eprintln!("{}: {error}", kastalia_update_helper::NAME);
            return ExitCode::from(2);
        }
    };
    let mut log: Box<dyn std::io::Write> = match OpenOptions::new().create(true).append(true).open(plan.state.join("helper.log")) {
        Ok(file) => Box::new(file),
        Err(_) => Box::new(std::io::stderr()),
    };
    match plan.run(&mut log) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
