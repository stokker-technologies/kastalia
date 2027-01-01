# How Kastalia Works

Kastalia is a native app over a file you own. This page explains the ideas behind it: what a graph is made of,
what an edit is, and who may write.

## Pages and Blocks

A graph is made of pages, and a page of blocks that nest. Pages and blocks are the same kind of thing: both
have an id that never changes, ordered children and typed properties. A page adds a title, a block its text.
A journal is a page with a date.

Text carries the rest. `[[Page]]`, `#tag`, `@label` and formulas are written in it, in
[Typst's markup](syntax.md), and links are read out of the text rather than kept beside it. So a backlink can't
go stale, and renaming a page rewrites every link to it in one step.

What a page or block *is* follows from its properties. A `status` makes a block a [task](task-properties.md),
`template` makes it a template, and `parent` files a page under another. The same properties answer
[queries](queries.md), travel through sync and reach scripts, without a special case for each feature.

## Your Notes Are a File

Each graph is a folder with one SQLite file, `graph.db`, and its attached files. Pages, blocks, properties and
links are rows in plain tables with a [documented format](storage.md), so any SQLite tool can read them, also
while the app has the graph open. Files are stored by the hash of their content, so the same picture added
twice is kept once.

The app holds the graph in memory and writes behind you. A keystroke changes the graph at once; a separate
thread stores it. Typing and drawing never wait for the disk.

## Edits and Undo

Every change is an edit: typing, dragging a block, a script's call, an agent's rewrite. An edit is stored
whole or not at all, and enters a history that says who made it.

That *who* is a **principal**. You are one, and so is each agent and script. Undo belongs to a principal: yours
never takes back what an agent did, and an agent can never take back your work. Changes that arrive from
another device are not in your undo either.

## One Program Writes a Graph

Two programs writing one file would overwrite each other's work, so a graph has one writer at a time: the app
while it has the graph open, or `kastalia serve` without the app. Everyone else asks the writer, through the
[graph service](sdk.md) on your own computer.

```
 Rust SDK   ──┐
 Python SDK ──┼─ graph service ──▶ the app, or kastalia serve ──▶ graph.db
 Agents     ──┘
```

An edit from a script therefore shows in the open window at once, has its own undo, and is checked by the same
rules as yours. A program finds the writer through a small file beside the graph, which holds its address and a
secret token. Agents that are paired with the app also need [your permission](agents.md#allow-its-edits) before
their first edit.

## What Runs Apart

Diagrams and Typst code are programs, and a program can loop forever or crash. Kastalia draws them in helper
processes with a time limit. Typst helpers also have a memory limit and no access to the network. When one
fails you see an error in its block, and the app goes on. What was drawn is cached, so scrolling past a diagram
again doesn't draw it again.

## Sync Is Optional

Nothing above needs a server or an account. When you add one, each device still keeps the whole graph and works
offline, and the server passes on changes it cannot read. [Sync and Encryption](sync-and-encryption.md) explains
how devices agree and who holds which key.
