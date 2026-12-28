# Getting Started

## Install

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

## Write Your First Page

The first start opens a tour and asks where graphs should live. Stay local; a
[server](onboarding.md) can come later.

![A journal day with a task, inline math, a live block reference and an embed](screenshots/journals-light.png)

1. Press `Alt+1` for today's journal and type. `Enter` starts a new block, `Tab` and `Shift+Tab` indent
   and outdent it.
2. Type `[[` to link a page. A page that does not exist yet is created.
3. Start a block with `TODO ` to make it a [task](tasks.md). `Ctrl+Enter` moves it along.
4. Type `/` for everything else: math, diagrams, drawings, tables of [query](queries.md) results, files.
5. Press `Ctrl+K` to search pages, and `Ctrl+Shift+P` for every command.

On macOS, use `Cmd` where this says `Ctrl`. [Using Kastalia](usage.md#keyboard) lists every shortcut.

## Bring Your Notes

- **Logseq, database graph:** File > Import > Logseq DB Graph. Pages, tasks, references and files come
  along.
- **Logseq file graph, Obsidian vault or a folder of Markdown:** File > Import > Markdown Folder.
  A link with words of its own, `[[Rome|the city]]`, reads `the city ([[Rome]])`, and notes that share a
  name are titled by their folder too, such as `Work/Index`.

Importing changes nothing in the folder you import from. The status line says what came over and what did
not, such as Org files. Look through a few pages before you move over, and keep the original.

File > Export takes you back out, as Markdown, PDF or a [website](usage.md#websites).

## Next

- [Sync between devices](server.md) through a server you run.
- [Let an agent work in your graph](mcp.md), or [write a script](../sdk/python/README.md).
- [Print with your own template](pdf-templates.md).
