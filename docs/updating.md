# Updating Kastalia

Kastalia looks for new releases itself and, where the install allows, puts them in place and starts
again.

| Install | Updates |
| --- | --- |
| Windows setup, macOS app, AppImage | By itself, as below |
| deb, rpm | With your package manager; the app offers the download page |
| MSI, portable archive | The app offers the download page |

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

Every graph is [backed up](backups.md#before-an-update) before an update goes in.

## What's New

On the first start after an update, Kastalia opens a **What's New** page with the notes of every version since
the one last seen. **Help > What's New** opens the ten latest again.

## Turn Updates Off

Settings > Updates turns automatic updates off for you, and `KASTALIA_UPDATES=off` turns all updates off for a
machine. An [organization policy](policy.md) can lock either choice. [Update Feed](updates.md) describes how updates
are found, signed and installed.
