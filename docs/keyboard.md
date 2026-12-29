# Keyboard Shortcuts

On macOS, use `Cmd` where this says `Ctrl`.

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

## Changing Them

Keybindings are editable: the config folder's `keybindings/default.toml` lists the shipped ones, a
mix of Logseq and VS Code conventions, and a binding in `keybindings/user.toml` replaces the same
keys, however they are written (`ctrl-k` replaces `secondary-k` on Windows; `""` turns one off). `secondary` means Ctrl on Windows and Linux and Cmd on macOS. Restart
after editing; a binding that cannot be read is named in the status bar. Web addresses written in a
block (`https://…`) are links that open in the browser.

With audio enabled, the `[Editor]` binding `"secondary-shift-t" = "InsertTimestamp"` runs
Edit > Insert Timestamp. It replaces selected text with a call such as `#time(1:40)`.
If the nearest enclosing or preceding recording is different, the call names the loaded
block explicitly. Code, raw text and math get just the time.
