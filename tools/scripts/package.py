# ***
#
# kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Builds the release application and its installers for one platform.

Windows gets an NSIS setup and an MSI, macOS a DMG (universal by default), Linux a deb, an rpm
and an AppImage; every platform also gets a portable archive. All of them carry the license,
the notice, the font licenses and the generated third-party notices, the organization pack as
organization/, and the built-in pages from assets/welcome and assets/whats-new as welcome/ and
whats-new/ beside the app. Outputs land in target/package as <name>-<version>-<os>-<arch>.<ext>.
The Python package with the command line inside, a wheel, lands beside them.

The organization pack is assets/organization unless --organization names another. Another pack
brands the build: its label names the app, the installers and the Windows executable, its
organization is the publisher, its artwork becomes every app icon and its installer images
decorate the Windows setup. A pack that names no `[updates] feed` ships with `feed = "none"`, no
update feed at all, so the project's releases never replace the organization's build.

macOS builds are signed, notarized and stapled when the environment holds every APPLE_* credential
(CONTRIBUTING.md, Releases); a part of them, or anything Apple refuses, stops the build.
"""

# === Imports === #

# Standard Library Imports
import argparse
import base64
import binascii
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import urllib.request
import uuid
import zipfile
from pathlib import Path

# Third Party Imports

# Local Imports

# Type Checking Imports


# === Public Exports === #

# === Constants === #

CRATE = "kastalia-gui"
CRATE_DIR = Path("crates") / CRATE
# Programs shipped beside the app, by crate and binary: the old names of `kastalia serve` and
# `kastalia mcp`, which pass their arguments on so agents set up before keep working.
TOOLS = [("kastalia-cli", "kastalia-serve"), ("kastalia-cli", "kastalia-mcp")]
# The command line Windows installs as bin/kastalia.exe, because the app's own executable has no
# console there. Elsewhere the app is the command line too.
CONSOLE = "kastalia-cli"
CONSOLE_PATH = "bin/kastalia.exe"
# The platform a Python package with the command line inside is for. Linux builds need the glibc of
# Ubuntu 22.04, on which releases are built. macOS gets one per processor, because PyPI takes files of
# up to 100 MB and a package for both is larger.
WHEEL_PLATFORMS = {
    "x86_64-unknown-linux-gnu": "manylinux_2_35_x86_64",
    "aarch64-unknown-linux-gnu": "manylinux_2_35_aarch64",
    "x86_64-pc-windows-msvc": "win_amd64",
    "aarch64-apple-darwin": "macosx_11_0_arm64",
    "x86_64-apple-darwin": "macosx_11_0_x86_64",
}
# The Windows setup's sections that put `bin` on the person's PATH and take it off. The first runs
# before the files are installed, so it brings its own copy, which NSIS stores only once.
NSIS_PATH = r"""
Section CommandLine
  InitPluginsDir
  File "/oname=$PLUGINSDIR\kastalia.exe" "@CONSOLE@"
  nsExec::Exec '"$PLUGINSDIR\kastalia.exe" path add "$INSTDIR\bin"'
  Pop $0
SectionEnd

Section "un.CommandLine"
  nsExec::Exec '"$INSTDIR\bin\kastalia.exe" path remove "$INSTDIR\bin"'
  Pop $0
SectionEnd
"""
# The same for the MSI, which installs for everyone and so changes the machine's PATH.
WIX_PATH = """<?xml version="1.0" encoding="utf-8"?>
<Wix xmlns="http://schemas.microsoft.com/wix/2006/wi">
  <Fragment>
    <DirectoryRef Id="INSTALLDIR">
      <Component Id="CommandLinePath" Guid="@GUID@" Win64="yes">
        <RegistryValue Root="HKLM" Key="Software\\Kastalia\\@GUID@" Name="CommandLine" Type="integer" Value="1" KeyPath="yes" />
        <Environment Id="CommandLinePath" Name="PATH" Value="[INSTALLDIR]bin" Action="set" Part="last" Permanent="no" System="yes" />
      </Component>
    </DirectoryRef>
  </Fragment>
</Wix>
"""
# Programs only Windows ships beside the app: the helper that swaps a staged update into the install
# folder once the app has exited (docs/updates.md).
WINDOWS_TOOLS = [("kastalia-update-helper", "kastalia-update-helper")]
PACKAGE = Path("target/package")
NOTICES = PACKAGE / "notices"
# The default organization pack, which every package installs beside the app as `organization/`
# unless --organization names another.
ORGANIZATION = Path("assets/organization")
# Where the pack is checked and copied before packaging, and the icons and desktop entry another
# pack's branding needs are made; kept out of target/package, which is cleared after the build.
BRANDING = Path("target/organization")
STAGED = BRANDING / "pack"
# The pack's installed folder name, which the app looks for beside itself.
PACK_FOLDER = "organization"
# Where deb, rpm and AppImage installs keep the pack and the built-in pages.
LINUX_LIB = "/usr/lib/kastalia"
# The What's New pages the app shows after an update, installed beside the app as `whats-new/`.
WHATS_NEW = Path("assets/whats-new")
# The Welcome to Kastalia tour, installed beside the app as `welcome/`.
WELCOME = Path("assets/welcome")
WORK = PACKAGE / "work"
UNIVERSAL = "universal-apple-darwin"
MAC_TARGETS = ["aarch64-apple-darwin", "x86_64-apple-darwin"]
# Installer formats per operating system; rpm comes from cargo-generate-rpm, the rest from cargo-packager.
FORMATS = {"windows": ["nsis", "wix"], "macos": ["app", "dmg"], "linux": ["deb", "appimage", "rpm"]}
# The file ending each format leaves in the work directory and keeps in its release name; the app
# bundle has none of its own, because the portable archive carries it.
ENDINGS = {"nsis": "-setup.exe", "wix": ".msi", "dmg": ".dmg", "deb": ".deb", "appimage": ".AppImage", "rpm": ".rpm", "app": None}
# The AppImage entry point cargo-packager copies into the AppDir.
APPRUN_URL = "https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-{arch}"
# The certificate as a base64 .p12, its password and name, and the App Store Connect team key that
# notarizes: its id, its issuer and the .p8 file in base64.
APPLE_CREDENTIALS = [
    "APPLE_CERTIFICATE", "APPLE_CERTIFICATE_PASSWORD", "APPLE_SIGNING_IDENTITY",
    "APPLE_API_KEY", "APPLE_API_ISSUER", "APPLE_API_PRIVATE_KEY",
]
# Paths in the packager metadata that are relative to the crate.
PATH_KEYS = ["license-file", "icons"]


# === Types === #

# === Classes === #

class Pack:
    """An organization pack, checked before anything is built with it."""

    def __init__(self, root: Path, manifest: dict, branded: bool) -> None:
        self.root = root
        self.manifest = manifest
        self.branded = branded

    @classmethod
    def read(cls, root: Path, branded: bool) -> "Pack":
        """Read and check the pack in `root`: a manifest with a label, files that stay inside the pack
        and are no links, and the artwork and installer images it declares."""
        path = root / "organization.toml"
        if not path.is_file():
            raise SystemExit(f"error: {root} has no organization.toml")
        try:
            manifest = tomllib.loads(path.read_text(encoding="utf-8"))
        except (tomllib.TOMLDecodeError, UnicodeDecodeError) as error:
            raise SystemExit(f"error: {path}: {error}") from error
        for found in root.rglob("*"):
            if found.is_symlink():
                raise SystemExit(f"error: the organization pack may not contain links: {found}")
        pack = cls(root, manifest, branded)
        if not pack.label.strip():
            raise SystemExit(f"error: {path} needs an [app] label")
        artwork = pack.artwork
        if branded and artwork is None:
            raise SystemExit(f"error: {path} needs [app.artwork] application, the 1024 px PNG app icon")
        if artwork is not None and pack.file(artwork).read_bytes()[:8] != b"\x89PNG\r\n\x1a\n":
            raise SystemExit(f"error: {artwork} must be a PNG")
        for key, image in pack.installer_images().items():
            if pack.file(image).read_bytes()[:2] != b"BM":
                raise SystemExit(f"error: installer.{key} must be a BMP image: {image}")
        return pack

    @property
    def app(self) -> dict:
        return self.manifest.get("app", {})

    @property
    def label(self) -> str:
        return str(self.app.get("label", ""))

    @property
    def organization(self) -> str | None:
        name = str(self.app.get("organization", {}).get("name", "")).strip()
        return name or None

    @property
    def artwork(self) -> str | None:
        return self.app.get("artwork", {}).get("application")

    def installer_images(self) -> dict[str, str]:
        """The Windows setup's images the pack declares, by cargo-packager's NSIS key."""
        installer = self.manifest.get("installer", {})
        keys = {"header_image": "headerImage", "sidebar_image": "sidebarImage"}
        return {keys[key]: value for key, value in installer.items() if key in keys}

    def file(self, relative: str) -> Path:
        """A pack file, refused when it is missing or lies outside the pack."""
        parts = Path(relative).parts
        if not relative or Path(relative).is_absolute() or ":" in relative or any(part in ("..", ".") for part in parts):
            raise SystemExit(f"error: not a path inside the organization pack: {relative}")
        path = (self.root / relative).resolve()
        if not path.is_relative_to(self.root) or not path.is_file():
            raise SystemExit(f"error: the organization pack has no file {relative}")
        return path

    def stage(self) -> None:
        """Copy the pack to where the installers take it from. A branded pack that names no update
        feed gets `feed = "none"`."""
        shutil.rmtree(BRANDING, ignore_errors=True)
        shutil.copytree(self.root, STAGED)
        updates = self.manifest.get("updates", {})
        if self.branded and not updates.get("feed"):
            manifest = STAGED / "organization.toml"
            text = manifest.read_text(encoding="utf-8").rstrip("\n")
            note = "# Added by `mise run package`: this build has no update feed, so the project's releases never replace it."
            if "updates" in self.manifest:
                # Inside the Existing Table: TOML Allows a Table Only Once.
                text = text.replace("[updates]", f'[updates]\n{note}\nfeed = "none"', 1)
                manifest.write_text(text + "\n", encoding="utf-8")
            else:
                manifest.write_text(f'{text}\n\n{note}\n[updates]\nfeed = "none"\n', encoding="utf-8")
        if self.branded:
            icons = BRANDING / "icons"
            run(["uv", "run", "--script", "tools/scripts/icons.py", "--source", str(self.file(self.artwork)), "--output", str(icons)])
            desktop = Path("assets/linux/kastalia.desktop").read_text(encoding="utf-8")
            lines = [f"Name={self.label}" if line.startswith("Name=") else line for line in desktop.splitlines()]
            (BRANDING / "kastalia.desktop").write_text("\n".join(lines) + "\n", encoding="utf-8")

    def icon(self, name: str) -> Path:
        """One of the operating system's app icons, made from the pack's artwork when it brands."""
        return ((BRANDING / "icons") if self.branded else Path("assets/icons")).resolve() / name

    def desktop_entry(self) -> Path:
        return (BRANDING / "kastalia.desktop" if self.branded else Path("assets/linux/kastalia.desktop")).resolve()

    def build_environment(self) -> dict[str, str]:
        """What `build.rs` reads to give the Windows executable the pack's icon and names."""
        if not self.branded:
            return {}
        environment = {"KASTALIA_ICON": str(self.icon("icon.ico")), "KASTALIA_PRODUCT_NAME": self.label}
        if self.organization:
            environment["KASTALIA_COMPANY"] = self.organization
        return environment


# === Public Functions === #

def main() -> int:
    """Build, stage the notices, package and rename the outputs."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--target", default=default_target(), help="Rust target triple, or universal-apple-darwin")
    parser.add_argument("--skip-build", action="store_true", help="Package binaries an earlier --build-only run left")
    parser.add_argument("--build-only", action="store_true", help="Stop after the build, for example to sign the binary")
    parser.add_argument("--formats", help="Comma-separated installer formats; the platform's set by default")
    parser.add_argument("--organization", type=Path, help="Organization pack folder to brand the build with")
    args = parser.parse_args()

    source = (args.organization or ORGANIZATION).resolve()
    pack = Pack.read(source, branded=source != ORGANIZATION.resolve())
    pack.stage()

    metadata = cargo_metadata()
    crate = next(p for p in metadata["packages"] if p["name"] == CRATE)
    binary = next(t["name"] for t in crate["targets"] if "bin" in t["kind"])
    version = crate["version"]
    system = os_name(args.target)
    credentials = apple_credentials() if system == "macos" else {}
    release = Path(metadata["target_directory"]) / args.target / "release"

    if not args.skip_build:
        build(args.target, release, binary, pack)
    if args.build_only:
        return 0

    shutil.rmtree(PACKAGE, ignore_errors=True)
    stage_notices()
    formats = args.formats.split(",") if args.formats else FORMATS[system]
    unknown = sorted(set(formats) - set(ENDINGS))
    if unknown:
        raise SystemExit(f"error: unknown installer formats: {', '.join(unknown)}")
    config = packager_config(crate, binary, version, args.target, release, pack, credentials.get("APPLE_SIGNING_IDENTITY"))
    packager_formats = [f for f in formats if f != "rpm"]
    if "appimage" in packager_formats:
        prepare_apprun(arch_name(args.target))
    if packager_formats:
        package = ["cargo", "packager", "--config", str(config.resolve()), "--formats", ",".join(packager_formats)]
        if credentials:
            # Signing the main program seals the bundle around it, which codesign refuses while a program
            # beside it has no signature. cargo-packager may sign it first, and then replaces these.
            run(["codesign", "--force", "--sign", "-", *(str(release / name) for name in tools(system))])
            package_signed(package, credentials)
        else:
            run(package)
    if "rpm" in formats:
        overwrite = rpm_overwrite(crate, pack)
        run(["cargo", "generate-rpm", "-p", str(CRATE_DIR), "--target", args.target, "-o", str(WORK), "--metadata-overwrite", str(overwrite)])

    stem = f"{binary}-{version}-{system}-{arch_name(args.target)}"
    collect(WORK, stem, formats)
    portable(release, binary, stem, system)
    # The Python Package Is the Product's Own, So a Branded Build Has None.
    if not args.organization and not args.formats:
        for triple in MAC_TARGETS if args.target == UNIVERSAL else [args.target]:
            wheel(release.parent.parent / triple / "release", triple)
    for path in sorted(PACKAGE.glob(f"{binary}-*")):
        print(f"packaged {path}")
    return 0


def default_target() -> str:
    """The host's release target; macOS defaults to a universal build."""
    if sys.platform == "darwin":
        return UNIVERSAL
    host = subprocess.run(["rustc", "-vV"], capture_output=True, text=True, check=True).stdout
    return next(line.split()[1] for line in host.splitlines() if line.startswith("host:"))


def os_name(target: str) -> str:
    """The operating system part of an output name."""
    for marker, system in [("windows", "windows"), ("apple", "macos"), ("linux", "linux")]:
        if marker in target:
            return system
    raise SystemExit(f"error: no installers for target {target}")


def arch_name(target: str) -> str:
    """The architecture part of an output name."""
    if target == UNIVERSAL:
        return "universal"
    return target.split("-")[0]


def cargo_metadata() -> dict:
    """The workspace metadata without dependency resolution."""
    out = subprocess.run(["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], capture_output=True, text=True, check=True)
    return json.loads(out.stdout)


def build(target: str, release: Path, binary: str, pack: Pack) -> None:
    """Build the release binary for the target; universal macOS builds join both architectures."""
    targets = MAC_TARGETS if target == UNIVERSAL else [target]
    if shutil.which("rustup"):
        run(["rustup", "target", "add", *targets])
    packages = [arg for crate in dict.fromkeys([CRATE, *(crate for crate, _ in tool_crates(os_name(target)))]) for arg in ("-p", crate)]
    for triple in targets:
        run(["cargo", "build", "--locked", "--release", *packages, "--target", triple], pack.build_environment())
    if target == UNIVERSAL:
        release.mkdir(parents=True, exist_ok=True)
        for name in [binary, CONSOLE, *tools()]:
            parts = [str(release.parent.parent / triple / "release" / name) for triple in targets]
            run(["lipo", "-create", "-output", str(release / name), *parts])


def stage_notices() -> None:
    """Collect the license texts every package ships, including the generated third-party notices."""
    NOTICES.mkdir(parents=True)
    bundled = [*Path("assets/fonts").glob("*LICENSE*"), *Path("assets/licenses").glob("*LICENSE*")]
    for path in [Path("LICENSE"), Path("NOTICE"), *sorted(bundled)]:
        shutil.copy2(path, NOTICES)
    run([
        "cargo", "about", "generate", "--locked",
        "--config", "tools/config/about.toml",
        "--manifest-path", "Cargo.toml",
        "--workspace",
        "--output-file", str(NOTICES / "THIRD-PARTY-NOTICES.txt"),
        "tools/config/about.hbs",
    ])


def apple_credentials() -> dict[str, str]:
    """Take the macOS signing credentials out of the environment, so only signing sees them; empty when
    none is set, and refused when only some are."""
    found = {name: os.environ.pop(name, "") for name in APPLE_CREDENTIALS}
    missing = [name for name, value in found.items() if not value]
    if len(missing) == len(found):
        return {}
    if missing:
        raise SystemExit(f"error: macOS signing also needs {', '.join(missing)}")
    return found


def package_signed(package: list[str], credentials: dict[str, str]) -> None:
    """Package with cargo-packager, which signs the app and the DMG but notarizes only the app, then
    notarize the DMG and check both the way a Mac does."""
    with tempfile.TemporaryDirectory() as folder:
        key = Path(folder, "notary.p8")
        key.touch(mode=0o600)
        try:
            key.write_bytes(base64.b64decode("".join(credentials["APPLE_API_PRIVATE_KEY"].split()), validate=True))
        except binascii.Error as error:
            raise SystemExit("error: APPLE_API_PRIVATE_KEY is not the .p8 file in base64") from error
        environment = {name: value for name, value in credentials.items() if name != "APPLE_API_PRIVATE_KEY"}
        run(package, {**environment, "APPLE_API_KEY_PATH": str(key)})
        for dmg in WORK.glob("*.dmg"):
            notarize(dmg, ["--key", str(key), "--key-id", credentials["APPLE_API_KEY"], "--issuer", credentials["APPLE_API_ISSUER"]])
    for app in WORK.glob("*.app"):
        run(["codesign", "--verify", "--deep", "--strict", "--verbose", str(app)])
        run(["xcrun", "stapler", "validate", str(app)])
        run(["spctl", "--assess", "--type", "execute", "--verbose", str(app)])
    for dmg in WORK.glob("*.dmg"):
        run(["codesign", "--verify", "--strict", "--verbose", str(dmg)])
        run(["xcrun", "stapler", "validate", str(dmg)])
        run(["spctl", "--assess", "--type", "open", "--context", "context:primary-signature", "--verbose", str(dmg)])


def notarize(dmg: Path, account: list[str]) -> None:
    """Have Apple check `dmg` and staple the ticket to it, so it opens without a connection."""
    print(f"notarizing {dmg}", flush=True)
    submit = ["xcrun", "notarytool", "submit", str(dmg), *account, "--wait", "--output-format", "json"]
    answer = subprocess.run(submit, check=True, stdout=subprocess.PIPE, text=True).stdout
    submission = json.loads(answer)
    # notarytool succeeds for a refused submission too.
    if submission["status"] != "Accepted":
        subprocess.run(["xcrun", "notarytool", "log", submission["id"], *account], check=False)
        raise SystemExit(f"error: Apple did not notarize {dmg.name}: {submission['status']}")
    run(["xcrun", "stapler", "staple", str(dmg)])


def packager_config(crate: dict, binary: str, version: str, target: str, release: Path, pack: Pack, identity: str | None) -> Path:
    """Write the cargo-packager configuration: the crate's metadata plus what only the build knows."""
    config = dict(crate["metadata"]["packager"])
    if pack.branded:
        config["product-name"] = pack.label
        config["icons"] = [str(pack.icon(Path(icon).name)) for icon in config.get("icons", [])]
        if pack.organization:
            config.update({"publisher": pack.organization, "authors": [pack.organization], "copyright": f"Copyright {pack.organization}"})
    for key in PATH_KEYS:
        value = config.get(key)
        if isinstance(value, list):
            config[key] = [absolute(item) for item in value]
        elif value:
            config[key] = absolute(value)
    config["resources"] = [
        {**item, "src": str(STAGED.resolve()) if item.get("target") == PACK_FOLDER else absolute(item["src"])} if isinstance(item, dict) else absolute(item)
        for item in config.get("resources", [])
    ]
    if os_name(target) == "windows":
        # The MSI names an installed file after its source, whatever its target says, so the source has the final name.
        named = WORK / CONSOLE_PATH
        named.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(release / f"{CONSOLE}.exe", named)
        console = str(named.resolve())
        config["resources"].append({"src": console, "target": CONSOLE_PATH})
        config["nsis"] = {**config.get("nsis", {}), "preinstall-section": NSIS_PATH.replace("@CONSOLE@", console)}
        guid = str(uuid.uuid5(uuid.NAMESPACE_URL, f"{config['identifier']}/{config['product-name']}/path")).upper()
        config["wix"] = {**config.get("wix", {}), "fragments": [WIX_PATH.replace("@GUID@", guid)], "component-refs": ["CommandLinePath"]}
    images = {key: str(pack.file(path)) for key, path in pack.installer_images().items()}
    if images:
        config["nsis"] = {**config.get("nsis", {}), **images}
    config.update({
        "name": binary,
        "version": version,
        "targetTriple": target,
        "outDir": str(WORK.resolve()),
        "binariesDir": str(release.resolve()),
        "binaries": [{"path": binary, "main": True}, *({"path": name, "main": False} for name in tools(os_name(target)))],
    })
    if os_name(target) == "macos":
        # cargo-packager merges these keys into Info.plist before signing with the hardened runtime.
        macos = Path("assets/macos").resolve()
        config["macos"] = {
            **config.get("macos", {}),
            "info-plist-path": str(macos / "Info.plist"),
            "entitlements": str(macos / "Entitlements.plist"),
        }
        # cargo-packager signs only with an identity, and reads the other credentials from its environment.
        if identity:
            config["macos"]["signing-identity"] = identity
    WORK.mkdir(parents=True, exist_ok=True)
    path = WORK / "packager.json"
    path.write_text(json.dumps(config, indent=2))
    return path


def rpm_overwrite(crate: dict, pack: Pack) -> Path:
    """The rpm's assets with the staged pack, each of its folders whole, and a branded pack's icons
    and desktop entry, as a file for cargo-generate-rpm's --metadata-overwrite."""
    assets = []
    for item in crate["metadata"]["generate-rpm"]["assets"]:
        dest = item["dest"]
        if dest.startswith(f"{LINUX_LIB}/{PACK_FOLDER}/"):
            continue
        if pack.branded and dest.startswith("/usr/share/icons/"):
            item = {**item, "source": str(pack.icon(Path(item["source"]).name))}
        if pack.branded and dest.startswith("/usr/share/applications/"):
            item = {**item, "source": str(pack.desktop_entry())}
        assets.append(item)
    root = STAGED.resolve()
    assets.append({"source": str(root / "organization.toml"), "dest": f"{LINUX_LIB}/{PACK_FOLDER}/organization.toml", "mode": "644", "config": "noreplace"})
    for folder in sorted(path for path in root.rglob("*") if path.is_dir()):
        if any(child.is_file() for child in folder.iterdir()):
            relative = folder.relative_to(root).as_posix()
            asset = {"source": f"{folder}/*", "dest": f"{LINUX_LIB}/{PACK_FOLDER}/{relative}/", "mode": "644"}
            # Themes are configuration people edit in place; an upgrade keeps their edits.
            assets.append({**asset, "config": "noreplace"} if relative == "themes" else asset)
    WORK.mkdir(parents=True, exist_ok=True)
    path = WORK / "rpm.toml"
    path.write_text("assets = [\n" + "".join(f"  {toml_inline(item)},\n" for item in assets) + "]\n", encoding="utf-8")
    return path


def toml_inline(item: dict) -> str:
    """One rpm asset as a TOML inline table."""
    return "{ " + ", ".join(f"{key} = {json.dumps(value)}" for key, value in item.items()) + " }"


def prepare_apprun(arch: str) -> None:
    """Give AppRun the mode appimagetool requires.

    cargo-packager saves AppRun as 0764, which current appimagetool refuses because other users
    could not run the AppImage; a cached copy that is already 0755 is used as it is.
    """
    cache = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache")
    path = cache / ".cargo-packager" / "AppImage" / f"AppRun-{arch}"
    if not path.exists():
        path.parent.mkdir(parents=True, exist_ok=True)
        with urllib.request.urlopen(APPRUN_URL.format(arch=arch)) as response:
            path.write_bytes(response.read())
    path.chmod(0o755)


def absolute(path: str) -> str:
    """Resolve a crate-relative path, keeping a trailing glob."""
    return str((CRATE_DIR / path).resolve()) if "*" not in path else str((CRATE_DIR / Path(path).parent).resolve() / Path(path).name)


def collect(work: Path, stem: str, formats: list[str]) -> None:
    """Move each format's one installer out of the work directory under a uniform name."""
    for ending in filter(None, (ENDINGS[f] for f in formats)):
        found = [path for path in work.rglob(f"*{ending}") if path.is_file()]
        if len(found) != 1:
            raise SystemExit(f"error: expected one *{ending} installer in {work}, found {len(found)}")
        shutil.move(found[0], PACKAGE / f"{stem}{ending}")


def portable(release: Path, binary: str, stem: str, system: str) -> None:
    """Archive the application with its notices, for users who do not want an installer."""
    if system == "windows":
        with zipfile.ZipFile(PACKAGE / f"{stem}.zip", "w", zipfile.ZIP_DEFLATED) as archive:
            for name in [binary, *tools(system)]:
                archive.write(release / f"{name}.exe", f"{stem}/{name}.exe")
            archive.write(release / f"{CONSOLE}.exe", f"{stem}/{CONSOLE_PATH}")
            for path in sorted(NOTICES.iterdir()):
                archive.write(path, f"{stem}/notices/{path.name}")
            for folder, name in [(STAGED, PACK_FOLDER), (WELCOME, "welcome"), (WHATS_NEW, "whats-new")]:
                for path in sorted(folder.rglob("*")):
                    if path.is_file():
                        archive.write(path, f"{stem}/{name}/{path.relative_to(folder).as_posix()}")
        return
    with tarfile.open(PACKAGE / f"{stem}.tar.gz", "w:gz") as archive:
        if system == "macos":
            app = next(WORK.rglob("*.app"))
            archive.add(app, f"{stem}/{app.name}")
        else:
            archive.add(release / binary, f"{stem}/{binary}")
            archive.add(STAGED, f"{stem}/{PACK_FOLDER}")
            archive.add(WELCOME, f"{stem}/welcome")
            archive.add(WHATS_NEW, f"{stem}/whats-new")
        # The App Bundle Carries the Tools and the Organization Pack Too; the Archive Also Puts Them at the Top for the PATH.
        # The Bundle's Own Copies Are the Signed Ones.
        programs = app / "Contents/MacOS" if system == "macos" else release
        for name in tools():
            archive.add(programs / name, f"{stem}/{name}")
        archive.add(NOTICES, f"{stem}/notices")


def wheel(release: Path, target: str) -> None:
    """Build the Python package with the command-line program inside, for machines without the app."""
    program = f"{CONSOLE}.exe" if os_name(target) == "windows" else CONSOLE
    run(
        ["uv", "build", "--wheel", "--out-dir", str(PACKAGE.resolve()), "sdk/python"],
        {
            "KASTALIA_WHEEL_PROGRAM": str((release / program).resolve()),
            "KASTALIA_WHEEL_PLATFORM": WHEEL_PLATFORMS[target],
            "KASTALIA_WHEEL_NOTICES": str(NOTICES.resolve()),
        },
    )


def tool_crates(system: str = "") -> list[tuple[str, str]]:
    """The crates and binary names shipped beside the app on the operating system."""
    return [*TOOLS, *(WINDOWS_TOOLS if system == "windows" else [])]


def tools(system: str = "") -> list[str]:
    """The binary names shipped beside the app on the operating system; the command-line tools by default."""
    return [name for _, name in tool_crates(system)]


def run(command: list[str], environment: dict[str, str] | None = None) -> None:
    """Run a command, with `environment` added to this process's, and stop on failure."""
    print("+", " ".join(command), flush=True)
    subprocess.run(command, check=True, env={**os.environ, **environment} if environment else None)


# === Private Functions === #


# === Entry Point === #

if __name__ == "__main__":
    try:
        sys.exit(main())
    except subprocess.CalledProcessError as error:
        sys.exit(error.returncode or 1)
