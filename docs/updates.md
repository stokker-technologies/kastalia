# Updates

Kastalia looks for new releases itself and, where the install allows, puts them in place and starts
again. `kastalia-update` holds the feed, the signature check and the install logic; the app's
`updates` module schedules checks and shows the Software Update dialog.

## In the App

Kastalia updates itself the way editors such as Zed do: quietly in the background, with the new
version going in the next time the app starts.

- **Automatic updates**: 5 seconds after launch, then every hour while the app runs, Kastalia asks
  the feed for a newer release. A check is one small HTTPS request on a thread of its own, so
  opening graphs, typing and scrolling never wait for it. When a release is newer than the running
  one and not skipped, Kastalia downloads it, checks its signature while it streams, and **stages**
  it: it unpacks the update beside the install without touching the running copy. While that
  happens, the toolbar shows **Downloading Update…** and **Installing Update…**.
- **Restart to Update**: once an update is staged, the toolbar shows **Restart to Update**. A click
  closes Kastalia, puts the new version in place and opens it again.
- **Install on quit**: if you never click it, the staged update goes in when you quit, so the next
  launch runs the new version. If Kastalia never quits cleanly (a crash, a forced quit or a
  shutdown), the next launch installs the staged update before any window opens and starts the
  new version instead.
- **Help > Check for Updates…** (also in the macOS app menu) checks at once and shows every answer,
  including "newest version" and failures, in the **Software Update** dialog. The dialog shows the
  new version and its notes, **Download and Install** (or **Open Download Page**), **Skip This
  Version**, and **Restart Now** once the update is staged.
- **Settings > Updates**: **Update Automatically**, **Check Now**, the running version and the feed
  in use. With automatic updates off, nothing is checked or downloaded on its own; Help > Check for
  Updates… still works.

Development builds never check on their own. If an automatic download or staging fails, the
toolbar shows **Update Available** instead, and the dialog explains why and offers to try again.

## Backups Before an Update

Kastalia backs up every graph on this device before an update goes in. Most of the work runs in the
background once the update is staged; on restart, on quit or at the next launch, only the graphs that
changed since are copied again. Each backup is `before-update-<UTC time>.db` in the graph's
`backups` folder, and the newest three stay whatever the hourly backups do. An update leaves attached
files alone, so they are not copied; restoring such a backup brings them from the graph.

If a graph cannot be backed up, for example because the disk is full, the update waits. The Software
Update dialog names the graph and offers **Try Again** and **Update Without Backup**. A graph whose
database is not there, as on an unplugged drive, is skipped.

Where Kastalia cannot install the update itself (deb, rpm, MSI and portable copies), nothing runs before
it: use File > Backups > Back Up Graph first. To go back, install the older release and restore the backup
with File > Backups > Restore From Backup, since an older release refuses a graph a newer one upgraded.

## What's New

On the first start after an update, Kastalia opens a **What's New** page in the main window that holds
the notes of every version since the one last seen, newest first under a heading each, at most ten.
The notes are Kastalia pages from `assets/whats-new`, which every installer puts beside the app as
`whats-new/` next to the organization pack, so they can show drawings, diagrams, pictures and animated GIFs
offline, and none of them lands in the person's data. It is a built-in page, like Welcome to
Kastalia from `assets/welcome`: a read-only outliner over a graph built from its folder in the cache
directory, replaced each time it opens, shown in the main window's content area like All Pages, so
Back returns to where the person was.

`settings.toml` keeps only `whats_new`, the version last seen. A fresh install shows Welcome to
Kastalia instead and counts its own version as seen; a build from before What's New shows only the
latest notes. **Help > What's New** opens the ten latest versions again. `KASTALIA_WHATS_NEW`
points the app at another folder, to preview a page being written.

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

### The Windows Update Helper

Windows will not let a running program's files be replaced, so the Windows setup ships a second,
small program beside the app, `kastalia-update-helper.exe` (crate `kastalia-update-helper`, no
dependencies beyond the standard library and one Win32 wait call). The app starts the helper from
the staged update's own folder, so the helper never has to replace itself, and quits. The helper:

1. Takes a lock file beside the staged update, so two helpers never swap at once.
2. Waits for the app's process to exit (at most a minute).
3. For each staged file, moves the installed copy into `.kastalia-update-backup` in the install
   folder and copies the new one in, retrying for a few seconds when a virus scanner holds a file.
4. If any step fails, removes the new copies and moves every old file back, so the install stays as
   it was, and leaves a `failed` mark so the app drops that update instead of retrying it on every
   launch.
5. Points the uninstall entry's `DisplayVersion` (`HKCU\…\Uninstall\Kastalia`) at the new version,
   so Apps & Features shows it.
6. Starts the app again when the update came from **Restart to Update** or a launch.

It logs to `helper.log` in the staged update's folder under the cache folder
(`%LOCALAPPDATA%\Kastalia\Cache\updates\<version>`). Files a release no longer ships stay in the
install folder until the next uninstall.

Copies of 0.1.4 and earlier have no helper; they still update by running the new setup, which is why
the feed keeps the Windows setup under its old key.

## The Feed

A release feed is one JSON document. The release workflow writes it as `latest.json` and uploads it
with the release, so the project's feed is
`https://github.com/stokker-technologies/kastalia/releases/latest/download/latest.json`; GitHub
serves it only for the newest published release, never for drafts or pre-releases.

```json
{
  "version": "0.1.11",
  "notes": "Markdown release notes",
  "pub_date": "2026-12-24T09:00:00Z",
  "page": "https://github.com/stokker-technologies/kastalia/releases/tag/v0.1.11",
  "platforms": {
    "windows-x86_64-files": { "url": "https://…/kastalia-0.1.11-windows-x86_64.zip", "signature": "<.sig>", "size": 41234567 },
    "windows-x86_64-setup": { "url": "https://…/kastalia-0.1.11-windows-x86_64-setup.exe", "signature": "<.sig>", "size": 43234567 },
    "macos-universal-app": { "url": "https://…/kastalia-0.1.11-macos-universal.tar.gz", "signature": "<.sig>" },
    "linux-x86_64-appimage": { "url": "https://…/kastalia-0.1.11-linux-x86_64.AppImage", "signature": "<.sig>" }
  }
}
```

Keys are `<os>-<arch>-<kind>`, with `os` one of `windows`, `macos`, `linux`, `arch` as Rust names
it (`x86_64`, `aarch64`) or `universal`, and `kind` one of `files` (a zip of the Windows install
folder, for the helper), `setup` (the Windows setup, for copies from before the helper), `app` or
`appimage`. An app looks
for its exact build first, then the universal one. Any static host or update service can serve the
same shape: a self-hosted distribution, a fork, or a hosted Kastalia service.

### Choosing the Feed

From strongest to weakest:

1. `KASTALIA_UPDATE_FEED`, set where the app runs.
2. `feed` in the `[updates]` table of `settings.toml`.
3. `feed` in the `[updates]` table of the [organization pack](architecture.md#organization-pack).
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

The release workflow signs the Windows zip and setup, the macOS archive and the AppImages after packaging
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
