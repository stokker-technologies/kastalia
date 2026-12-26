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
//
// `mise run package --organization <folder>` builds for another organization pack: it sets
// `KASTALIA_ICON` to the icon it made from the pack's artwork, `KASTALIA_PRODUCT_NAME` to the pack's
// label and `KASTALIA_COMPANY` to its organization.

const ICON: &str = "../../assets/icons/icon.ico";

fn main() {
    for variable in ["KASTALIA_ICON", "KASTALIA_PRODUCT_NAME", "KASTALIA_COMPANY"] {
        println!("cargo::rerun-if-env-changed={variable}");
    }
    let icon = std::env::var("KASTALIA_ICON").ok().filter(|icon| !icon.is_empty()).unwrap_or_else(|| ICON.to_owned());
    println!("cargo::rerun-if-changed={icon}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let product = std::env::var("KASTALIA_PRODUCT_NAME").ok().filter(|name| !name.is_empty()).unwrap_or_else(|| "Kastalia".to_owned());
    let company =
        std::env::var("KASTALIA_COMPANY").ok().filter(|name| !name.is_empty()).unwrap_or_else(|| "Stokker Technologies".to_owned());
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon(&icon)
        .set("ProductName", &product)
        .set("FileDescription", &product)
        .set("CompanyName", &company)
        .set("LegalCopyright", &format!("Copyright {company}"));
    if let Err(error) = resource.compile() {
        panic!("cannot embed the Windows icon from {icon}: {error}");
    }
}
