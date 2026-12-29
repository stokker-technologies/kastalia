# Installation

Download the [latest release](https://github.com/stokker-technologies/kastalia/releases/latest):

| System | File |
| --- | --- |
| **Windows** x86_64 | `-setup.exe`, `.msi` or `.zip` |
| **macOS** 11 or later, Apple Silicon and Intel | `.dmg` or `.tar.gz` |
| **Linux** x86_64 and arm64 | `.AppImage`, `.deb`, `.rpm` or `.tar.gz` |

The Windows setup, the macOS app and the AppImage [update themselves](updates.md). Every file is
attested, so you can [verify a download](../SECURITY.md#verifying-releases).

Kastalia has no Apple or Microsoft certificate yet, so the system stops it the first time:

- **Windows** shows "Windows protected your PC". Choose **More info**, then **Run anyway**.
- **macOS** says "Kastalia" Not Opened. Choose **Done**, not **Move to Trash**, then **Open Anyway**
  in **System Settings > Privacy & Security**.
- **Linux** needs glibc 2.35 or newer, such as Ubuntu 22.04, Debian 12 or a current Fedora. If the
  window stays black in a virtual machine, update Mesa.

[Write your first page](quickstart.md) next.
