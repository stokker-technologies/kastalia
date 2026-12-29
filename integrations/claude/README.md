# Kastalia for Claude

Claude works in the notes you have open in [Kastalia](https://github.com/stokker-technologies/kastalia), the
desktop outliner: it searches and reads your pages, journal and tasks, and writes new ones as blocks in your graph.
Its edits show in the app at once, and you can undo them without touching your own.

## Set It Up

1. Install [Kastalia](https://github.com/stokker-technologies/kastalia/releases/latest) 0.1.13 or later and open a
   graph.
2. Add this plugin in Claude, then start a new Claude Code session, or a Cowork session on your computer.
3. Ask Claude about your notes. Kastalia asks you once per graph before Claude's first edit.

In Claude's regular chat, plugins cannot reach programs on your computer. Connect that from Kastalia instead: **View >
Panels > Agent Edits > Connect Claude Desktop**.

## Try It

- "What did I write about the Delphi trip? Name the pages."
- "Add to today's journal that I called Mira about the station map, and link both pages."
- "Which tasks are due this week? Put the urgent ones first."
- "Make a page for the book I'm describing, tagged like my other books."

## If Claude Finds No Kastalia Tools

The plugin starts the installed program by its name, `kastalia`, so that name has to work in a terminal. The Windows
setup and the Linux packages see to it. Otherwise do this once, then quit and reopen Claude:

- **macOS:** `sudo mkdir -p /usr/local/bin && sudo ln -sf /Applications/Kastalia.app/Contents/MacOS/kastalia /usr/local/bin/kastalia`
- **Windows, portable or updated from an old version:** run `bin\kastalia.exe path add` in Kastalia's folder.
- **AppImage:** link it as `kastalia` in a folder on your `PATH`.

[Connecting an Agent](https://github.com/stokker-technologies/kastalia/blob/main/docs/agents.md) has more, and
[Issues](https://github.com/stokker-technologies/kastalia/issues) is the place for questions. Report a security
problem [privately](https://github.com/stokker-technologies/kastalia/security/advisories/new).

## What It Runs and Sends

The plugin holds one skill, which is text, and one local server, the command
`kastalia mcp --open --principal agent:claude`. That command talks only to the Kastalia app on the same computer. The
plugin downloads nothing, needs no account or key and collects no data.

What Claude reads from your notes becomes part of your conversation with Claude, as if you had typed it there.
Kastalia lists each of Claude's edits under **View > Panels > Agent Edits**, where Undo Last takes one back and
Stop Allowing ends its access to write.
