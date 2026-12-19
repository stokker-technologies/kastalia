/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Compiles the time stretcher's C wrapper with the vendored headers.

fn main() {
    println!("cargo:rerun-if-changed=src/stretch.cpp");
    println!("cargo:rerun-if-changed=vendor");
    cc::Build::new()
        .cpp(true)
        .std("c++14")
        .include("vendor")
        .define("_USE_MATH_DEFINES", None)
        .define("NOMINMAX", None)
        // Debug Builds Would Stretch Slower Than Real Time Otherwise
        .opt_level(2)
        .warnings(false)
        .file("src/stretch.cpp")
        .compile("kastalia_stretch");
}
