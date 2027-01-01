# Pages and Graphs

## Pages

Click the arrow beside a bullet to collapse or expand its children, and click a link to
open its page; `Shift`-click opens it in the right sidebar. Type a title in the sidebar
finder and press `Enter` to open or create that page. Star a page to pin it to Favorites.

The cog beside a page's title opens its Page Settings, also under View. General holds the title, aliases,
description and tags. Attributes holds properties of your own: give one a name, a type (Text, Number, Date,
Page or Checkbox) and a value under Add Attribute. [Queries](queries.md) and the filter lines find pages by them.

What you can write in a block is listed under [Syntax](syntax.md).

## Graphs

File > New Graph, Open Graph and Manage Graphs add, open and forget graphs. Use Publish in Graphs to link a
graph to another server. Each account's token stays in the system keychain. File > Import
[brings notes in](importing.md). File > Export writes pages as PDF or Markdown, and Graph as Markdown writes
the whole graph as a folder Logseq and Obsidian open.

People you share graphs with see the name under Settings > Profile, which is your computer's user name
until you set one. A new name also reaches the graphs you already share. Graphs that others shared with
you keep the name you joined them with.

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

## Where Graphs Live

Graphs live in the graph library, `%APPDATA%\Kastalia\graphs` on Windows and
`$XDG_DATA_HOME/kastalia/graphs` elsewhere, one folder per graph with its `graph.db` and
attachments. Pass a database path, `kastalia ./scratch.db`, or set
`KASTALIA_DB` to open another file without registering it.
