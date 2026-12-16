/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Gives the Windows executable its icon and version information.
//
// GPUI loads the window and taskbar icon from the executable's icon resource 1, and Explorer,
// the Start menu and the installers' shortcuts show the same resource, so it is embedded here.
// Task Manager names the process by its file description. Other platforms take the icon from
// the installers: the macOS bundle's icns, and the Linux desktop entry and hicolor theme.

const ICON: &str = "../../assets/icons/icon.ico";

fn main() {
    println!("cargo::rerun-if-changed={ICON}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon(ICON)
        .set("ProductName", "Kastalia")
        .set("FileDescription", "Kastalia")
        .set("CompanyName", "Stokker Technologies")
        .set("LegalCopyright", "Copyright Stokker Technologies");
    if let Err(error) = resource.compile() {
        panic!("cannot embed the Windows icon from {ICON}: {error}");
    }
}
