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
the notice, the font licenses and the generated third-party notices, the theme pack from
assets/theme as theme/, and the built-in pages from assets/welcome and assets/whats-new as welcome/
and whats-new/ beside the app. Outputs land in
target/package as <name>-<version>-<os>-<arch>.<ext>.
"""

# === Imports === #

# Standard Library Imports
import argparse
import json
import os
import shutil
import subprocess
import sys
import tarfile
import urllib.request
import zipfile
from pathlib import Path

# Third Party Imports

# Local Imports

# Type Checking Imports


# === Public Exports === #

# === Constants === #

CRATE = "kastalia-gui"
CRATE_DIR = Path("crates") / CRATE
# Command-line tools shipped beside the app, by crate and binary: the headless graph service and the
# MCP server for agents.
TOOLS = [("kastalia-server", "kastalia-serve"), ("kastalia-mcp", "kastalia-mcp")]
# Programs only Windows ships beside the app: the helper that swaps a staged update into the install
# folder once the app has exited (docs/updates.md).
WINDOWS_TOOLS = [("kastalia-update-helper", "kastalia-update-helper")]
PACKAGE = Path("target/package")
NOTICES = PACKAGE / "notices"
# The default theme pack, which every package installs beside the app as `theme/`.
THEME = Path("assets/theme")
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
# Paths in the packager metadata that are relative to the crate.
PATH_KEYS = ["license-file", "icons"]


# === Types === #

# === Classes === #

# === Public Functions === #

def main() -> int:
    """Build, stage the notices, package and rename the outputs."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--target", default=default_target(), help="Rust target triple, or universal-apple-darwin")
    parser.add_argument("--skip-build", action="store_true", help="Package binaries an earlier --build-only run left")
    parser.add_argument("--build-only", action="store_true", help="Stop after the build, for example to sign the binary")
    parser.add_argument("--formats", help="Comma-separated installer formats; the platform's set by default")
    args = parser.parse_args()

    metadata = cargo_metadata()
    crate = next(p for p in metadata["packages"] if p["name"] == CRATE)
    binary = next(t["name"] for t in crate["targets"] if "bin" in t["kind"])
    version = crate["version"]
    system = os_name(args.target)
    release = Path(metadata["target_directory"]) / args.target / "release"

    if not args.skip_build:
        build(args.target, release, binary)
    if args.build_only:
        return 0

    shutil.rmtree(PACKAGE, ignore_errors=True)
    stage_notices()
    formats = args.formats.split(",") if args.formats else FORMATS[system]
    unknown = sorted(set(formats) - set(ENDINGS))
    if unknown:
        raise SystemExit(f"error: unknown installer formats: {', '.join(unknown)}")
    config = packager_config(crate, binary, version, args.target, release)
    packager_formats = [f for f in formats if f != "rpm"]
    if "appimage" in packager_formats:
        prepare_apprun(arch_name(args.target))
    if packager_formats:
        run(["cargo", "packager", "--config", str(config.resolve()), "--formats", ",".join(packager_formats)])
    if "rpm" in formats:
        run(["cargo", "generate-rpm", "-p", str(CRATE_DIR), "--target", args.target, "-o", str(WORK)])

    stem = f"{binary}-{version}-{system}-{arch_name(args.target)}"
    collect(WORK, stem, formats)
    portable(release, binary, stem, system)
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


def build(target: str, release: Path, binary: str) -> None:
    """Build the release binary for the target; universal macOS builds join both architectures."""
    targets = MAC_TARGETS if target == UNIVERSAL else [target]
    if shutil.which("rustup"):
        run(["rustup", "target", "add", *targets])
    packages = [arg for crate, _ in [(CRATE, binary), *tool_crates(os_name(target))] for arg in ("-p", crate)]
    for triple in targets:
        run(["cargo", "build", "--locked", "--release", *packages, "--target", triple])
    if target == UNIVERSAL:
        release.mkdir(parents=True, exist_ok=True)
        for name in [binary, *tools()]:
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


def packager_config(crate: dict, binary: str, version: str, target: str, release: Path) -> Path:
    """Write the cargo-packager configuration: the crate's metadata plus what only the build knows."""
    config = dict(crate["metadata"]["packager"])
    for key in PATH_KEYS:
        value = config.get(key)
        if isinstance(value, list):
            config[key] = [absolute(item) for item in value]
        elif value:
            config[key] = absolute(value)
    config["resources"] = [{**item, "src": absolute(item["src"])} if isinstance(item, dict) else absolute(item) for item in config.get("resources", [])]
    config.update({
        "name": binary,
        "version": version,
        "targetTriple": target,
        "outDir": str(WORK.resolve()),
        "binariesDir": str(release.resolve()),
        "binaries": [{"path": binary, "main": True}, *({"path": name, "main": False} for name in tools(os_name(target)))],
    })
    # macOS signing and notarization run only when the identity is set; cargo-packager reads the
    # certificate and notarization credentials (APPLE_*) from the environment itself.
    identity = os.environ.get("APPLE_SIGNING_IDENTITY")
    if identity:
        config.setdefault("macos", {})["signing-identity"] = identity
    WORK.mkdir(parents=True, exist_ok=True)
    path = WORK / "packager.json"
    path.write_text(json.dumps(config, indent=2))
    return path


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
            for path in sorted(NOTICES.iterdir()):
                archive.write(path, f"{stem}/notices/{path.name}")
            for folder, name in [(THEME, "theme"), (WELCOME, "welcome"), (WHATS_NEW, "whats-new")]:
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
            archive.add(THEME, f"{stem}/theme")
            archive.add(WELCOME, f"{stem}/welcome")
            archive.add(WHATS_NEW, f"{stem}/whats-new")
        # The App Bundle Carries the Tools and the Theme Pack Too; the Archive Also Puts Them at the Top for the PATH.
        for name in tools():
            archive.add(release / name, f"{stem}/{name}")
        archive.add(NOTICES, f"{stem}/notices")


def tool_crates(system: str = "") -> list[tuple[str, str]]:
    """The crates and binary names shipped beside the app on the operating system."""
    return [*TOOLS, *(WINDOWS_TOOLS if system == "windows" else [])]


def tools(system: str = "") -> list[str]:
    """The binary names shipped beside the app on the operating system; the command-line tools by default."""
    return [name for _, name in tool_crates(system)]


def run(command: list[str]) -> None:
    """Run a command and stop on failure."""
    print("+", " ".join(command), flush=True)
    subprocess.run(command, check=True)


# === Private Functions === #


# === Entry Point === #

if __name__ == "__main__":
    try:
        sys.exit(main())
    except subprocess.CalledProcessError as error:
        sys.exit(error.returncode or 1)
