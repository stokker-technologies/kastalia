# Using Kastalia

## Keyboard

| Key | Action |
| --- | --- |
| `Enter` | Split the block at the cursor; inside a ```` ``` ```` fence, start a new line |
| `/` | Open the slash commands; type to filter, `Up` / `Down` to pick, `Enter` or `Tab` to insert, `Escape` to close |
| `Tab` / `Shift+Tab` | Indent / outdent the block |
| `Alt+Shift+Up` / `Alt+Shift+Down` | Move the block among its siblings |
| `Ctrl+Shift+T` | Insert the current recording time at the caret, even when paused |
| `Ctrl+Shift+A` | Add files at the caret; dropping files on a block adds them after its text |
| `Up` / `Down` | Edit the previous / next visible block |
| Click a bullet, or `Alt+.` / `Alt+,` | Zoom into the block / step back out; View > Collapse All Blocks / Expand All Blocks fold the whole page |
| `Ctrl+Up` / `Ctrl+Down` | Fold / unfold the edited or selected blocks |
| `Backspace` at the start | Merge the block into the one above |
| `Escape` | Stop editing |
| Click with the Line or Arrow tool | Draw a curve point by point in a drawing: each click adds a point, `Enter` or a double click ends it, `Backspace` takes back the last point, `Escape` drops it; a drag draws a straight one |
| `Ctrl+Z` / `Ctrl+Shift+Z` or `Ctrl+Y` | Undo / redo |
| `Alt+1` … `Alt+5` | Go to Journals, Pages, Tags, Properties or Graph View |
| `Ctrl+Alt+B` | Show or hide the right sidebar |
| `Ctrl+,` (`Cmd+,` on macOS) | Settings; Appearance has Open Settings File, and a change saved in that file applies at once. The app keeps every value there when it saves a setting itself, but not your comments or layout |
| `Ctrl+Q` (`Cmd+Q` on macOS) | Quit |
| `Ctrl+K` or `Ctrl+P` | Search pages |
| `Ctrl+Shift+P` | Command palette: every command that can run now, with its shortcut, and every page of Settings; `Escape` returns to where you were. Also in Help |
| `Ctrl+F` / `Ctrl+Alt+F` | Find / find and replace in the page, also in Edit; `Ctrl+F` finds in the PDF or book you are reading; `Enter` / `Shift+Enter` or `F3` / `Shift+F3` step through matches, `Alt+C` / `Alt+W` / `Alt+R` toggle Match Case / Whole Word / Regular Expression, `Ctrl+Alt+Enter` replaces all |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Increase / decrease / reset text size, also in View and Settings |
| `F11` (`Ctrl+Cmd+F` on macOS) | Full screen, also View > Full Screen |
| `Alt+←` / `Alt+→` (or `Ctrl+[` / `Ctrl+]`, mouse back/forward) | Back / forward through the views you opened |
| `Ctrl+/` | Keyboard Shortcuts sheet, also in Help |

![The command palette, with every view under Go and its shortcut](screenshots/commands-light.png)

Keybindings are editable: the config folder's `keybindings/default.toml` lists the shipped ones, a
mix of Logseq and VS Code conventions, and a binding in `keybindings/user.toml` replaces the same
keys, however they are written (`ctrl-k` replaces `secondary-k` on Windows; `""` turns one off). `secondary` means Ctrl on Windows and Linux and Cmd on macOS. Restart
after editing; a binding that cannot be read is named in the status bar. Web addresses written in a
block (`https://…`) are links that open in the browser.

With audio enabled, the `[Editor]` binding `"secondary-shift-t" = "InsertTimestamp"` runs
Edit > Insert Timestamp. It replaces selected text with a call such as `#time(1:40)`.
If the nearest enclosing or preceding recording is different, the call names the loaded
block explicitly. Code, raw text and math get just the time.

## Pages and Graphs

Import a Logseq DB graph from File > Import > Logseq DB Graph, and a Logseq file graph, an Obsidian
vault or any folder of Markdown notes from File > Import > Markdown Folder. File > Export writes pages
as PDF or Markdown, and Graph as Markdown writes the whole graph as a folder Logseq and Obsidian
open. Public Pages as Website writes a [website](#websites). File > New Graph, Open Graph and Manage Graphs add, open and forget graphs. Use Publish in Graphs to link a graph to another server.
Each account's token stays in the system keychain.

People you share graphs with see the name under Settings > Profile, which is your computer's user name
until you set one. A new name also reaches the graphs you already share. Graphs that others shared with
you keep the name you joined them with.

Click the arrow beside a bullet to collapse or expand its children, and click a link to
open its page; `Shift`-click opens it in the right sidebar. Type a title in the sidebar
finder and press `Enter` to open or create that page. Add a page property as `key: value`
under its title, and star a page to pin it to Favorites.

## Backups

File > Backups > Back Up Graph saves the open graph with all its attached files as one
`.kastalia-backup` file, wherever you choose, such as another disk. Restore From Backup opens one as a
new graph and leaves the others alone. The file is not encrypted, so keep it somewhere private.

Kastalia also backs up the open graph every hour while it changes, and every graph
[before an update](updates.md#backups-before-an-update). Those stay in each graph's `backups` folder
(Show Backups Folder) and hold the text but not the attached files, which a restore takes from the graph
while it is still there.

## Websites

File > Export > Public Pages as Website writes a folder of HTML files with an index, search and links
between pages. Put the folder on any web host, or open `index.html` from disk.

Only public pages are in it, and every graph starts with all pages private. Public on Website in a
page's menu makes one page public. Settings > Graphs > Pages on Websites makes every page of the open
graph public, journals included, and the same menu then keeps single pages private. A page stores its
own choice as the attribute `public`.

Nothing of a private page is written: links to it are plain text with the words typed, references to
its blocks read Private Block, and embeds of it are left out. Query blocks are left out too. Exporting
to the same folder again removes pages that are no longer public, but a copy on a web host stays until
you replace it there.

## Graph View

Every page is a circle, and lines join pages that link to each other, a page and its tags, and a page
and the page it is filed under. Scroll to zoom, drag to move and press Fit to see everything. Click a
circle to open its page, or `Shift`-click to open it in the right sidebar.

Hover a circle and its lines light up like nerves, fainter with each step, up to three steps away.

The filter line above narrows the graph as in All Pages: `#book`, `not #archived`,
`namespace: Projects`, `rating >= 4` or words from titles. The switches show or hide what every graph
has: journal days (off at first), tags and pages without links. Right-click a circle to hide the page
or its namespace, which adds a term such as `not namespace = [[Projects]]` to the line; take it out to
show them again. Each graph remembers its filters on this device.

## Recordings

Play audio in a file block, seek, adjust speed and volume, and keep listening while browsing other
pages. Drag to preview a time and release to seek. Arrow keys on the focused sliders move five
seconds or adjust volume by five percentage points. Click the name in the bottom player to return to
the block. Click a timestamp to play from that point. Kastalia remembers your speed, volume and
listening positions on this device. Turn off Remember Positions in Settings > Appearance > Playback
to clear them. Video opens in your system player.

Linux audio output requires ALSA (`libasound2` or `libasound2t64` on Debian and Ubuntu,
`alsa-lib` on Fedora). Only AAC, M4A and MP4 audio need GStreamer at runtime.
Install `gstreamer1.0-plugins-good` and `gstreamer1.0-libav` on Debian or Ubuntu,
or `gstreamer1-plugins-good` and `gstreamer1-plugin-libav` on Fedora.
WAV PCM, MP3, FLAC, Ogg Vorbis and Ogg Opus work without GStreamer.

## Themes

The theme button at the bottom of the sidebar, or View > Theme, cycles System, Light, Dark
and your own themes. Put TOML or JSON files in the `themes` folder of the config directory
(`%APPDATA%\Kastalia\themes` on Windows); copy `example.toml.sample` there to start.

The installed look lives in the [organization pack](architecture.md#organization-pack), the
`organization` folder beside the app: its name, logos, fonts, and the themes everyone on that install
gets. Reinstalling or updating restores the shipped files, so keep personal themes in the config folder.

## Files

Graphs live in the graph library, `%APPDATA%\Kastalia\graphs` on Windows and
`$XDG_DATA_HOME/kastalia/graphs` elsewhere, one folder per graph with its `graph.db` and
attachments. Pass a database path, `kastalia ./scratch.db`, or set
`KASTALIA_DB` to open another file without registering it.
