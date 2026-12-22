# Guide

Everyday reference: shortcuts, import and export, themes, recordings, and what each installer needs.
For how Kastalia is built, start at [architecture](architecture.md).

## Keyboard Shortcuts

| Key | Action |
| --- | --- |
| `Enter` | Split the block at the cursor; inside a ```` ``` ```` fence, start a new line |
| `/` | Open the slash commands; type to filter, `Up` / `Down` to pick, `Enter` or `Tab` to insert, `Escape` to close |
| `Tab` / `Shift+Tab` | Indent / outdent the block |
| `Alt+Shift+Up` / `Alt+Shift+Down` | Move the block among its siblings |
| `Ctrl+Shift+T` | Insert the current recording time at the caret, even when paused |
| `Ctrl+Shift+A` | Attach files to the block; dropping files on a block attaches them too |
| `Up` / `Down` | Edit the previous / next visible block |
| Click a bullet, or `Alt+.` / `Alt+,` | Zoom into the block / step back out; View > Collapse All Blocks / Expand All Blocks fold the whole page |
| `Ctrl+Up` / `Ctrl+Down` | Fold / unfold the edited or selected blocks |
| `Backspace` at the start | Merge the block into the one above |
| `Escape` | Stop editing |
| `Ctrl+Z` / `Ctrl+Shift+Z` or `Ctrl+Y` | Undo / redo |
| `Alt+1` … `Alt+6` | Go to Journals, Pages, Tags, Properties, Graph View or Tasks |
| `Ctrl+Alt+B` | Show or hide the right sidebar |
| `Ctrl+,` (`Cmd+,` on macOS) | Settings |
| `Ctrl+Q` (`Cmd+Q` on macOS) | Quit |
| `Ctrl+K` or `Ctrl+P` | Search pages |
| `Ctrl+Shift+P` | Command palette: every menu command with its shortcut, also in Help |
| `Ctrl+F` / `Ctrl+Alt+F` | Find / find and replace in the page, also in Edit; `Enter` / `Shift+Enter` or `F3` / `Shift+F3` step through matches, `Alt+C` / `Alt+W` / `Alt+R` toggle Match Case / Whole Word / Regular Expression, `Ctrl+Alt+Enter` replaces all |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Increase / decrease / reset text size, also in View and Settings |
| `F11` (`Ctrl+Cmd+F` on macOS) | Full screen, also View > Full Screen |
| `Alt+←` / `Alt+→` (or `Ctrl+[` / `Ctrl+]`, mouse back/forward) | Back / forward through the views you opened |
| `Ctrl+/` | Keyboard Shortcuts sheet, also in Help |

### Changing Them

Keybindings are editable: the config folder's `keybindings/default.toml` lists the shipped ones, a
mix of Logseq and VS Code conventions, and a binding in `keybindings/user.toml` replaces the same
keys (`""` turns one off). `secondary` means Ctrl on Windows and Linux and Cmd on macOS. Restart
after editing; a binding that cannot be read is named in the status bar. Web addresses written in a
block (`https://…`) are links that open in the browser.

With audio enabled, the `[Editor]` binding `"secondary-shift-t" = "InsertTimestamp"` runs
Edit > Insert Timestamp. It replaces selected text with a call such as `#time(1:40)`.
If the nearest enclosing or preceding recording is different, the call names the loaded
block explicitly. Code, raw text and math get just the time.

## Graphs, Import and Export

Import a Logseq DB graph from File > Import > Logseq DB Graph, and a Logseq file graph, an Obsidian
vault or any folder of Markdown notes from File > Import > Markdown Folder. File > Export writes pages
as PDF or Markdown, and Graph as Markdown writes the whole graph as a folder Logseq and Obsidian open. File > New Graph, Open Graph and Manage Graphs
add, open and forget graphs. Use Publish in Graphs to link a graph to another server.
Each account's token stays in the system keychain.

Click the arrow beside a bullet to collapse or expand its children, and click a link to
open its page; `Shift`-click opens it in the right sidebar. Type a title in the sidebar
finder and press `Enter` to open or create that page. Add a page property as `key: value`
under its title, and star a page to pin it to Favorites.

Graphs live in the graph library, `%APPDATA%\Kastalia\graphs` on Windows and
`$XDG_DATA_HOME/kastalia/graphs` elsewhere, one folder per graph with its `graph.db` and
attachments.

## Themes

The theme button at the bottom of the sidebar, or View > Theme, cycles System, Light, Dark
and your own themes. Put TOML or JSON files in the `themes` folder of the config directory
(`%APPDATA%\Kastalia\themes` on Windows); copy `example.toml.sample` there to start.

The installed look is an [organization pack](../assets/organization), the `organization` folder beside
the app (in `Contents/Resources` on macOS and `/usr/lib/kastalia` on Linux): `organization.toml` names
the app, its logos and the light and dark themes, and `themes/` holds the themes every user of that
install gets. `mise run package --organization <folder>` builds installers branded with another pack.
Updating restores the shipped files, so keep personal themes in the config folder.

PDF export has its own look: a [Typst template](pdf-templates.md) chosen in Settings.

## Recordings

Play audio in a file block, seek, adjust speed and volume, and keep listening while browsing other pages. Drag to preview a time and release to seek. Arrow keys on the focused sliders move five seconds or adjust volume by five percentage points. Click the name in the bottom player to return to the block. Click a timestamp to play from that point. Kastalia remembers your speed, volume and listening positions on this device. Turn off Remember Positions in Settings > Appearance > Playback to clear them. Video opens in your system player.

## Installers

Each [release](https://github.com/stokker-technologies/kastalia/releases) ships installers for
every desktop platform, plus a portable archive:

| Platform | Installers |
| --- | --- |
| Windows x86_64 | `-setup.exe` (NSIS, per user), `.msi`, portable `.zip` |
| macOS 11+ (Apple Silicon and Intel) | Universal `.dmg`, portable `.tar.gz` |
| Linux x86_64 and arm64 | `.deb`, `.rpm`, `.AppImage`, portable `.tar.gz` |

Linux audio output requires ALSA (`libasound2` or `libasound2t64` on Debian and Ubuntu,
`alsa-lib` on Fedora). Only AAC, M4A and MP4 audio need GStreamer at runtime.
Install `gstreamer1.0-plugins-good` and `gstreamer1.0-libav` on Debian or Ubuntu,
or `gstreamer1-plugins-good` and `gstreamer1-plugin-libav` on Fedora.
WAV PCM, MP3, FLAC, Ogg Vorbis and Ogg Opus work without GStreamer.

`SHA256SUMS` lists every file's digest, and each file carries a GitHub build provenance
attestation; see [SECURITY.md](../SECURITY.md#verifying-releases) to check a download.

### Updates

The app checks for new releases on launch and every hour, downloads and verifies them in the background, and installs them on restart or quit (the Windows setup, the macOS app and the AppImage; packages link to the download); Help > Check for Updates… asks at once. The feed is configurable for self-hosted builds ([docs/updates.md](updates.md)).
