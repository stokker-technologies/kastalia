# Changelog

All notable changes to this project will be documented in this file.

## [0.1.4] - 2026-12-16


### Added

- Show the Kastalia logo as the app icon (#36)
- Replace Agent Activity with an Agent Edits panel that shows how to pair an agent (#39)
- Adopt harmos 0.1.35 storage layouts and migrations (#38)
- Page picker dialog, D2 diagrams and attachment cards in PDFs (#40)
- Add block and page templates (#41)
- Add page namespaces and a page hierarchy (#42)
- Pick pages from the page tree and export them as one PDF (#43)
- Give pages and blocks harmos-style metadata and sort and filter All Pages by it (#44)


### Changed

- Cache build output and save caches only from dev (#34)
- Measure the last green nightly on the same runner before gating (#35)


### Fixed

- Prepare the release review only from the tip of dev
- Drop the Graph caption from the sidebar graph selector (#37)

## [0.1.3] - 2026-12-16


### Added

- Typeset blocks as paragraphs and add PDF export templates (#28)
- Add a sidebar logo banner and drop icons from the graph switcher (#27)
- Load the app's name, logos and themes from an installed theme pack (#29)
- Render release notes as formatted Markdown (#26)


### Changed

- Note the Actions pull request permission and draft releases
- Publish the draft release once its assets match, as dokime does
- Explain why release reviews use RELEASE_TOKEN
- Describe the release token without naming an organisation


### Fixed

- Keep runner tool caches out of the release review
- Report failed commands with their error output
- Report a finished PDF export as a note, not a problem (#24)
- Scale all interface text with the text size setting (#25)
- Keep values a newer build wrote, and pin the format with fixtures (#31)

## [0.1.2] - 2026-12-14


### Added

- Add Logseq-style tasks with time logs (#20)


### Changed

- Tag releases from a merged release review, as dokime and harmos do


### Fixed

- List third-party notices only for the shipped targets
- Ignore mise.lock churn before preparing a release
- Print the full refusal text in Actions logs
- Commit a release review only when it changes

## [0.1.1] - 2026-12-13


### Added

- Make the whiteboard a full-screen infinite canvas (#15)
- Paste images onto drawings and whiteboards (#16)
- Paste images onto drawings and whiteboards (#17)
- Check for, verify and install new releases from a signed feed (#18)
- Share a graph from this PC with invited peers (#21)
- Share one page menu with a confirmed, undoable Delete Page (#19)


### Changed

- Add the update signing public key (#22)


### Fixed

- Zoom in with Ctrl/Cmd and the plus key too
- Resume a Harmos stop that ends before storage closes

## [0.1.0] - 2026-12-13


### Added

- Graph model, harmos edit history and sqlite store
- Gpui outliner with pages, journal, links and backlinks
- **Breaking:** Stable uuidv7 schema with protobuf values, change log and typst markup: stable uuidv7 schema with protobuf values, change log and typst markup
- Stokker themes, logseq-style sidebar, page layout and graph view
- Log input response time and panics
- **Breaking:** Make the graph format ready for sync: InsertBlock and MoveBlock take an order key instead of an
index, Edit::Restore is replaced by Edit::Patch, and the changes table has
a new shape.
- Import Logseq DB graphs
- Attach files to pages and blocks
- Open files with their app, spacer blocks and interface polish
- Add a menu bar with File, Edit, View, Go and Help
- Register graphs with optional remotes, and an About dialog
- Add a Settings dialog with a dimmed overlay
- Add graphs from a dialog, and Title Case every caption
- Self-contained graph folders, a default graph and safe deletion
- Editable keybindings and text zoom
- A Share button and dialog
- Copy images to the clipboard and delete attachments
- Colour the Graph View and keep lines off labels
- Typeset $math$ formulas with Typst (#3)
- Export pages to PDF and PDF/A through Typst (#4)
- Draw D2 diagrams in blocks and add a slash-command palette (#5)
- Draw by hand in drawing blocks (#6)
- Serve graphs over gRPC with Rust and Python clients (#7)
- Give agents a graph over the Model Context Protocol (#8)
- Ask before an agent's first edit and show agents' presence (#9)
- Highlight code and D2 and edit fences in a code box (#11)
- Grow drawing canvases to hold their strokes (#12)
- Open drawings as a full-window whiteboard (#14)


### Changed

- Describe the protocol crate, markup and gui modules
- Canonical skeletons for the protocol crate and protos
- Dokime-style workflows, nightly benchmarks and release tooling
- Incremental edits, a reference index and criterion benchmarks
- Compose views from components and cache page queries
- Pass the title function directly
- Install rustfmt and clippy with the toolchain
- Drop the unused tracing dependency
- Follow the Harmos feed for undo and redo
- Group the harmos git dependency under Git
- Add sync and syllogos-server design (#1)
- Pin harmos to its dev commit with the blocking API
- **Breaking:** Serve the graph from the Harmos state: serve the graph from the Harmos state
- Expect a graph folder's blobs in files
- Check only types no machine can open
- Design the server, collaboration, shared engine and versioning (#2)
- Prepare the repository for open source
- Build installers for Windows, macOS and Linux
- Keep the product name in one place
- Note the reviewed quick-xml advisories from typst
- **Breaking:** Rename Syllogos to Kastalia: rename Syllogos to Kastalia


### Fixed

- Keep the ops of a failed write for the next one
- Download files whose type no app opens, and give macOS its app menu
- Bundle SQLite 3.54 through rusqlite 0.41
- Name the NSIS install mode and give AppRun mode 0755
- Leave fence blocks with Enter or Ctrl+Enter (#10)

