# Update Feed

How updates are found, checked and put in place, for people who manage installs or serve their own releases.
[Updating Kastalia](updating.md) shows it from the app.

## How Each Install Updates

| Install | Detected by | Staged as | Goes in |
| --- | --- | --- | --- |
| Windows setup (NSIS) | `uninstall.exe` beside the app | The release's Windows zip, unpacked in the cache folder | After the app exits, `kastalia-update-helper.exe` swaps the files in the install folder, then starts the app when asked |
| macOS app | The executable sits in `<name>.app/Contents/MacOS` | The release's macOS archive, unpacked as `.<name>.app.update` beside the bundle | Two renames swap the bundles, keeping the old one until the new one is in place |
| AppImage | `$APPIMAGE` | The new image, written as `.<name>.update` beside the old one | One rename puts it over the old image |
| deb, rpm | `/usr` or `/opt` | Nothing | The app offers the download page; the package manager owns the files, so update with it |
| MSI | `Program Files` | Nothing | The app offers the download page; the administrator's MSI deployment owns the files |
| Portable archive, source build | Anything else | Nothing | The app offers the download page |

A bundle run from a disk image or moved aside by Gatekeeper (App Translocation) counts as portable.
When the app's folder cannot be written, staging stops with that reason and the dialog offers the
page. On macOS and Linux the swap is safe while the app runs, because the running copy keeps its
open files; on restart a small shell waits for the old process to exit before opening the new
version, so two copies never hold a graph at once.

The Windows helper logs to `helper.log` in the staged update's folder under the cache folder
(`%LOCALAPPDATA%\Kastalia\Cache\updates\<version>`). When a file cannot be replaced, it puts every old file back.

## The Feed

A release feed is one JSON document. The release workflow writes it as `latest.json` and uploads it
with the release, so the project's feed is
`https://github.com/stokker-technologies/kastalia/releases/latest/download/latest.json`; GitHub
serves it only for the newest published release, never for drafts or pre-releases.

```json
{
  "version": "0.1.13",
  "notes": "Markdown release notes",
  "pub_date": "2026-12-30T09:00:00Z",
  "page": "https://github.com/stokker-technologies/kastalia/releases/tag/v0.1.13",
  "platforms": {
    "windows-x86_64-files": { "url": "https://…/kastalia-0.1.13-x86_64-pc-windows-msvc.zip", "signature": "<signature>", "size": 41234567 },
    "windows-x86_64-setup": { "url": "https://…/kastalia-0.1.13-x86_64-pc-windows-msvc-setup.exe", "signature": "<signature>", "size": 43234567 },
    "macos-universal-app": { "url": "https://…/kastalia-0.1.13-universal-apple-darwin.tar.gz", "signature": "<signature>" },
    "linux-x86_64-appimage": { "url": "https://…/kastalia-0.1.13-x86_64-unknown-linux-gnu.AppImage", "signature": "<signature>" }
  }
}
```

Keys are `<os>-<arch>-<kind>`, with `os` one of `windows`, `macos`, `linux`, `arch` as Rust names
it (`x86_64`, `aarch64`) or `universal`, and `kind` one of `files` (a zip of the Windows install
folder, for the helper), `setup` (the Windows setup, for copies from before the helper), `app` or
`appimage`. An app looks
for its exact build first, then the universal one. File names may change, but these keys may not, because installed
copies look for them. Any static host or update service can serve the
same shape: a self-hosted distribution, a fork, or a hosted Kastalia service.

## Choosing the Feed

From strongest to weakest:

1. `KASTALIA_UPDATE_FEED`, set where the app runs.
2. `feed` in the `[updates]` table of `settings.toml`.
3. `feed` in the `[updates]` table of the [organization pack](organization-pack.md).
4. `KASTALIA_UPDATE_FEED` set when the app was built, for distributions with their own feed.
5. The repository's own feed, from the workspace `repository` URL.

`https://`, `http://` and `file://` addresses work; `file://` is handy for testing a feed by hand.
`KASTALIA_UPDATES=off` turns updates off for a machine, for managed installs: no automatic checks,
and the Settings section says why. The organization pack's `[updates] mode` sets the build's
default: `automatic` and `manual` decide whether `automatic` starts on or off for people who have
not chosen. Its `feed = "none"` marks a build with no update feed, such as one an organization
branded without running a feed; it never checks unless `KASTALIA_UPDATE_FEED` names one. Only an
[organization policy](policy.md) can forbid updates or lock the choice.

```toml
[updates]
automatic = true          # check on launch and every hour, download and stage in the background; unset follows the pack
feed = "https://updates.example.com/kastalia/latest.json"
skip = "0.1.3"            # written by Skip This Version
checked = 1797170000      # last check, seconds since the epoch
```

## Signatures

Updates are signed with [minisign](https://jedisct1.github.io/minisign/) keys in the shape
`cargo packager signer` writes them: the key and each signature are the minisign text, base64-encoded
again. The feed carries the signatures, so a release has no signature files for them. The app trusts one public
key, from `assets/update/public-key.txt`, or from
`KASTALIA_UPDATE_KEY` at build time for distributions that sign their own builds. With neither, the
app still finds releases but only offers their download page.

Before a byte is written, the signature's trusted comment must name the file being downloaded, and
that name must carry the offered version (`kastalia-<version>-…`). A feed therefore cannot pass an
older, validly signed installer off as a new release. The bytes are hashed as they stream; a file
whose signature fails is deleted. Feeds themselves are not signed: the worst a forged feed can do
is announce a release that then fails its signature check.
