/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Regenerates the checked-in protobuf bindings; `--check` fails when they drift from the proto files.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

// Third Party Imports

// Local Imports

/* === Constants === */

const FILES: [&str; 3] = ["syllogos/model/v1/change.proto", "syllogos/model/v1/op.proto", "syllogos/model/v1/property.proto"];
const OUTPUT: &str = "syllogos.model.v1.rs";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn main() -> Result<(), Box<dyn Error>> {
    let check = std::env::args().any(|argument| argument == "--check");
    let crate_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let proto = crate_root.join("../../proto");
    let destination = crate_root.join("src/model/v1.rs");

    let output = tempfile::tempdir()?;
    let mut config = prost_build::Config::new();
    config.protoc_executable(protoc_bin_vendored::protoc_bin_path()?);
    config.out_dir(output.path());
    let files: Vec<PathBuf> = FILES.iter().map(|file| proto.join(file)).collect();
    config.compile_protos(&files, &[proto])?;
    let generated = fs::read_to_string(output.path().join(OUTPUT))?;

    if check {
        let current = fs::read_to_string(&destination).unwrap_or_default();
        if current != generated {
            return Err(format!("{} is out of date; run `mise run generate`", destination.display()).into());
        }
        return Ok(());
    }
    fs::create_dir_all(destination.parent().expect("generated directory"))?;
    fs::write(&destination, generated)?;
    Ok(())
}

/* === Tests === */
