# Showcase Graph

The graph `mise run dev` opens and `mise run screenshots` photographs. It is an outline folder: the
layout of a Logseq file graph (`pages/`, `journals/`), with block text in Kastalia's own markup, so
it reads and diffs as plain text.

- One file per page. `___` in a file name is a namespace `/`; a `title::` line names the page
  otherwise. Leading `key:: value` lines are page properties (`description`, `tags`, `favorite`,
  `tag:: true` for a tag's own page).
- Each `- ` bullet is a block; `key:: value` lines under it are its properties. `id::` gives a block
  the UUID that `((…))` references and `{{embed ((…))}}` embeds point at.
- Tasks use Logseq's syntax: `TODO`, `DOING`, `DONE`, `[#A]`, `SCHEDULED: <…>`, `DEADLINE: <…>`
  with repeaters such as `.+1w`, and `:LOGBOOK:` drawers of `CLOCK:` lines.
- Journal files are named by day. The dates are written as if today were 2026-12-17; seeding moves
  every date in the folder by the same number of days, so the newest journal is always today.
- `assets/` holds the pages' files: a station map and a PDF, both drawn for this graph. `sources/` holds
  what draws them; the command that rebuilds each is at the top of its source.

`python tools/scripts/showcase.py seed --reset` rebuilds the graph from this folder.
