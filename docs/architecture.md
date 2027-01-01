# Architecture

These notes are for people who work on the code. [How Kastalia Works](how-kastalia-works.md) is the public
explanation.

Kastalia is twenty-eight crates with dependencies pointing down the list, plus the client and plugin SDKs in `sdk/`.

| Crate | Owns |
| --- | --- |
| `kastalia-protocol` | Protobuf messages for the evolving parts of the format (property values and the change log), the gRPC graph service and plugin contracts |
| `kastalia-crypto` | End-to-end encryption primitives: account, device and graph keys, the Recovery Phrase, the code exchange between devices, member lists, sealed envelopes, chunked encrypted blobs and signatures ([sync.md](sync.md#end-to-end-encryption)) |
| `kastalia-domain` | The `Graph` of nodes, the inline markup parser and the `Edit` transaction |
| `kastalia-storage` | The SQLite schema, its migrations and the `Store` that mirrors the graph |
| `kastalia-blobs` | Content-addressed stores for attached files' bytes: a local folder, or an S3 bucket behind the `s3` feature |
| `kastalia-media` | Local audio decoding, mixing, resampling and device output |
| `kastalia-pdf` | PDF document workers, window rendering, bookmarks, positioned text, selection and search |
| `kastalia-epub` | Reflowable EPUB books, canonical chapter text, styled blocks, resources, navigation and search |
| `kastalia-voice` | [Speech synthesis and translation](voice-engines.md), Google Cloud providers, the device clip cache and in-memory translations |
| `kastalia-bibliography` | Hayagriva YAML, BibLaTeX import, source drafts, CSL citations and Typst citation selection |
| `kastalia-typst` | Typst project paths, portable file policy, bounded overlays, fingerprints, editor launch and directory watches |
| `kastalia-spell` | Spell checking: which words of a block are prose, Hunspell dictionaries read with spellbook (English bundled, others downloaded on request), guesses, autocorrect and the personal word list |
| `kastalia-math` | Typesetting `$math$` formulas with Typst into cached coverage masks, with the bundled New Computer Modern Math font |
| `kastalia-ink` | ```` ```drawing ```` blocks and image annotations: the stroke, shape and text box format, pressure-aware outlines, text layout, erasing, PNG and SVG |
| `kastalia-export` | Writing a page as a Typst document and exporting it to PDF or PDF/A-2b with bundled fonts, and writing pages as Markdown or as a website |
| `kastalia-registry` | The graph list and graph folders: names, paths, the default graph, optional remotes with secrets in the system keychain, moving and trashing graphs, and the servers the organization's policy allows |
| `kastalia-runtime` | The `Workspace`, which composes Harmos managed state with the store and the blob store |
| `kastalia-diagram` | D2 diagrams for ```` ```d2 ```` blocks: drawn to themed SVG in a worker process, cached, and turned into images |
| `kastalia-worker` | Running D2 and Typst in helper processes: one request and answer over pipes, the time limit, and the allocator that enforces a memory limit |
| `kastalia-import` | Readers for other outliners' graphs, starting with Logseq DB graphs, and the neutral outline they read into |
| `kastalia-transport` | Peer transport for graph sync over iroh |
| `kastalia-engine` | The call-level `Graph` API over a workspace, the gRPC `GraphServer` and its host queue, and, with the `export` feature, exporting pages |
| `kastalia-plugins` | Plugin manifests and, with the optional `runtime` feature, local packages, device grants and Harmos guests ([plugins](plugins.md)) |
| `kastalia-server` | The sync server: accounts whose keys stay on their devices, device tokens, signed member lists, and graphs hosted per account over gRPC and gRPC-Web ([server.md](server.md)) |
| `kastalia-mcp` | MCP tools and page resources for agents, as a client of the graph service: stdio and streamable HTTP servers, and `AgentRoutes`, the `/mcp` route the app's embedded server mounts with a token per agent |
| `kastalia-cli` | The `kastalia` command line: `serve`, `mcp`, `export`, `import` and `graphs`, and finding the graph a command names, on this device or on a server it is signed in to ([Command Line](cli.md)) |
| `kastalia-update` | Self-update: the signed release feed, minisign checks while downloading, telling installs apart and replacing the app in place ([Updates](updates.md)) |
| `kastalia-update-helper` | The separate executable that applies an update |
| `kastalia-gui` | The `kastalia` binary: GPUI views, themes and settings, and no graph state of its own |

## Desktop plugins

The default build parses manifests. Enabling `kastalia-plugins/runtime` brings in
Harmos guest hosting and Wasmtime. The GUI enables this feature.
Each open graph has a dedicated executor and a registry under the app data
directory partitioned by both local graph registration and graph id. Each enabled
package has its own minimal Harmos application because every guest publishes the
same command operation. Its entry manager uses a private in-memory catalog and a
local directory per snapshot. Kastalia restores the approved bytes and enablement
on reopen. The workspace, graph database and undo stacks are independent of this
lifecycle. The engine exposes package-scoped block properties for authenticated plugin jobs.
Only the host supplies the package and device. The engine checks the package
against the graph principal. The workspace validates all members and the
expected revision before committing one batch under `plugin:<package-id>`.

Graph preferences reuse the hidden project page and reserved property members.
The domain constructs keys and the workspace commits the person's choices as
`local`. The first edit may also create the page. Only the value participates
in compensation, so undo preserves files and other preferences. At activation a read-only
handle to Harmos managed state supplies declared values. At command admission
the host captures a fresh snapshot through the workspace queue. The plugin crate
validates those values and projects them into each guest's own Harmos manager.
Credentials use the registry keychain and stay outside the graph.

The GUI owns one engine queue per open workspace. It can also attach that
queue to the embedded server. Plugin calls use a separate trusted job origin
and bypass agent prompts. The owner checks the workspace instance, graph id
and live activation before applying a job. The plugin host checks permissions
at admission and dequeue. Attachment reads, JSON POSTs and note evaluation run
outside the GUI thread. The desktop Anki evaluator shares the outline's Typst
worker cache and takes one project snapshot per batch. See
[host operations](plugins.md#calling-the-open-graph).

## Audio

The default `media` feature gives each outliner window a `MediaPlayer` entity. The file
block and the compact bar share one stream. Controls subscribe to playback events and
refresh the active clock every 100 ms while playing. The outline only needs a redraw
when a probe completes or a file error needs a card. At most two background probes run
per window, with results cached by blob hash. Video uses only the duration, when available.

A player sits under the text of the block that holds the recording. A drag previews the time in both
players and seeks once on release. Losing the view or window focus cancels the preview.
Focused sliders move by five seconds or five percentage points with the arrow keys.
At the end, the clock shows the duration. Replay and later visits start at zero.

Changing pages leaves playback alone. Switching graphs, deleting the block, changing
its source or closing the player drops the stream. A timestamp hit carries milliseconds
and an optional block id. On activation the outliner resolves it with `recording::bind`
from the displayed block's source page, including inside an embed. It seeks the active
stream or opens one at that time without navigating or committing the editor.

The Editor command `InsertTimestamp` (Ctrl+Shift+T or Cmd+Shift+T) and `/timestamp` use
the input's typing history. They round down to seconds and add a block reference when
implicit binding would pick a different recording or none. Fences, raw text and math
receive a plain time. Without `media`, recordings show only as file cards, timestamps
are styled text and the keyboard and menu command is absent.

The optional `[playback]` table in `settings.toml` holds volume (0–1), speed (0.5–3)
and `remember_positions` (on by default). The windows share up to 500 resume points
in `positions.json` under the data directory, newest first, as blob hashes and milliseconds.
A background task writes each snapshot after the previous one and atomically replaces the
file. Playback saves about every 15 seconds, on pause, on closing or replacing a stream
and at quit. The first and last five seconds and completed recordings are forgotten.
Turning off Remember Positions removes the file. Playback state stays out of graph edits,
undo history and sync.

`kastalia-media` reads a local file incrementally. It knows nothing about graphs, storage,
Harmos or GPUI. A blob has no extension, so the reader examines the bytes. Symphonia decodes
WAV PCM, MP3, FLAC and Ogg Vorbis, with libopus for Ogg Opus. AAC and MP4 stay disabled
in Symphonia. ADTS AAC and the audio track of M4A and MP4 use Media Foundation on Windows,
AudioToolbox on macOS and the system GStreamer on Linux. Windows loads Media Foundation from the
system directory at runtime. Linux loads GStreamer at runtime and waits up to five seconds
for each sample. Missing libraries or decoders leave the bundled formats available. Errors
name AAC for ADTS and MP4 audio for M4A and MP4, where the codec may vary.

A recording yields interleaved floats with the position of the first frame. A seek decodes
from the landing point and drops frames before the requested sample. If the decoder
refuses a nonzero target or lands beyond the audio, the worker rewinds and decodes
forward, checking for stop and newer seeks between packets. A seek past the available
audio reports the actual end even when the declared duration is longer. An undecodable
packet contributes silence for its valid frames so later timestamps stay aligned.
A run of 64 failures ends decoding.

Playback starts paused. A worker mixes to stereo and uses rubato’s windowed sinc filter
when converting sample rates to prevent aliasing. At speeds from 0.5× to 3× it preserves
pitch with Signalsmith Stretch, bypassing it at 1×. The worker keeps the lookahead for
a speed change, primes the processor at the new cursor and flushes the tail at EOF.
A short recording gets silent padding only inside the processor.

The lock-free ring holds 125 ms of stereo frames. Each carries its media time at the end
of the frame, speed and seek generation. The callback discards stale generations, squares
the volume slider for finer control at low levels and ramps gain over five milliseconds.
On a seek or underrun it fades out the last sample before fading in fresh audio.
The held sample does not advance the clock. The callback publishes the delivered frame
count and a deadline from CPAL’s playback timestamp.
The clock uses up to half a second of frame history to subtract output latency across
speed changes. A monotonic timer advances it between callbacks up to the delivered audio.
Pause freezes the reading. After two seconds paused the worker asks the device to pause
and blocks on its command channel. A device that refuses keeps running silently.
The worker tries again only after playback resumes. During playback it waits up to 20 ms
when the ring is full.

Call `Player::take_events` once and wait on `recv` on a background thread. Forward
`Ready`, `Ended` and `Failed` to the window. During playback read `Player::position`
on animation frames or share a `Clock` from `Player::clock` across threads. The session
survives the end for seeking or replay. After device failure use `Player::open_at` with
the saved position, speed and volume. Dropping the handle signals the worker to close
its stream and returns immediately, even during a slow open.

## Graph

Pages and blocks are both `Node`s. A page has a title, a block has content, and both
have ordered children, a collapsed flag and typed properties. Journal pages carry a
`YYYYMMDD` key. Node ids are UUIDv7. References are parsed from block content, so
backlinks are derived, not stored as edits.

A file is an inline element of a block's text: one `#file("blob:<sha-256>", name: …, size: …)` call
that says everything about it (`kastalia_domain::file_block`, [storage](storage.md#inline-markup)). Adding
one stores the bytes in the blob store first, on a worker so the window stays free however large it is
(`kastalia-gui`'s `adding`), then edits the text, so splitting, joining, copying
and pasting text move its files with nothing else to keep in step. A block shows its files in place
as cards, and its pictures and players under the text; the editor holds each call as one unit that
the caret passes and Backspace removes whole. Annotating or captioning an image changes only the
text and leaves the blob intact. The media type, or the file name's extension when that is missing or
generic, identifies a recording.

A node can also carry file rows: those of a page or the Typst project, of a block whose text takes no
files, such as code, and any the graph service attached. `file_block::text` reads a block's rows, and
the `file` fences written before files were inline, as the text they stand for, so every reader sees
one form. `Workspace::upgrade_files` rewrites a graph's rows and fences in its text once, after a
backup, and `Workspace::inline_files` does so for one block before its text is edited.

A named page can be filed under another through its `parent` page property, which
`kastalia_domain::namespace` reads as a tree for All Pages, the toolbar's breadcrumb and a
page's Child Pages section. A page stores only its own name; `Graph::page_title` builds its title,
`Projects/Acme`, from the chain above it, and `Graph::find_page` and the index look pages up by that
title. Opening a slash title creates the missing pages above it in one `ArrangePages` edit,
`Workspace::rename_page` renames and moves, and `Workspace::arrange_namespaces` gives the pages of
older graphs and imports their own names ([storage](storage.md#page-namespaces)).

A page answers to other names through its `alias` property, `alias: JS, ECMAScript`
(`kastalia_domain::alias`). `Graph::find_page` and the index fall back to an alias when no page has
the title, so a link, an embed, the search palette, `[[` completion and the graph view all reach the
page, and its linked references and reference count include links written with an alias. A page's
own title always wins over another page's alias. Markdown import reads Logseq's `alias::` and
Obsidian's `aliases` into it.

`kastalia_domain::restructure` reshapes pages as one `Patch` of plain operations each, so one undo
takes it back and sync sees ordinary moves. Turn Into Page (a bullet's menu, Edit > Turn Block Into
Page) makes the page the block's text names, or uses the existing one, moves the block's children to
the end of it and leaves the block as a link to it. Merge Into Page… (the page menu) moves a page's
blocks to the end of another page, adds its title and aliases to that page's aliases so links keep
arriving, and deletes it. An empty block alone on the receiving page gives way to the moved blocks.

## Metadata

Pages and blocks describe themselves in the shape Harmos' `Metadata` and dokime use, so All Pages,
queries, the SDKs and MCP sort and filter the same fields (`kastalia_domain::metadata`):

| Field | Page | Block |
| --- | --- | --- |
| identity | the UUID | the UUID |
| `identifier` | readable, from the title: `projects/kastalia-v2`, a journal's `2026-12-16` | none |
| `label` | the title | none: the text is the label |
| `description` | the `description` property | none |
| `tags` | the `tags` property's members | the `tags` property's members, then the `#tags` in its text |
| `attributes` | other visible properties | other visible properties |
| `created_at` / `updated_at` | the node row's times; `updated_at` counts the page's blocks | the node row's times |

The domain reserves the `plugin` key and its members. Generic edits, including imports
and paste, cannot write or delete them. `Node::visible_properties` omits them from
ordinary views, engine snapshots, copies and exports. The metadata index and SQLite
query views also exclude them from filters, sorting and suggestions. Moves preserve
the original node and its values. Full graph snapshots and sync retain all members.

Description and tags are ordinary properties, so they undo, sync, import and migrate like any
other and need no schema change. Times live in SQLite, not in the graph, so every replica applies
the same operations; the store keeps them in memory beside its mirror and rolls block writes up to
their page. `Graph::query` selects pages or blocks by tags (all must match), attribute conditions
(present, or equal ignoring case; a page link also matches its page's title) and time bounds, and
sorts by label, a time or an attribute (numbers numerically, missing values last). The workspace's
`metadata` and `query` supply the times. All Pages reads its filter line in the one-line form of
the [query language](queries.md) (`#tag`, `key: value`, `key:`, `rating >= 4`, title words), lists
the pages it selects, shows each property it names as a column, and sorts by a click on Title, Updated,
Created or a property column, showing the namespace tree only while no filter or sort is set; the page header shows the description and the page's tags, and the
property line takes `tags: a, b` and `description: …`.

## Markup

`kastalia_domain::markup` tokenizes block text into styled runs: Typst's `*strong*`,
`_emph_`, `` `raw` `` and `$math$`, `[[Page]]` links, `#tag` / `#tag("Multi Word")` tags, template
variables (`#today`, `#page.title`), and
Typst function calls, a name directly followed by `[` or `(`. Strike, underline, highlight,
coloured text, links, quotes and sub and superscripts are read into run styles. A valid
`#time(12:34)` or `#time(12:34, <label>)` becomes a timestamp with a millisecond position and
an optional block target (`markup::Target`, a label or, in older text, an id). The app and PDF show its compact label. Markdown keeps the call as written.
The explicit target is a block reference for backlinks, import and export. Any other call
is a `Typst` run of its source, which the app typesets in the sandbox (see [Math](#math)). A
block opening with `= ` is a heading and with `+ ` a numbered item (`markup::prefix`). `\#`
writes a literal hash. [Storage](storage.md#inline-markup) lists the forms and explains the choice.

Blocks reference other blocks as Typst references labelled elements: a referenced block carries a
readable label in its `label` property (`kastalia_domain::label`), `@label` shows its text
(`Graph::ref_text`) and `@label[text]` the text given, and a block whose whole text is
`#embed(<label>)` or `#embed("Page")` shows the block with its children, or the page's blocks, in
place. A page embed is a link, so renames rewrite it, and a block embed counts as a reference to its
block. The label is made from the block's words the first time it is referenced (`label::ensure`,
`Workspace::ensure_label`: the app's Copy Reference, `((` completion and timestamps) and renaming it
rewrites the references (`Workspace::rename_label`). The parser only reads names; the `Index` maps
labels to blocks (lowest id wins on a clash, `label_shadowed` marks the other) and keeps the blocks
referencing each block by label or by an older `((id))` (`block_referrers`), which the app shows as
a count beside the block and the graph service lists as `ListBlockReferences`. References are text,
so they undo, sync and import like any other edit. `label::to_labels` converts id references to
labels: once on opening an older graph (`Workspace::upgrade_block_refs`, after a backup) and after
imports, which first rewrite Logseq's `((uuid))` and its database's block links to the imported
blocks' ids. Markdown export writes the ids back (`label::to_ids`) with `id::` on referenced blocks
so Logseq finds them, and PDF export writes the referenced text and the embedded blocks.

A block whose text opens with ```` ``` ```` is a fenced raw block, as Typst writes them:
`markup::fence` reads its language from the first line and its body up to a closing fence,
and `parse` returns the body as one raw run, so a fence holds no references. Fences stay
ordinary block text, so they reach undo, SQLite, sync and import like any other text.

## Diagrams

`kastalia-diagram` draws ```` ```d2 ```` blocks with d2-rs, a pure-Rust port of D2 under the
MPL-2.0, used unmodified (its notice ships in `assets/licenses`). Some d2-rs failures end the
process instead of returning an error, so the app never runs it in its own process: `Diagrams`
starts the app's own executable with `--render-d2` as a worker, passes the source and theme as
JSON, and reads back SVG or the reason the source does not compile. A worker that crashes or
runs past ten seconds is a failed diagram, not a failed app. The worker parses and compiles the
source first, so mistakes come back as messages with line numbers.

The SVG takes its colours from the app's palette through D2's theme overrides, so diagrams
follow the light, dark and custom themes. Answers are cached in memory and as files in the cache
folder (`%LOCALAPPDATA%\Kastalia\Cache\diagrams`, `$XDG_CACHE_HOME/kastalia/diagrams` or
`KASTALIA_CACHE`), keyed by a SHA-256 of the renderer, the source and the theme, and drawn images
are kept per window scale. The GUI asks for diagrams off the UI thread, at most four at a time,
and draws a placeholder until one is ready, so typing and scrolling never wait for D2. Drawing a
small diagram takes about 1.4 ms and a 30-node one about 6 ms in the worker; a worker start adds
about 15 ms, and turning the SVG into a HiDPI image 10 to 130 ms; a cached diagram costs a lookup.
`mise run bench` measures these in the `diagram` group.

A diagram's settings live in its own source, as D2 spells them: the layout engine (Dagre, ELK or
TALA), theme and sketch style in `vars: { d2-config: { ... } }` and the flow in a top-level
`direction`, so they travel with the block and every change is an edit of its text. Settings the
source names win over the app's: a named theme replaces the palette's colours, its overrides are
laid over them, and sketches are labelled in D2's hand-drawn face. `kastalia_diagram::config`
reads and rewrites these entries on the text alone, without running D2 in the app's process,
and `kastalia_diagram::starter` holds the syntax guide the code box's Help shows. The code box's
toolbar never writes into the source: what D2 can say is written in D2, and the bar holds only what
the code cannot, such as Export and Done.

Diagrams, drawings, images and players fill the width of their column. A diagram or an image is enlarged to
at most `layout::MAX_GROWTH` times its own size and about the height of the window (`figure::widest`), and
PDF export follows the same limits with the height of the page. On an exported website drawings fill the
column, and diagrams and images are centred at their own size. An empty drawing's canvas takes the column's width when it
is first drawn on, so the tools draw at their own size. The `align` property that placed figures in
versions up to 0.1.11 is ignored and hidden.

## Drawings

`kastalia-ink` reads and writes ```` ```drawing ```` blocks. A drawing stays block text: a `size`
line with the canvas size in logical pixels, then one line per item. A stroke has its tool (`pen` or
`highlighter`), a colour name (`ink`, `red`, `blue`, `green`, `amber`), its width and its points as
`x,y,pressure`. Colours are names so drawings follow the theme; exports use the light colours.
`outline` turns a stroke into one filled shape (points eased toward their neighbours, offset by a
radius that follows the pressure, round ends, filled non-zero), and the app's paths, `png` and
`svg` all fill that same shape, so screen, clipboard and paper match.

In the app a drawing at rest is painted from its outlines as GPUI paths, cached per text, with the
hover Copy button (a PNG at twice the canvas size on the page background) and a right-click menu
(Copy Image, Edit Source, Delete). A click opens it for drawing, with the pen, highlighter and
eraser, five colours, Undo and Done centred above it and a grip below that changes its height. Each
finished stroke, erase gesture or resize is one `EditBlock`, so undo takes back one stroke and the
op log and SQLite see one change per stroke; while the pointer moves only the stroke in progress
grows. The eraser removes whole strokes and shapes.

A shape is a line such as `arrow red 2.5 10,10 90,50`: `rectangle`, `ellipse`, `line` or `arrow`, its
colour, its width and the two points it was dragged between. `Item::contours` gives the polygons
that fill it, as `outline` does for a stroke, so shapes take the same path to the screen, PNG, SVG
and PDF. Shift while drawing keeps a shape even (`ShapeKind::constrain`), and choosing a colour
colours the selected item.

Whatever the select tool picks has the same frame with eight handles, one on each corner and side.
`Item::resized` gives the item a drag of one leaves, always from the item as it was when the drag
started. The corners of a picture or a stroke keep its proportions and the sides stretch it; a shape
goes any way, or keeps its proportions with Shift; a text box keeps its text size and wraps its text
anew. A line or an arrow has a handle on each of its points instead.

A line or arrow can have more than two points, such as `arrow red 2.5 10,10 50,60 90,50`: it is then a
smooth curve through all of them (`curve`, a centripetal Catmull-Rom spline as Bezier pieces), with a
handle at each. A drag draws a straight one; a click starts one point by point (`Sketch::placing`):
its end follows the pointer, each click adds a point, Backspace or Undo takes the last one back, Enter
or a double click ends it and Escape drops it. It is one `EditBlock` when it ends, and leaving the
drawing or choosing another tool ends it at the last point clicked. Versions before this skip such a
line, as they do any line they cannot read.

A text box is a line such as `text red 16 10,10 200 "The spring"`: its colour, text size, top left
corner, width and text, with escapes that keep it on one line and inside the fence. `TextBox::lines`
wraps it with the bundled Roboto by the rule of gpui-kit's text fields, so the app, which paints those
lines with its own text system, and the PNG, SVG and PDF exports, which fill glyph outlines and need
no font, break them alike. A character Roboto lacks, such as a Greek letter, comes from an installed
font, so it can look different on another machine. The text tool types in place in a field over the
canvas; ending it stores one edit.

A text box can be formatted and aligned, as in
`text red 16 10,10 200x80 center middle "The " bold italic "spring"`: a least height after the width,
`center` or `right`, `middle` or `bottom`, and before each quoted part its marks (`bold`, `italic`,
`underline`, `strike`). A plain text box is written as before; a version that does not know the new
words skips the line. `TextBox` measures each part in the face it is drawn in and places the lines
(`text_top`, `indent`), for the app and the exports alike. gpui-kit's fields do
not align text of several lines, so while a box is typed in its field is laid out but not shown: it
takes the keys and keeps the text, its undo steps and the selection, and the app paints the box as at
rest, with the selection and the caret in it. `TextBox::retype` carries the marks through each change
of the field's text.

Expand opens the drawing as a whiteboard: the window goes full screen (and back on exit, unless
it was full screen already) and the whole board is an infinite canvas on a dot grid. The strokes are
fitted to the board, no larger than their own size, and fitted again when the board changes size until the pointer
first pans, zooms or draws. Strokes may go anywhere; on release the stored canvas grows to hold
them (`Drawing::grow_to_fit`, shifting strokes right or down when they pass the left or top edge)
while the view shifts with them, so nothing moves on screen and the block shows the whole drawing.
The board adds the hand tool and zoom out, zoom in, Fit, which fills the board with the content at any
size, and Exit. The middle button, or the left one
with the hand, pans; the wheel zooms around the pointer and pans with Shift or Ctrl (Cmd on macOS),
the same on a diagram's and an image's full-screen board (`board`, `image_board`). The view
lives in a cell the canvas paints from, so panning and zooming repaint without rendering the page
again. Escape closes the board, then the drawing.

The same tools annotate an image (`annotate`): Annotate, on an image's hover tools, right-click menu
and full-screen board, opens it on the board with the pen, highlighter, eraser and select tool. The
image's bytes are never changed. What is drawn is written into the image's call in the block's
text as its `drawing` (`file_block::annotate`), a `size` line with the image's size in
pixels and the same item lines a drawing has, so a stroke is one `EditBlock` and sits in the same
place at every size the image is shown. The `size` stays the image's; notes may lie beside
it, at places outside that size, and `Drawing::frame` is what then shows: the image and the space
around it that holds them. Colours are the fixed light ones in every theme, since the image does not
follow the theme, except that black ink beside the image takes the theme's ink; exports put white
paper there. The annotations are painted over the image in the page, on its board and in PDF export; Copy
Image and Export give the annotated image (`Drawing::over`), Open, Download and the Markdown export
the original file.

Pictures go on drawings with the secondary key and V (the clipboard's image) or Insert Image. The
bytes go to the blob store first, and the drawing gains an `image blob:<hash> x y w h` line in the
same edit as any stroke, so undo takes a picture back and sync carries it as text. The lines of a
drawing are its stacking order, bottom first, and new pictures and strokes go on top; drawings from
before stacking order wrote every picture first, so they still show their pictures under the
strokes. The select tool picks a picture or a stroke: it moves either, and resizes a picture from
its corner, keeping its shape. Page Up and Page Down bring the selection forward or send it
backward past the nearest item it overlaps, Home and End bring it to the front or send it to the
back (Inkscape's keys), and a right-click selects what it is on and offers the same four moves and
Delete. Delete or the toolbar's Delete removes the selected item. Each move, resize, restack or
removal is one edit. `blob:` words in block text count as references for blob collection
(`markup::blob_refs`), so a picture's bytes stay as long as a drawing names them. The app decodes a
picture once per blob, at most 2048 pixels on a side; Copy Image and PDF export draw the original
bytes in stacking order, PDF placing each picture and each run of strokes between pictures (one SVG)
in turn. GPUI does not deliver pen pressure yet, so a pen draws as
a mouse and the width follows the speed; points keep a pressure value so real pressure can replace
the estimate. Two people drawing in the same block at once conflict like text edits until sync
merges strokes as a set. PDF export places each drawing as vector SVG. Reading a 200-stroke
drawing takes about 0.9 ms, outlining it 0.13 ms and copying it at 2x about 47 ms (`ink` bench group).

## Typst Projects

`kastalia-typst` loads [two project folders](typst.md) into a bounded virtual filesystem.
The UI keeps a snapshot and watches each directory. Save-by-rename events are coalesced
before a callback asks the UI to reconcile and reload. `Workspace::prepare_project` captures
the carrier and access state. Run the returned task on a background thread to scan the
disjoint roots, reconcile the graph folder, transfer blob bytes and build the overlay.
`Workspace::commit_project` checks the workspace, revision, access and disk stamps before
committing. A stale result requests a fresh pass. Headless clients can use the synchronous
`Workspace::sync_project` ([sync](sync.md#typst-projects)). The SHA-256 fingerprint covers
the effective paths and bytes, including both libraries.

The app and the command line call `kastalia_engine::export::worker()` first in `main`, which runs the
process as a D2, snippet or PDF worker when it was started as one.
PDF and figure compilation runs in a separate `--render-pdf` process with a 30-second
deadline and a 1536 MiB allocation limit. The parent prepares a document and passes its
images and project bytes through pipes. The worker imports the built-in helpers, the
libraries, the effective `anki.typ` and finally the template. A missing template leaves the default in force.

## Bibliography

The [bibliography](citations.md#add-sources) is the effective project's `bibliography.yml`.
`kastalia-bibliography` uses Hayagriva for parsing, serialization and CSL formatting.
The background project pass parses the effective file and indexes each entry's
original YAML and fingerprint. The project fingerprint distinguishes personal and
graph copies even when their bytes match. Snippet cache lookups use cached citation
targets and the fingerprints of the referenced entries and other project files.
Only the blocking render path selects the original YAML for the worker. A hidden Typst
bibliography supplies citations without adding a reference list.

The editor passes the displayed snapshot and validated entries to `Task::add_sources`.
The task checks access and the disk contents before installing appended text. The
next ordinary project pass publishes it. When two devices already published offline,
the runtime follows the file operations' predecessors in the read-only log to find the
common blob. It merges independent source edits and keeps a conflict copy when the
history or the text cannot establish a lossless result.

## Math

`kastalia-math` lays out each formula with Typst and rasterizes it to a coverage mask at the
window's scale. A space after the opening and before the closing `$` makes display math, as in
Typst, which the view centres on a line of its own. In the app's process formulas are math only:
an unescaped `#` is refused there, so typesetting one always finishes. Formulas that use code and
Typst function calls go to `kastalia_math::snippet` instead, which typesets them in a worker, the
app's own executable started with `--render-typst`, in a world with only the supplied project files and no packages, network
or clock. A snippet has a 3-second deadline, and the worker arms the app's global allocator
(`kastalia_worker::Limited`, which only reads one atomic per allocation until armed) so an allocation
past 512 MB ends it. Its answer is a coloured image on the text's baseline, kept per project fingerprint, source, size,
scale and ink; the GUI's `snippet` module asks for missing ones off the UI thread. The
`Formulas` cache keys on source, size and scale, and the GUI's `Math` keeps the tinted image per
theme colour, so a frame that draws a block again only looks both up; a new one is typeset off the
UI thread while its source shows. A new window scale hands the old images back to the window, as
does the cache limit for those no longer shown. Formulas are set 1.2 times the text size so
their lowercase matches Roboto's x-height. The math font is bundled, so nothing is fetched or read
from the system.

`Snippets::evaluate` uses the same worker to compile up to 64 independent blocks per batch
and read labelled [Anki notes](anki.md) in document order. The deadline grows
with the batch up to 15 seconds, and the cache keys each result by source, helpers and project.

## Export

`kastalia-export` writes a page as Typst: the chosen template applied to the title and the page's
properties, then each block as a paragraph, child blocks indented, with no bullets (by default in
Roboto on A4 in the light theme's ink; see [PDF Export Templates](pdf-templates.md)). Block text goes in as
Typst string literals inside `#` expressions, so nothing a person typed becomes Typst syntax;
formulas go in as math and attached images as `image` calls, each with a fallback. Compiling runs
in a world with only that document, the built-in helpers, the project overlay, the bundled fonts (Roboto and its italic, Roboto Slab, Roboto
Mono, New Computer Modern Math) and the page's images from the blob store, so exports match on every
platform and work offline. When a formula or image fails, its fallback, the source as raw text or
an attachment line, is swapped in and the page compiled again. `typst-pdf` writes plain PDF or
PDF/A-2b; veraPDF accepts the PDF/A output. Fenced code becomes Typst code blocks. D2 diagrams
cannot be drawn inside the exporter (D2 may end the process), so the engine draws a page's diagrams
(`document::diagram_sources`) in the diagram workers, in the light theme with labels outlined by
`kastalia_diagram::outlined`, and passes them to `Prepared::new`; a diagram that does not
draw is printed as its source. A graph has no single document to print, so the app exports one page
at a time: File > Export > Page as PDF… and the page menu's Export as PDF… open the Export PDF
dialog, and `kastalia export`, the SDKs and the `export_pages` tool export pages or the whole graph.
The dialog lists the page tree (then the journals) with the open page and its branch ticked, and
ticking a page ticks its branch; the ticked pages export as one PDF in tree order through
`Exporter::export_project`, each page after the first opening with the template's `section` helper.
The dialog picks the format. The project supplies the PDF template.

Every interface makes the same call. `kastalia_engine::export` (the engine's `export` feature) puts an
`Exporter` on a graph's `Host`, and `Host::export` picks the pages, reconciles the Typst folder, has
the workers draw and check, and typesets. Only short reads run on the graph's owner. The window calls
it directly; `ExportPages` on the graph service streams its files to everyone else, and
`kastalia_protocol::export::Writer` is where both put them on disk. Exporting needs the graph's
keys, which never leave the person's devices, so a server that keeps graphs encrypted refuses with
`FAILED_PRECONDITION` and is built without the feature. The export runs on a device instead.

### What a Page Shows

`kastalia_domain::reading` says what stands in place of an embed or a query block, for the app, the PDF
and the website alike, so only the look is each one's own. `Source` is what an embed shows, `groups`
puts a query's results under their headings, and `opens` stops embeds and queries that show each other.
Before an export, the engine answers the queries on the pages, then those in what they found, and
`reached` lists every block the export then shows, so its diagrams, formulas and snippets are drawn
wherever they come from. Markdown keeps embeds, queries and citations as they are written.

### Websites

`kastalia_export::website` writes pages as HTML files, with one style sheet, one script and a search
index beside them. `kastalia_domain::website` says which pages are public: a page's own `public`
property, or else the graph's, which is the same property on the graph's project node, or else no.
`Host::export` applies it for every caller, so no interface can publish a private page, and the writer
is given only public pages and treats every other as missing. All text is escaped and links keep only
web, mail and phone addresses. Query results on pages it does not write are dropped and counted, and a
cell or heading that names such a page is left empty.

Formulas without code become inline SVG in the text's colour, set in process by
`Typesetter::outline`. Typst snippets go through the sandbox once for each theme and become images, and
D2 diagrams are the ones a PDF gets. The export ends with `website-files.txt`, which names every file:
the next export to the same folder deletes the ones it does not write again.

### Document Pages

A page with the property `layout: document` (`kastalia_domain::layout`) is for long-form writing:
the app lays its blocks out as the PDF export prints them, as paragraphs with children indented,
with no nesting guides and with bullets that show only on hover (still the drag handle and block
menu; numbers and a collapsed block's bullet stay). Editing is unchanged, so Enter still starts the
next paragraph. View > Document Layout, the page menu and the command palette switch it as one
undoable edit, and Markdown export writes such a page as paragraphs separated by blank lines with
the flag in its front matter, so it comes back as a document when imported.

### Columns and Grids

A block written as `#columns(2)` or `#grid(columns: 3)` lays its children out side by side, each in a
box of its own (`layouts`). The layout is one block of the outline: the boxes stand in place of its
text, level with its bullet, which is the one always shown. Its label ("2 Columns") shows on their top
edge while the pointer is on the layout, or on the bottom edge for a layout standing in a column, clear
of the outer one's. The bullet of the block in a column shows while the pointer is in that column; both
work as usual, for dragging, zooming and the block menu. Blocks nested deeper keep their bullets, and
so do numbered and collapsed ones. A layout that is collapsed or has no columns yet shows its label in
place of the boxes.

## Edits and History

The workspace checks each edit and lowers it to field operations. Storage reserves their
versions and applies the domain merge planner. Harmos commits a scalar `Edit::Patch` or one `Edit::Publish` with the
resolved slots, so an outline reversal never passes through an intermediate cycle. The workspace
keeps per-principal inverse operations and ownership guards. Undo and redo commit fresh
compensations for fields still owned by that change. Redo restores a creation with an undelete.
The person (`local`) has 1,024 steps across undo and redo. Other principals share a
separate 1,024 steps, with undo and redo still scoped to the caller. Each pool evicts
its oldest step first. The workspace keeps a restored field owner while a step in
either pool still guards that field. Plugin bookkeeping skips both pools and leaves
redo intact.
The workspace records attribution in the original operations and publishes resolved edits through the
unscoped Harmos state manager to avoid a second undo list. Remote changes never enter
personal history.

Siblings sort by fractional key and id. The outline retains hidden edges and tombstones.
The workspace uses the blocking Harmos API, and `Workspace::read` reads the graph in place.

The workspace checks an edit before committing it, so a refused edit returns a typed
`Error::Refused` and leaves no history entry.

Edits that people experience as one action are one edit, so one undo takes them back:
`SplitBlock` for Enter, `MergeBlock` for Backspace at the start of a block, `NestBlock` for
Tab under a folded sibling, `ImportPage` for each imported page, and `PasteBlocks` for an
inserted template.

## Tasks

A block with a `status` property is a task; its priority, `scheduled` and `deadline` dates and its
time log are properties too, each time log entry one member of the multi-valued `logbook` property
holding a `Clock` (start, end, principal). `kastalia_domain::task` reads tasks and turns a status
change into one `SetProperties` edit that also starts or stops the clock, so undo, SQLite, the op log
and sync treat tasks like any other properties. [docs/task-properties.md](task-properties.md) describes the
model, the importer mapping and the service calls, and [docs/tasks.md](tasks.md) the app.

## Templates

A block or a page with a `template` property is a template named by its value; Logseq calls the same
thing a template. `kastalia_domain::template` lists them (`Graph::templates`, `find_template`,
ignoring case) and turns one into a `PasteBlocks` edit with `instantiate`: a page template brings
its blocks, a block template its children, or itself when it has none. Inserted into an empty block,
the first copied block fills it and its children go beneath it; the rest, or all of them when the
block has text, follow it as siblings. Copies get fresh ids, keep their folds and properties, and
drop plugin values, the `template` name and time logs. `expand` fills variables in the copied text as it goes:
`#today`, `#yesterday` and `#tomorrow` link the journal day, `#time` is the local time, and
`#page.title` (or `#page`) links the page; other Typst code stays as written. The runtime
supplies their values (`journal::variables`), so the domain keeps no clock. Tasks inside a template
are left out of the Tasks view.

In the app, `/make-template` names the edited block in a dialog (an empty name makes it a plain
block again), a template block shows its name under its text with a button to remove it, and a page
becomes a template through its `template` page property. Every template joins the slash palette as
a Templates command, `/template-<name>` with the template's name as its label, so `/template` lists
them all and typing a name finds one. These templates are unrelated to PDF export templates.

## Import

An importer reads another tool's graph into an `Outline` of pages and nested blocks, then
`outline::apply` turns each page into one checked `ImportPage` edit. Imported ids derive
from the graph id, the source tool and the source id, and journal days use the id the
workspace gives that day, so importing the same graph again adds only what is new and an
open journal day gains the imported blocks. A block deleted here after an import is not
brought back.

The Logseq reader opens `db.sqlite` read-only and walks Datascript's entity index from its
root record, then applies the datoms added since the tree was written, so only current
values come over. Text is converted from Markdown to Kastalia markup, `[[uuid]]` references
become `[[Title]]`, favorites stay favorites, namespaced pages keep their whole path and their
parent, and hidden pages and view blocks are left out.
Headings, queries, icons, assets and numbered lists have no Kastalia equivalent yet; the
import report counts them instead. The reader refuses schema majors it was not written for.

## Storage

The workspace persists the exact originals, ledger changes, structural history, affected
projection rows, clock and receipts in one transaction. Failed writes retain the prepared
batch for retry before another publication. In the app this transaction runs on a writer thread
(`kastalia-storage`'s `Writer`): an edit copies out the rows it changed, hands them over and returns,
so typing and drawing never wait for the disk. Calls from sync, agents and plugins start once earlier
edits are stored, and are answered once their own are. The window takes input and draws after every
4 ms of such calls, however many wait. Quitting and switching graphs wait for the
writer. The store restores the merge indexes from SQLite.
On larger graphs, building the search index overlaps loading merge state. A restored
merge keeps the newest explicit scalar candidate even when masked by a birth or waiting
for a missing node. SQLite retains the complete operation log for deduplication and transfer. [docs/storage.md](storage.md) is the format contract for other readers.

## Command Line

`kastalia-cli` owns the command line. The app calls `kastalia_cli::dispatch` before it opens a
window, and either gets the graph to open or exits with the command's code. The crate's own
`kastalia-cli` binary is the same command line without the app; Windows installs it as
`bin\kastalia.exe`, and tests and the Python SDK's tests run it.

## Accounts

[Accounts and Security](accounts.md) shows what people see, and [sync](sync.md#end-to-end-encryption) the keys.

| Where | What |
| --- | --- |
| `kastalia-crypto` | `phrase`, `cpace` and `pair` (the code), `identity`, `members`, `link` |
| `kastalia-engine::sync::account` | Making accounts, signing in, codes, new keys, devices, plans |
| `kastalia-engine::sync::login` | The device's side of a login in the browser |
| `kastalia-engine::sync::sharing` | Member lists, links, graph keys |
| `kastalia-server` | `login` (the provider's client) and `plans` (limits) |
| `kastalia-storage::control` | What a server keeps, and the time limits |
| `kastalia-gui` | `sign_in`, `phrase`, `account`, `server_settings`, `share`, `graphs` |
| `kastalia-cli` | `kastalia auth` ([Command Line](cli.md#logging-in)) |

The code exchange is Kastalia's own implementation of CPace, and nobody outside the project has
reviewed it or the other protocols here yet.

## Queries

[Query Language](queries.md) is the language itself. `kastalia_domain::query` parses, highlights and checks the text. `kastalia_storage::query` compiles
a statement to one SQL statement over six temporary views (`query_nodes`, `query_properties`,
`query_values`, `query_tags`, `query_templates`, `query_links`), which keep the schema unchanged and
give the compiler a stable contract. The most selective condition drives the scan and the rest run as
indexed `EXISTS` lookups, inside the driver's own subquery where its tables can answer them.
`kastalia_runtime::run_query` (behind `Workspace::run_query` and the engine's `Graph::run_query`) resolves page names and aliases and orders unsorted results in
outline order. The app re-runs a query only while it is on screen and after a save that changed
the graph, and caches the answer by text, graph revision and day.

Benchmarks in `crates/kastalia-runtime/benches/query` run seven queries over a 100,000-block
fixture. `tools/scripts/bench.py` fails a run over 10 ms per query (20 ms for the overdue scan,
which reads every deadline).

## Updates

[Update Feed](updates.md) describes the feed, and [Releasing](releasing.md) how it is signed. `kastalia-update`
holds the feed, the signature check and the install logic; the app's `updates` module schedules checks and
shows the Software Update dialog.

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

## Graph Service

`kastalia-engine` serves a graph over gRPC on a loopback port for scripts, agents and the SDKs
(`sdk/rust`, `sdk/python`). Each call is a job for whoever owns the workspace: the app's GUI loop
for the graph it has open, or the thread `kastalia serve` runs. Edits commit through the workspace
for the caller's principal, so they show in the app at once and only that principal's undo takes
them back. A workspace opened for writing holds `graph.db.lock`, so one process writes a graph.
[docs/sdk.md](sdk.md) describes the service, [docs/mcp.md](mcp.md) the MCP server
built on it, and [docs/plugins.md](plugins.md) the plugin design that shares its principals.

It differs from dokime's in two ways. The app's own GUI loop hosts it, not a separate daemon, because the
workspace has a single owner; `kastalia serve` is the daemon for headless use. And clients find it
through a file beside each graph rather than a fixed port, so several graphs can be served at once.

`kastalia-engine` owns the service. Its `Graph` is the call-level API over a `Workspace`: reads by
page, title, tree, tag, reference and search, and edits that each commit one `Edit` through the
workspace, so they enter the undo history and reach SQLite like the app's own. A `Graph` either
owns a workspace (headless), borrows the app's (`Graph::borrowed`), or wraps a read-only store.

`Server::start` binds a loopback port and serves `GraphServer`. The server never touches the graph
itself: each call becomes a job on a `Host` queue, and whoever owns the workspace runs the jobs.

The Python SDK keeps the generated stubs and type hints checked in (`tools/generate.py`, checked by
`mise run sdk:python:check`), and its tests serve a fresh graph. `sdk/rust/benches/client` measures loopback round
trips: about 0.2 ms for `GetGraph`, 0.6 ms for a 400-block tree and 0.9 ms for an insert with its SQLite write in a
small cloud container. `kastalia-engine`'s bench measures the same calls without the network.

`mise run package` also builds a wheel for the platform with the command line inside
(`sdk/python/hatch_build.py`), so `kastalia` lands beside `python` and a CI job needs no app. PyPI gets
them with every release, on macOS one per processor. An install from the repository is Python code alone and
looks for the command on the `PATH` and in the installed app.

### MCP

`kastalia_mcp::AgentRoutes` is the app's `/mcp` route, behind a `Gate` that admits tokens and names the
graph; `kastalia-server` mounts it with `Server::pair_agent`, `unpair_agent`, `paired_agents`,
`offer_to_agents` and `mcp_url`. Tokens are kept hashed in the server's `control.db`, and each agent has its own
MCP sessions. The token matters even on loopback: Share From This Device opens a tunnel to the same server, and
calls through it arrive from loopback too. The engine marks each call as a read or a write (`Access`), and the
graph's owner decides (`Job::run` or `Job::decline`). The app learns what an agent changed from the change log
after each agent call it runs, so the person's own edits pay nothing.

Claude Desktop and ChatGPT start `kastalia mcp --open` instead, which finds the open graph's endpoint file at each
call. The app connects them itself (`desktop_agents` in `kastalia-gui`): Claude gets an extension bundle to
install, since its settings file moves with how it was installed, and ChatGPT an entry in Codex's `config.toml`.

`benches/mcp` measures a tool call end to end through an in-memory MCP transport and the loopback
gRPC service: about 0.7 ms for `search`, 1.1 ms for `insert_block` with its SQLite write and 2.7 ms
for `get_page` on a 400-block page (in a small cloud container), against 0.3 to 0.9 ms for the same
gRPC calls alone; the rest is JSON. Tool handlers make one service call each, except that a page
named by title is looked up first, and `get_journal` and `append_blocks` first find the day.

### Publishing to PyPI

PyPI gets the wheels of each release once the repository variable `PYPI_PUBLISH` is `true`. Before that, add a pending
trusted publisher on pypi.org for the project `kastalia`: owner `stokker-technologies`, repository `kastalia`,
workflow `release.yml`, environment `release`.

### Publishing to crates.io

crates.io gets three crates of each release once the repository variable `CRATES_PUBLISH` is `true`: the Rust SDK
`kastalia`, the plugin SDK `kastalia-plugin`, and `kastalia-protocol`, which both need. Every other crate stays
private (`publish = false` in the workspace), and a public crate names a private one only as a dev-dependency by path,
which cargo leaves out of the package. The application is not on crates.io, so `cargo install kastalia` does not
install it.

`mise run release:crates -- --dry-run` packages the crates and builds them from their packages without uploading. CI
runs it on every push to dev, so also before a release is tagged.

crates.io accepts a trusted publisher only for a crate it already has. So the first upload takes an API token, in the
secret `CARGO_REGISTRY_TOKEN`. Afterwards, add the trusted publisher to each crate (owner `stokker-technologies`,
repository `kastalia`, workflow `release.yml`, environment `release`), then delete the secret and the token.

### Next Steps

- Plugins calling the service through Harmos operations.
- `kastalia-server` serving the API remotely with TLS, OIDC tokens and graph roles.
- A full-text index for `Search`, which scans every block today (about 30 ms over 20,000 blocks).
- A settings toggle for the app's service.
- Grants in graph settings enforced by the service, so approvals travel with the graph.
- Reverting all of one agent's edits since a point, and diffs in Agent Edits.
- Several graphs per server, one tool argument choosing among the granted graphs.
- Remote graphs through `kastalia-server` with OAuth for streamable HTTP; deployments mount the
  same route today but pair no agents, so it refuses every request.
- A name field for agent tokens beyond Claude Code and Another Agent, and read-only tokens from the
  panel.
- Prompts (daily review, summarize page) once the tools settle.

## Sharing From This Device

Sharing a graph from this device is syncing it with a server that happens to run in the app. The app
embeds `kastalia-server`, puts the graph on it under the person's own account, follows it there with
the same replica loop as any other server, and serves the server through an iroh tunnel
(`kastalia-transport`), whose address the share links carry. So there is one sync service, in
`kastalia-server`, which relays sealed operations, and one client, in `kastalia-engine::sync`, with an
independent loop for each server a graph is on. `kastalia-runtime`'s `Workspace::apply_remote` applies
remote operations outside personal undo using versions and structural replay. In the app, the network
runs on its own Tokio runtime and every graph change arrives as a job on the window's thread, so the
edit path is unchanged. A page of changes comes in as several small jobs, sized to take about 4 ms
each. What the replica only notes for itself, such as receipts, its cursor and keys (`LinkState` in
`kastalia-storage`), it writes through a database connection of its own, away from the window.

## GUI

| Module | Owns |
| --- | --- |
| `app` | The `Outliner`, actions, key bindings and every command that commits an edit. `Outliner` holds one struct for each feature, which the feature's own module defines, and loose fields only for what most modules use |
| `sidebar` | Graph switcher, finder, navigation, favorites, recent pages and the create button |
| `page` | Page, journal and reference rendering |
| `stream` | The main column as a list of items (a page's head, each block, each referencing page) that lays out and draws only the ones in view, keeps the focused one drawn, and scrolls to a block |
| `media` | Recording probes, session playback, inline audio controls and the compact player |
| `voice` | Text to Speech and Translate in the editor; `voice/models` keeps the speech models on this device as an entity of its own, `voice/listen` is Speech to Text and Dictate, `voice/fill` is Fill Missing Audio |
| `importing` | File > Import: reads the folder and stores its files on a worker, and adds a few pages at a time between frames |
| `profile` | Settings > Profile: the name other people see, and giving it to the server accounts |
| `panels` | The right sidebar and its panels (Pages, Agent Edits with agent pairing), chosen under View > Panels |
| `views` | Tags, properties and the headings the views share |
| `graph_view` | Graph View: the board that pans and zooms, its filters (kept per graph in `settings.toml`) and its menus |
| `graph_layout` | Which pages Graph View shows and the force-directed layout that places them |
| `tasks` | Task markers, chips and time logs on blocks, the task menu, typed markers, the clock ticker, the Tasks view and Edit Statuses |
| `document` | Document Layout for long-form pages (View menu, page menu, palette) |
| `vim` | Vim mode: the `[VimNormal]` commands (block-level Normal mode while no block is edited) and the NORMAL/INSERT badge; off by default, switched under View, Settings > Editor or `ToggleVimMode` |
| `text` | Rendering markup to styled runs and mapping clicks back to source offsets |
| `code` | The code box fence blocks are edited in: the highlighted code editor, its language field, and leaving the block from it |
| `d2_bar` | The code box's toolbar, in the drawing toolbar's strip: for a diagram Export, the Help guide and Expand, then Done; nothing in it writes into the source |
| `syntax` | Syntax highlighting: the D2 grammar, fence language names, the highlight theme from the palette, and cached highlights for blocks at rest |
| `fenced` | Fenced blocks: D2 diagrams and code, their Copy buttons and right-click menus, and the live diagram preview while a D2 block is edited |
| `drawing` | Drawing blocks: painting strokes as paths, the drawing tools, pointer input, one edit per stroke, Copy, and the full-window whiteboard. `drawing/sketch` is the open drawing and its tools without the graph or the window, `drawing/text` its text boxes, `drawing/look` how a drawing looks |
| `reader` | What the PDF viewer and the EPUB reader share: the pane beside the outline, the toolbar and find row, the contents list, highlights and their menu, and the `ReaderView` trait each implements |
| `pdf_view` | PDF pages in the reader: drawing at the zoom, scrolling, and selecting by glyph |
| `epub_view` | Books in the reader: laying out a chapter as text blocks, and selecting by character |
| `diagram` | Asking `kastalia-diagram` for diagrams off the UI thread and keeping their images at the window's scale |
| `slash` | The slash-command palette: `/` opens a filtered list of commands under the edited block; `Commands::add` extends it for later contributions such as plugins, and `Commands::with_templates` adds the graph's templates as the palette opens |
| `templates` | The Make Template dialog, the template badge on template blocks, and inserting a template at the edited block |
| `text` | Rendering markup to styled runs, or words, formula and snippet images, and mapping clicks back to source offsets |
| `spelling` | Spell checking in the block editor: loading dictionaries off the UI thread, the right-click guesses, Add to Dictionary, Fix All Spelling in Block, Correct While Typing and Settings > Spelling |
| `snippet` | Asking `kastalia-math`'s sandboxed worker for Typst snippet images off the UI thread and keeping them at the window's scale |
| `format` | Formatting while editing: the shortcuts and the toolbar over a selection, block markup from slash commands, and Markdown habits converted as typed |
| `export` | The Export dialog: the pages, the format and where to save |
| `math` | Formula images: typeset by `kastalia-math` off the UI thread, tinted with the theme's ink and cached |
| `later` | What a frame needs but must not wait for (formulas, the pictures of drawings, image sizes): asked for while drawing, worked out on a background thread, then drawn |
| `theme` | Palettes, the bundled Roboto fonts and reading theme files |
| `pack` | The organization pack: finding the installed `organization/` folder, its label, organization, logos, icon, themes, fonts, radii and update policy, and the compiled-in fallback |
| `menu` | The menu bar's commands; `Menus::add` extends a menu for later contributions such as plugins |
| `keymap` | Binds named commands to keys from the shipped `keybindings/default.toml` and the user's `user.toml`, which replaces the same keystrokes however they are written; menus show the bound keys |
| `shortcuts` | The Keyboard Shortcuts sheet: every binding in effect by context, under its command's title |
| `palette` | The command palette over gpui-kit's `Command` list: the menu, block and plugin commands that can run now, and the pages of Settings; it gives the focus back before the command runs |
| `share` | The Share dialog: who may open the graph, their roles, and its links |
| `sign_in` | The first screen and Add Server: setup codes, invites, share links, the code a new device shows and the Recovery Phrase |
| `phrase` | Showing, saving, printing and typing a Recovery Phrase |
| `account` | Dialogs about one account: adding and signing out devices, Report as Lost, a new phrase, logging out, deleting |
| `connect` | The servers this device is signed in to, and copying their graphs here |
| `clipboard` | Copies images as PNG, drawn and encoded on a worker (with a bitmap on Windows for chat and office apps); `HoverTools` in `components` puts a Copy button on images and later on diagrams, code and math |
| `graphs` | The Graphs view: registered graphs, opening and removing them, and their remotes |
| `switching` | Opening another graph: a worker reads it while the open one stays in use, then the window changes over and a worker closes the one left behind |
| `image_board` | An image file over the whole window in full screen, on the board diagrams and drawings use: Copy Image, Open, Download, Annotate and the view tools |
| `annotate` | Annotating images: opening an image with the drawing tools, storing what is drawn in its block's text, removing it, and copying the annotated image |
| `dialog` | Modal dialogs and the About dialog |
| `registry` | Loading the graph list and registering existing graphs on first start |
| `service` | Hosting the graph service for the open graph, running its calls on the GUI's workspace and asking before a new agent's first write |
| `agents` | Agent identities, approvals, presence (cursor on the last changed block, change flashes) and the Agent Edits list |
| `system` | The operating system's default-app opener and Downloads folder |
| `settings` | Theme choice, hidden navigation entries, recent pages and the last graph |

Rendered and edited blocks share one font, size and line height, and the editor's insets
are cancelled, so text does not move when a block starts editing. Formulas are the one exception:
a rendered block shows them typeset, on the text's baseline, and the editor shows their source.
A block with formulas lays out as a wrapping row of words and images, because a text run cannot
hold an image; a formula that does not typeset stays as styled source.

Interface text is in Title Case: view and page headings, navigation and sidebar entries,
buttons, menu items and file dialogs, such as "Graph View" or "Import Logseq Graph". Hints,
placeholders and status messages are sentences, and user content is shown as written. The
theme selector offers System, then the organization pack's themes (Light and Dark first), then the user's
theme files, by their own names.

An empty block among siblings is a spacer: it is stored like any block, has no references,
and is drawn without a bullet until hovered. Clicking a file opens a copy under its own name
with the system's default app, or saves it to Downloads when no app handles its type; the
right-click menu always offers Download.

A fenced block shows its diagram or code with a hover Copy button (hover tools, like the toolbar of an
open block, are centred over it): a diagram copies as a PNG at
twice its size, code as text. Right-click adds Copy Source or Copy Code, and Delete, which deletes
the block as an undoable edit. Clicking it, or a slash command that writes a fence, edits it in the
code box (`code`): gpui-kit's code editor holding only the body, highlighted for its language, under
a field naming the language. Each change is mirrored into the block editor as the whole fence, so
commits, undo and the preview work as for any block. In a D2 diagram Enter always writes a new line,
and Done or Escape ends editing. In any other fence Enter at the very end of the code ends the block
and starts a new one below, and writes a new line anywhere else; Ctrl+Enter (Cmd+Enter on macOS) or
Shift+Enter always writes a new line, and Tab indents. A fence typed into a text block moves into the
code box when Enter follows its opening line. Enter on an open drawing closes it and starts a new block below.
Up on the first line and Down on the last move to the neighbouring blocks; Escape stops editing.
While a D2 block is edited, its diagram follows the text a quarter second after typing pauses,
below the code box; the last good diagram stays, dimmed, under an error until the source draws
again.

## Syntax Highlighting

`syntax` registers D2's tree-sitter grammar (tree-sitter-d2, MIT, its highlight query vendored in
`assets/syntax/d2`) beside the grammars gpui-kit's `tree-sitter-*` features bring: Bash, C, C++,
CSS, Go, HTML, Java, JavaScript, JSON, Markdown, Python, Rust, SQL, TOML, TypeScript and YAML,
reached through the usual short names (`rs`, `py`, `ts`, `sh`, `yml`, …). Colours are the palette's
`syntax` group (keyword, string, number, comment, function, type, property, punctuation, tag),
which theme files override in a `[syntax]` table; `syntax::theme` maps them onto the capture names,
and `theme::install` hands that to gpui-kit so the code editor uses it. The code box reparses
incrementally as it edits; blocks at rest are highlighted once per language, text and theme and
cached (`Highlights`), and blocks over 64 KB stay plain.

Typing `/` at the start of a block or after a space opens the slash palette: Diagrams (D2
Diagram, Drawing), Insert (Code Block, Math, Page Reference, Tag, Today, Tomorrow, Yesterday, File,
Audio, Video, Insert Timestamp),
Format (Strong, Emphasis, Raw) and Templates (Make Template, then one command per template). Each command has a kebab-case id, such as `/d2-diagram`,
`/code-block` or `/page-ref`, shown beside its Title Case label. Letters after the slash filter by
id, then by words in the id or label, then by aliases such as `bold`, then by letters in order. Up and Down move, Enter or Tab
insert, and Escape closes it and keeps the slash. A command replaces the slash and its filter, so
undoing the typing takes it back.

`/file` accepts any file. `/audio` and `/video` keep files of the requested type in selection
order and report skipped files. The extension determines the type, so Ogg and M4A count as
audio and MP4 as video. With nothing loaded, `/timestamp` writes `#time()` with the caret inside the parentheses.

Graphs are registered in `graphs.toml` in the config directory, in `kastalia-registry`: each has a
name, its database path and a list of server accounts in `[[graph.remote]]`. The app
reopens the graph last opened, kept in `settings.toml`. One graph is the default: commands use it when
none is named, and the app opens it when the last one is gone. Each graph is a folder of its own: `graph.db` with its journal
files, `files` for attachments, and its migration backups. New graphs go in the Graph Library
(`<data>/graphs` unless Settings names another folder). At start, before any graph opens, a loose
graph left in the data folder (`graph.db` with `graph.files`) moves into `graphs/default`: its
database is copied to `<data>/backups` first, every move is a rename, and a failed move is undone.
Remote secrets are never written to the list; they go to the system keychain (Credential Manager,
macOS Keychain or the Secret Service), or last only for the session when none is reachable.
Removing a graph either forgets it, keeping its files, or, after its name is typed, moves its
folder to the system trash. A database given as an argument or in `KASTALIA_DB` opens without
being registered; `KASTALIA_DATA` moves the data folder, and it follows `KASTALIA_CONFIG` when only
that is set.

`dialog::open` shows a modal over a dimmed overlay that Esc, a click outside or Close dismisses.
File > Settings uses it for the theme, sidebar entries, the open graph and the settings folder, and
saves each change to `settings.toml` at once.

`settings.toml` may also be edited outside the app. The main outliner hands one worker the keys that
changed, and `SettingsFile::sync` writes only those over what the file holds, so an outside edit and
keys this version does not know are kept. The worker also looks at the file every second, and
`adopt_settings` applies what changed there. A file with a mistake in it is left alone, with a
notice, until it is mended; changes made meanwhile are saved then.

Settings live in `settings.toml` in the config directory (`%APPDATA%\Kastalia` on
Windows, `$XDG_CONFIG_HOME/kastalia` elsewhere, or `KASTALIA_CONFIG`). User themes are
TOML or JSON files in its `themes` folder; a fresh folder gets `example.toml.sample`. They come after the organization pack's themes, `base`
names the pack's light or dark theme, and a user theme with a pack theme's name replaces it.

## Organization Pack

[Organization Pack](organization-pack.md) describes the files, the manifest and branded builds. The default pack
is `assets/organization`, in the shape of the organization packs of other Stokker desktop apps.

`pack::locate` takes `KASTALIA_ORGANIZATION`, else the first folder with an `organization.toml`
among `organization` beside the executable (Windows installers and portable archives),
`../Resources/organization` (macOS bundles) and `../lib/kastalia/organization` (deb, rpm and
AppImage), and in debug builds the repository's `assets/organization`. The default pack is compiled
in, and `Pack::load` falls back to it key by key and file by file, so a missing, unreadable or
invalid file costs only that file and the status bar names it. Paths stay inside the pack: absolute
paths, `..` and links that lead out are refused. `Pack::get` gives views the label, title,
organization, `palette(dark)`, `logo(treatment, dark)`, families and radii; `pack::label` and
`pack::update_policy` read the installed manifest where no `App` exists yet, such as menus and the
launch-time update install.

`mise run package --organization` checks the pack, copies it to `target/organization/pack` and makes the app
icons from its artwork with `tools/scripts/icons.py`.
