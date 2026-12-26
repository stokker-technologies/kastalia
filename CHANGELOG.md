# Changelog

All notable changes to this project will be documented in this file.

## [0.1.12] - 2026-12-26


### Added

- Export public pages as a website (#311)
- Center block toolbars and keep Enter inside D2 diagrams (#314)
- Draw curved lines and arrows point by point (#315)
- Format and align text boxes and resize everything from eight handles (#317)
- Enlarge the sidebar logo and center it with the name (#318)
- Save edits on a thread of their own (#319)
- Save a whole graph as one file and back up every graph before an update (#323)


### Changed

- Drop unused build switches and never-built designs (#320)
- Draw only what is in view, and prepare formulas and pictures in the background (#321)
- Import a graph a few pages at a time between frames (#322)
- Open graphs, PDFs and books, and copy pictures in the background (#324)
- Show added files before the disk confirms them, and mark damaged ones red (#325)
- Keep the audio player's event thread out of tests (#326)
- **Breaking:** Share from this device through the app's own encrypted server (#327): share from this device through the app's own encrypted server (#327)
- **Breaking:** Let the newest file win in the Typst folder (#328): let the newest file win in the Typst folder (#328)
- Drop the server role of a graph database (#329)
- Keep one version of readers, block types, helpers and file methods (#330)
- Take in synced changes and agent calls without holding up typing (#331)
- Give the speech models their own state (#332)
- Keep the drawing tools apart from the outline (#333)
- Keep each feature's state in its own module (#334)
- Pin the runner images and raise every version weekly (#335)
- Let GitHub sign the release commit (#336)
- Read command output before searching it (#337)
- Raise every tool to its latest stable release (#338)
- Install uv the same way in every job (#339)
- Keep one author on commits and releases (#340)
- Keep only the current release in the changelog (#341)


### Fixed

- Count one page as one in the website export summary (#313)
- Add and sync large files in the background, in parts (#316)

## [0.1.11] - 2026-12-24


### Changed

- Compile the tests on Linux arm64 (#305)
- Link the Linux arm64 release with lld (#307)
- Wait for a stopped server to close its log before replacing it (#309)
- Cover tags that were never published in the release notes (#310)


### Fixed

- Start over after a server's log went back and others wrote to it (#308)

## [0.1.10] - 2026-12-23


### Added

- Cite sources with @key in blocks and PDFs (#235)
- Define v1 contracts, manifests and Rust guest SDK (#233)
- Run WebAssembly plugins with local installs and device grants (#241)
- Keep plugin-owned block properties hidden and out of personal undo (#242)
- Sync typed plugin settings with the graph and keep secrets in the keychain (#244)
- Serve graph, attachment, HTTP and command calls to plugins (#245)
- Widen the page column, add Wide Mode and hang top-level bullets (#243)
- Manage plugins in Settings, review their permissions and run their commands (#246)
- Edit plugin settings in Settings and show plugin badges on blocks (#247)
- Anki Bridge sends Typst cards to Anki (#248)
- Align and harmonize diagram, drawing and image blocks (#250)
- Spell checking with suggestions, languages and a personal dictionary (#251)
- Logseq-style backspace, select all, block moves and file block placement (#252)
- Organization packs like dokime's, with branded installers (#254)
- Callout panels, slash snippets and Typst completion (#255)
- Anki note kinds in the slash menu and Set Up Anki Cards (#257)
- Fill Missing Audio speaks a page's cards that have no clip (#258)
- Speech to Text and Dictate with Google Speech-to-Text (#260)
- Local Whisper transcription in an isolated worker (opt-in) (#261)
- Read PDFs beside the outline and highlight them into notes (#262)
- Local Whisper on Candle, on by default, chosen in Settings (#263)
- Read EPUB books beside the outline and highlight them into notes (#264)
- On-device translation with OPUS-MT, chosen in Settings (#265)
- Server presets in organization packs, update feed none, policy design (#268)
- Organization policy for plugins, servers, updates, agents and settings (#269)
- Annotate images and draw shapes (#272)
- Text boxes on drawings and images (#274)
- Notes beside an annotated image, and a Fit that fills the board (#276)
- Order spelling languages by priority (#277)
- **Breaking:** Redesign the package around pages and blocks (#279): redesign the package around pages and blocks (#279)
- **Breaking:** One kastalia program with serve, mcp, import and graphs (#282): --import-outline is now kastalia import --from outline.
- Make This Device a server like any other in the list (#291)
- Redesign Graph View with one filter line and a myelin hover (#292)
- Write files inline in block text (#293)
- Export pages from every interface, also for graphs on a server (#294)
- Remove a member and move the graph to a new key in one call (#299)
- **Breaking:** Accounts with a Recovery Phrase, signed sharing and new keys (#300): a server and its apps have to be updated together, and the server starts on an empty data folder. Sync every graph to a device first and publish it again afterwards. Old accounts, share links, invites and backup keys stop working.

A 12-word Recovery Phrase replaces the recovery password and kit, another device joins with one code, and a lost device can be reported. Who may open a graph is a list its owner signs. Names are encrypted, and keys are handed over with X-Wing.
- Tokens for machines, such as CI jobs (#301)
- Accounts from a login service, plans and a Graphs page for every place (#302)


### Changed

- Exercise the packaged Anki Bridge with a read-only send (#249)
- Expect block commands off the menu bar and Enter to stay in mid-fence code (#253)
- Redesign the README around screenshots and add a usage guide (#278)
- Retake the screenshots and show annotation, callouts and the PDF reader (#280)
- Press the sidebar shortcut as macOS binds it (#285)
- Regenerate the bindings with tonic 0.14.11 (#287)
- Take harmos 0.1.43 from crates.io and keep compiled queries (#296)
- Confirm a benchmark regression over three alternating rounds (#298)


### Fixed

- Use the pack's mono family in Typst completion rows (#256)
- Harden Fill Missing Audio and Anki card setup after review (#259)
- Preserve quoted vocabulary and retry spurious Marian headings (#266)
- Fit the restored window and its frame inside the work area (#267)
- Size a one-line code box to one line (#270)
- Embed the icons in debug builds (#271)
- Show annotations on the image in the page (#273)
- Place images on the left by default, diagrams and drawings centered (#275)
- Print tasks, tags and headings as the app shows them (#281)
- Reader focus, template tasks in queries and three more app flaws (#283)
- Long page names, reader toolbar, page header and math baseline (#284)
- Clear the nightly's audit and benchmark failures (#286)
- Reopen the last graph on start (#288)
- Run menu commands while a block is being edited (#289)
- Show a page's namespace path only in the toolbar breadcrumb (#290)
- Unlock a paired device instead of making a second account key (#295)
- Keep the selection's keys out of text boxes (#297)
- What clicking through the login found (#303)
- Lead people through a server that starts empty (#304)

## [0.1.9] - 2026-12-21


### Added

- Outline settings, custom task statuses, document pages and Vim mode (#212)
- Add Dataview-style query blocks (#213)
- Use the query language in All Pages, Tasks, gRPC, SDKs and MCP (#215)
- Show Welcome and What's New as built-in pages in the main window (#217)
- Highlight Typst calls and describe them on hover (#218)
- Show how long ago the graph last synced, with sync stats in the tooltip (#220)
- Add a D2 toolbar with layout, theme, sketch, direction and starters (#219)
- **Breaking:** Write tags and template variables as plain Typst (#221): write tags and template variables as plain Typst (#221)
- Show the open status as To-Do (#222)
- Run the status bar under the sidebar and draw the logo crisp (#223)
- Lay out child blocks in Typst columns and grids (#224)
- Take the column count as a number after /columns and /grid (#225)
- Share one hover toolbar across rendered blocks (#226)
- Add a Page Settings dialog and drop the property line under titles (#227)
- Show task chips at the right end of the task line (#228)
- Give each graph a synced Typst folder (#230)
- Keep graph sources in typst/bibliography.yml (#231)
- **Breaking:** Reference blocks by Typst labels (#232): reference blocks by Typst labels (#232)
- Anki notes in Typst, text to speech and translation (#234)
- Open the main window maximized (#237)


### Changed

- Notes for 0.1.9 (#236)


### Fixed

- Build each built-in page opening in its own folder (#229)
- Close the link preview when the pointer leaves the link (#238)
- Trash displaced Typst files through the file manager on macOS (#239)

## [0.1.8] - 2026-12-20


### Added

- Expand diagrams to full screen with the canvas toolbar (#193)
- Add end-to-end encryption primitives (#190)
- Add encrypted scheduled backups (#194)
- Export drawings and diagrams as PNG, SVG or PDF (#195)
- Store and exchange end-to-end encryption keys (#196)
- Relay end-to-end encrypted graphs (#197)
- Rotate graph keys when a member is removed (#198)
- Carry graph keys in share links (#199)
- Recover encrypted accounts from Settings > Security (#200)
- Show a lock on end-to-end encrypted graphs (#201)
- Lock the app with Windows Hello, Touch ID or a PIN (#202)
- Show What's New pages after an update (#205)
- Page aliases (#206)
- Outline panel with the open page's headings (#207)
- Daily task reminders (#208)
- Turn a block into a page and merge pages (#209)
- Unused Files lists, restores and purges orphaned files (#210)


### Changed

- Design onboarding, accounts and security (#191)
- Record the trusted-devices recovery decision (#192)
- **Breaking:** Upgrade notes for end-to-end encrypted sync (#203): every server graph is now end-to-end encrypted and the server stores only sealed operations and files, so old and new servers and apps can't sync with each other. Back up and upgrade the server first, then open the new app on each device to upload its server graphs again, sealed, and set up a recovery password and Recovery Kit in Settings > Security right away. Share links carry the graph key after #, so send them privately


### Fixed

- Free deleted attachments after 30 days in unsynced graphs (#188)
- Sync backup files through the handle that wrote them (#204)
- Move a deleted graph aside once its last stream lets go (#211)
- Keep retrying a deleted graph's move aside, and format the import (#214)

## [0.1.7] - 2026-12-20


### Added

- Separate servers from graphs, publish local graphs and rename graphs (#173)
- #time timestamps in block text (#176)
- Error cards for broken blocks, and every file a block shown as a gallery (#174)
- Order-independent merge rules with a convergence harness (#177)
- Decode and play local audio files (#178)
- Track position, seek, and change volume and speed (#179)
- Schema 7 and order-independent sync in the workspace (#180)
- Link timestamps to recordings, and add /audio, /video and /timestamp (#181)
- Sync one graph with several servers (#182)
- Play audio recordings in the page (#184)
- Play timestamps, insert the current time and remember playback (#185)


### Changed

- Design order-independent sync across several servers (#175)
- **Breaking:** Upgrade notes for schema 7 (#183): opening a graph upgrades it to schema 7 after writing a backup, and older builds can't open it, so sync every device first, then upgrade the app and the server together. Delete Everywhere is hidden for graphs on several servers
- Linux AAC needs GStreamer plugins, and building needs mise install first (#186)


### Fixed

- Let Manage Graphs remove the open graph (#171)
- Restore the merge state from one snapshot (#187)

## [0.1.6] - 2026-12-19


### Fixed

- Build kastalia-serve from kastalia-server, where it now lives (#169)

## [0.1.5] - 2026-12-19


### Added

- Add kastalia-server with code sign-in, device tokens and per-account graphs (#47)
- Connect to a Kastalia server and sync its graphs (#48)
- Split the Settings dialog into tabs (#52)
- Rework Settings into a searchable category layout (#53)
- Make Enter always start the next block (#54)
- Add stacking order to drawings (#55)
- Give dialogs a Cancel and Confirm footer and redesign Remove Graph (#56)
- Sync every graph of a signed-in server account (#57)
- Page the change log with changes_after (#66)
- Redesign Settings in a Zed-inspired style and add a Server page (#82)
- Page the graph and device lists (#79)
- Set text and fold in one edit, and look journals up by day (#110)
- Share graphs by account with share codes, and keep graphs where the library puts them (#118)
- Back up the open graph hourly and restore a backup as a new graph (#119)
- Reach a kastalia-server through an iroh tunnel (#123)
- **Breaking:** Schema 5 gives each database file its own device id (#127): graph databases move to schema version 5.
- Show this PC's server in Settings > Server with people, invites and the tunnel (#129)
- List and remove people and share codes over the API (#132)
- Search palette and link and tag completion (#135)
- Rename pages and rewrite their references (#136)
- Select blocks and copy, cut, paste and move them together (#137)
- Drag blocks by their bullets (#138)
- Export pages and graphs as Markdown (#139)
- Import Logseq file graphs and Obsidian vaults (#140)
- Back/forward history, clickable web links and a shortcuts sheet (#141)
- Back/forward arrows in the header and the hand cursor on inline links (#142)
- Stage updates in the background and install on restart or quit, like Zed (#143)
- Text size commands, F11 full screen, no Edit > Attach Files (#145)
- # suggests tags in use only, with New Tag (#146)
- Tags are their own kind of page, listed apart from links (#148)
- Serve MCP from the app's embedded server with a token per agent (#151)
- Find and replace in the page (#152)
- Zoom into a block and fold many blocks at once (#153)
- Command palette over every menu command (#154)
- Preview a linked page on hover (#155)
- Block references and embeds (#156)
- Repeating tasks (#158)
- Welcome guide on first launch (#159)
- Owner code recovery and admins (#160)
- Richer formatting with Typst markup, calls and a sandboxed renderer (#161)
- Showcase graph for the dev session and README screenshots (#163)
- Bare tags are letters and digits only (#167)
- **Breaking:** Store a page's own name and build its title from its parents (#168): store a page's own name and build its title from its parents (#168)


### Changed

- Read tags from the index instead of parsing every block again (#45)
- Add a dev task that rebuilds and restarts the app when sources change (#50)
- Run the cache prune script with the runner's Python instead of mise (#60)
- Start kastalia-serve from its address line in the Python fixture (#75)
- Install only the mise tools each job uses (#65)
- Build the server image on reviews only when its recipe changes (#68)
- List the run and dev tasks and let serve create a graph (#83)
- Test Windows and macOS on dev pushes, not on every review (#95)
- Drop the version pins on internal path dependencies (#64)
- Drop the schema version 1 and 2 migrations (#76)
- Resolve features for the whole workspace in every build (#93)
- Never change a published release and publish only when asset digests match (#58)
- **Breaking:** Define the endpoint file once for the engine and the Rust SDK (#77): kastalia::Endpoint::find returns Ok(None) when nothing serves the graph;
- Make the quick start work on a fresh machine (#78)
- Drop the internal version pin rewrite (#96)
- Wake change watchers from one host signal instead of polling (#81)
- Keep one copy of the graph, in Harmos (#97)
- Answer tag queries from the tag index (#89)
- **Breaking:** Drop the Syllogos first-launch copy and keychain fallback (#86): drop the Syllogos first-launch copy and keychain fallback (#86)
- Cache the Graph View layout by revision and bound its work (#94)
- List All Pages and the export dialog by reference, not by copy (#100)
- Build dependencies unoptimized in the dev profile (#106)
- Typeset PDF exports off the UI thread and draw their diagrams in parallel (#109)
- Build image dependencies in their own cached layer (#92)
- Wake a replica's outbox on the host change signal (#112)
- One virtualized, filterable list for graphs, server lists and All Pages (#88)
- Read exported images off the UI thread (#117)
- Serve SDKs and agents from the embedded kastalia-server, the app's one listener (#122)
- Share from this PC through the embedded server and delete the peer stack (#124)
- **Breaking:** Drop the adoption of loose graphs from before graph folders (#126): drop the adoption of loose graphs from before graph folders (#126)
- Vendor GPUI Kit agent skills (#147)
- Upgrade gpui-kit to 1.0.0 (#150)
- Use contains_key in the block reference import test (#157)
- Rebuild workspace crates over a restored build cache (#162)
- Lead the README with what you expect, then what Logseq lacks (#165)


### Fixed

- Match the Graphs view to the Connect to Server flow (#49)
- Trim the Export PDF dialog to Select All and no template picker (#51)
- Serve a switched graph with its own agent approvals (#84)
- Stop the delete retry loop and tidy interrupted graph folders (#67)
- Refuse dates a month does not have (#73)
- Ignore stale measurements and fail when nothing was compared (#62)
- Make the SDK quick starts work as written (#70)
- Look pages up at once and keep lookup failures (#74)
- Move a replica's cursor only after its batch is stored (#71)
- Publish the head only after acknowledgements commit (#72)
- Require exactly one installer per requested format (#61)
- Sign update files from one inventory and refuse a missing platform (#63)
- Resume a release stopped after its tag and refuse missed version edits (#59)
- Answer Unavailable when sign-ins cannot be checked (#69)
- Commit only typed text and tear the editor down in one place (#85)
- Stop a replica from dropping, skipping or spinning on sync input (#98)
- End sync streams on unshare and stop hiding blob and ack errors (#99)
- One runner for server calls, deduped and bounded joins (#87)
- Say when the graph list cannot be saved (#90)
- Bound the host job queue and shed load when it is full (#101)
- Write settings.toml atomically and keep an unreadable one aside (#102)
- Drop the ignored feature-unification config and reuse the test build for the Python SDK (#103)
- Follow every page of the server's graph and device lists (#104)
- Page the server settings lists after the paged list calls (#105)
- Move collected blobs to a 30-day trash instead of deleting them (#107)
- Drop the duplicate paging helpers (#108)
- Bound the server smoke test and redact its setup code (#80)
- Sync every commit to disk (synchronous=FULL) (#111)
- Edit a block's text and fold in one step and look journals up directly (#113)
- Deliver update phases over a channel instead of polling a mutex (#114)
- Bound the writes held for an agent awaiting approval (#91)
- Save the edited block once typing pauses (#115)
- Keep edits a failed write left in memory until they are saved (#116)
- Retry moving a deleted graph aside while Windows closes its files (#120)
- Close a shared graph's log before its owner queue (#121)
- Leave arranging namespaces to the server on server replicas (#125)
- Line up All Pages columns with a shared Table component (#128)
- Close a graph's follower with its last host, and drop unused deps (#130)
- Start even when a deleted graph's folder cannot be moved yet (#131)
- Open files off the main thread so a click cannot crash the app (#133)
- Move a deleted graph to the trash off the main thread (#134)
- Show New Page in link and tag suggestions and close [[ as typed (#144)
- Make a slash title always define its namespace (#164)
- Show namespace dividers as a spaced slash (#166)

## [0.1.4] - 2026-12-17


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

