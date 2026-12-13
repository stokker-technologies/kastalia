# Updates

Kastalia looks for new releases itself and, where the install allows, puts them in place and starts
again. `kastalia-update` holds the feed, the signature check and the install logic; the app's
`updates` module schedules checks and shows the Software Update dialog.

## In the App

- **Automatic checks**: 20 seconds after launch, then at most once a day while the app runs. A check
  is one small HTTPS request on a thread of its own, so opening graphs, typing and scrolling never
  wait for it. Nothing shows unless a release is newer than the running one and not skipped; then
  the toolbar gets an **Update Available** badge.
- **Help > Check for Updates…** (also in the macOS app menu) checks at once and shows every answer,
  including "newest version" and failures.
- **Software Update dialog**: the new version and its notes, **Download and Install** (or **Open
  Download Page**), and **Skip This Version**. The download is checked against the signature while
  it streams; **Restart Now** then closes the app, updates it and opens it again.
- **Settings > Updates**: **Check for Updates Automatically**, **Check Now**, the running version
  and the feed in use.

Development builds never check on their own; Help > Check for Updates… still works.

## Which Installs Update Themselves

| Install | Detected by | Update |
| --- | --- | --- |
| Windows setup (NSIS) | `uninstall.exe` beside the app | Runs the new setup with `/P /R`: a progress bar, then the app starts again |
| macOS app | The executable sits in `<name>.app/Contents/MacOS` | Unpacks the release's macOS archive beside the bundle and swaps the bundles, keeping the old one until the new one is in place |
| AppImage | `$APPIMAGE` | Writes the new image beside the old one and renames it over it |
| deb, rpm, MSI | `/usr` or `/opt` on Linux, `Program Files` on Windows | Offers the download page; the package manager or the administrator's MSI owns the files |
| Portable archive, source build | Anything else | Offers the download page |

A bundle run from a disk image or moved aside by Gatekeeper (App Translocation) counts as portable.
When the app's folder cannot be written, the update stops with that reason and offers the page.
After the swap, a small shell waits for the old process to exit before opening the new version, so
two copies never hold a graph at once.

## The Feed

A release feed is one JSON document. The release workflow writes it as `latest.json` and uploads it
with the release, so the project's feed is
`https://github.com/stokker-technologies/kastalia/releases/latest/download/latest.json`; GitHub
serves it only for the newest published release, never for drafts or pre-releases.

```json
{
  "version": "0.1.1",
  "notes": "Markdown release notes",
  "pub_date": "2026-12-14T09:00:00Z",
  "page": "https://github.com/stokker-technologies/kastalia/releases/tag/v0.1.1",
  "platforms": {
    "windows-x86_64-setup": { "url": "https://…/kastalia-0.1.1-windows-x86_64-setup.exe", "signature": "<.sig>", "size": 41234567 },
    "macos-universal-app": { "url": "https://…/kastalia-0.1.1-macos-universal.tar.gz", "signature": "<.sig>" },
    "linux-x86_64-appimage": { "url": "https://…/kastalia-0.1.1-linux-x86_64.AppImage", "signature": "<.sig>" }
  }
}
```

Keys are `<os>-<arch>-<kind>`, with `os` one of `windows`, `macos`, `linux`, `arch` as Rust names
it (`x86_64`, `aarch64`) or `universal`, and `kind` one of `setup`, `app`, `appimage`. An app looks
for its exact build first, then the universal one. Any static host or update service can serve the
same shape: a self-hosted distribution, a fork, or a hosted Kastalia service.

### Choosing the Feed

From strongest to weakest:

1. `KASTALIA_UPDATE_FEED`, set where the app runs.
2. `feed` in the `[updates]` table of `settings.toml`.
3. `KASTALIA_UPDATE_FEED` set when the app was built, for distributions with their own feed.
4. The repository's own feed, from the workspace `repository` URL.

`https://`, `http://` and `file://` addresses work; `file://` is handy for testing a feed by hand.
`KASTALIA_UPDATES=off` turns updates off for a machine, for managed installs: no automatic checks,
and the Settings section says why.

```toml
[updates]
automatic = true          # look on launch and once a day
feed = "https://updates.example.com/kastalia/latest.json"
skip = "0.1.3"            # written by Skip This Version
checked = 1797170000      # last check, seconds since the epoch
```

## Signatures

Updates are signed with [minisign](https://jedisct1.github.io/minisign/) keys in the shape
`cargo packager signer` writes them: the key and each `.sig` are the minisign text, base64-encoded
again. The app trusts one public key, from `assets/update/public-key.txt`, or from
`KASTALIA_UPDATE_KEY` at build time for distributions that sign their own builds. With neither, the
app still finds releases but only offers their download page.

Before a byte is written, the signature's trusted comment must name the file being downloaded, and
that name must carry the offered version (`kastalia-<version>-…`). A feed therefore cannot pass an
older, validly signed installer off as a new release. The bytes are hashed as they stream; a file
whose signature fails is deleted. Feeds themselves are not signed: the worst a forged feed can do
is announce a release that then fails its signature check.

### Release Signing

The release workflow signs the Windows setup, the macOS archive and the AppImages after packaging
and Authenticode or Apple signing, then writes `latest.json` with `tools/scripts/update_feed.py`,
when the repository has these secrets:

| Secret | Value |
| --- | --- |
| `UPDATE_SIGNING_KEY` | The private key file's contents, as `cargo packager signer generate` writes it |
| `UPDATE_SIGNING_KEY_PASSWORD` | Its password, or unset for a key without one |

To create the key once, keep the private key in a password manager, and commit the public key:

```sh
cargo packager signer generate --path kastalia-update.key   # asks for a password
gh secret set UPDATE_SIGNING_KEY < kastalia-update.key
gh secret set UPDATE_SIGNING_KEY_PASSWORD                  # paste the password
cp kastalia-update.key.pub assets/update/public-key.txt
```

Every installed copy trusts the key it was built with, so a lost private key means installed copies
can no longer update themselves; they still offer the download page. Without the secrets, releases
ship without a feed.
