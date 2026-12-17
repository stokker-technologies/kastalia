/* ***
 *
 * kastalia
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

const FILES: [&str; 3] = ["kastalia/model/v1/change.proto", "kastalia/model/v1/op.proto", "kastalia/model/v1/property.proto"];
const OUTPUT: &str = "kastalia.model.v1.rs";
const GRAPH: &str = "kastalia/graph/v1/graph.proto";
const GRAPH_OUTPUT: &str = "kastalia.graph.v1.rs";
const SYNC: &str = "kastalia/sync/v1/sync.proto";
const SYNC_OUTPUT: &str = "kastalia.sync.v1.rs";
const SERVER: &str = "kastalia/server/v1/server.proto";
const SERVER_OUTPUT: &str = "kastalia.server.v1.rs";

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
    let protoc = protoc_bin_vendored::protoc_bin_path()?;
    let output = tempfile::tempdir()?;

    let mut config = prost_build::Config::new();
    config.protoc_executable(&protoc);
    config.out_dir(output.path());
    let files: Vec<PathBuf> = FILES.iter().map(|file| proto.join(file)).collect();
    config.compile_protos(&files, std::slice::from_ref(&proto))?;

    // The Graph Service Refers to the Model Messages Rather Than Generating Them Again.
    let services = tempfile::tempdir()?;
    let mut config = prost_build::Config::new();
    config.protoc_executable(&protoc);
    tonic_prost_build::configure()
        .build_transport(false)
        .out_dir(services.path())
        .extern_path(".kastalia.model.v1", "crate::model::v1")
        .compile_with_config(config, &[proto.join(GRAPH), proto.join(SYNC), proto.join(SERVER)], std::slice::from_ref(&proto))?;

    let mut stale = Vec::new();
    for (folder, generated, destination) in [
        (output.path(), OUTPUT, "src/model/v1.rs"),
        (services.path(), GRAPH_OUTPUT, "src/graph/v1.rs"),
        (services.path(), SYNC_OUTPUT, "src/sync/v1.rs"),
        (services.path(), SERVER_OUTPUT, "src/server/v1.rs"),
    ] {
        let generated = fs::read_to_string(folder.join(generated))?;
        let destination = crate_root.join(destination);
        if check {
            if fs::read_to_string(&destination).unwrap_or_default() != generated {
                stale.push(destination.display().to_string());
            }
            continue;
        }
        fs::create_dir_all(destination.parent().expect("generated directory"))?;
        fs::write(&destination, generated)?;
    }
    if !stale.is_empty() {
        return Err(format!("{} out of date; run `mise run generate`", stale.join(", ")).into());
    }
    Ok(())
}

/* === Tests === */
