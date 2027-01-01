# SPDX-License-Identifier: Apache-2.0
"""Build the unsigned Anki Bridge package from the workspace root."""

import json
import subprocess
import tomllib
from pathlib import Path
from zipfile import ZipFile

TARGET = "wasm32-unknown-unknown"


def main() -> None:
    libdir = subprocess.check_output(
        ["rustc", "--print", "target-libdir", "--target", TARGET], text=True
    ).strip()
    if not any(Path(libdir).glob("libstd-*.rlib")):
        raise SystemExit(f"Missing Rust target. Run rustup target add {TARGET}")

    metadata = subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--no-deps"], text=True, encoding="utf-8"
    )
    target = Path(json.loads(metadata)["target_directory"])
    output = target / "plugins"
    output.mkdir(parents=True, exist_ok=True)
    manifest = Path("plugins/anki/plugin.toml")
    module = output / tomllib.loads(manifest.read_text(encoding="utf-8"))["module"]
    guest = ["--locked", "-p", "kastalia-plugin-anki", "--release", "--target", TARGET]
    subprocess.run(["cargo", "clippy", *guest, "--", "-D", "warnings"], check=True)
    subprocess.run(["cargo", "build", *guest], check=True)
    subprocess.run(
        [
            "cargo", "run", "--locked", "-p", "kastalia-plugins", "--features",
            "packaging", "--example", "componentize", "--",
            target / TARGET / "release/kastalia_plugin_anki.wasm", module,
        ],
        check=True,
    )
    package = output / "anki-bridge.kastalia-plugin"
    with ZipFile(package, "w") as archive:
        archive.write(manifest, manifest.name)
        archive.write(module, module.name)
        archive.write(manifest.with_name("anki.typ"), "anki.typ")
    print(package)


if __name__ == "__main__":
    main()
