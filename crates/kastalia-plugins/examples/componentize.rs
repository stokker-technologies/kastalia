/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Stamp a compiled guest with the same Harmos revision as the host.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let input = args.next().ok_or("missing core Wasm path")?;
    let output = args.next().ok_or("missing component path")?;
    let bytes = harmos_packaging::componentize(&std::fs::read(input)?)?;
    std::fs::write(output, bytes)?;
    Ok(())
}

/* === Tests === */
