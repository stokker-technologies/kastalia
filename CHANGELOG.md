# Changelog

All notable changes to this project will be documented in this file.

## [0.1.14] - 2027-01-01


### Security

- Update zbus and zgvariant past [RUSTSEC-2026-0751](https://rustsec.org/advisories/RUSTSEC-2026-0751) and [RUSTSEC-2026-0752](https://rustsec.org/advisories/RUSTSEC-2026-0752) (#404)


### Added

- Give plugins the graph calls agents have (#409)


### Changed

- Publish the Python package on PyPI alone (#400)
- Match the shared macOS signing script (#401)
- Add a syntax reference (#405)
- Describe page properties as Page Settings has them (#406)
- Say what plugins can do today (#408)
- Move Anki out of the app into its plugin (#410)


### Fixed

- Show query results and citations as the app does (#407)

## [0.1.13] - 2026-12-31


### Security

- Update zbus past [RUSTSEC-2026-0724](https://rustsec.org/advisories/RUSTSEC-2026-0724) (#368)
- Update zbus past [RUSTSEC-2026-0740](https://rustsec.org/advisories/RUSTSEC-2026-0740) and [RUSTSEC-2026-0741](https://rustsec.org/advisories/RUSTSEC-2026-0741) (#397)


### Added

- Publish the Rust crates to crates.io (#361)
- Show the sync state as a muted pill (#379)
- Delete what was set aside after 30 days and show what takes up space (#380)
- Sign the release checksums (#382)
- Set your name in Settings and say plainly how to reconnect a server (#383)
- Use one small mark beside the full logo (#387)
- Put the app icon on one tile on every system (#389)
- Draw the small mark with plain beads only (#390)
- Thicken the links in both logos (#392)
- Move the logos to the shared logo files (#393)
- Connect Claude Desktop and ChatGPT in one click (#395)
- Add the Claude integration for Claude's directory (#394)
- Publish in the shared layout, with a downloads table and a compliance package (#398)


### Changed

- Publish the packages from the release environment (#365)
- Package before tagging, and act as the organization's app (#362)
- Retake the screenshots nightly, into the open release review (#366)
- Say in the README that Kastalia is an alpha (#371)
- Say what Windows and macOS ask on the first start (#377)
- Sign each release's checksums with minisign (#381)
- Describe 0.1.13 in What's New (#378)
- Sign installers with the shared scripts (#385)
- Drop the signing key trial (#386)
- Move the site to the shared structure (#388)
- Check dependencies nightly and merge safe updates (#399)


### Fixed

- Leave a blank line between versions in What's New (#372)
- Keep link words, same-named notes and linked files (#373)
- Stop a crash and leftover brackets when typing links and tags (#374)
- Ask for the real ALSA library on Ubuntu 24.04 (#376)
- Promise nothing about an upgraded server's old data (#384)
- Draw the small mark with the strokes of the full logo (#391)
- Describe Kastalia on Claude's extension page (#396)

## [0.1.12] - 2026-12-28


### Added

- Replace the logo with the woven bead graph (#346)
- Add the small and wordmark logo variants (#347)
- Publish a documentation site image (#349)
- Give the site the shared Stokker theme (#352)
- Follow settings.toml, and rework the palette and shortcuts (#354)
- Fill the column with drawings, images and diagrams (#353)
- Show one bullet for a column block (#355)
- Take the pictures of each release after it is published (#358)


### Changed

- Show the current release in the update feed example (#342)
- Publish releases with the organization's app (#345)
- Correct the READMEs against the code (#350)
- Align the site with Harmos's documentation (#351)
- Add the What's New page and full notes for 0.1.12 (#356)
- Move the pictures to docs/screenshots and retake them (#359)


### Fixed

- Skip a benchmark baseline that left dev's history (#344)
- Make the sidebar logo smaller beside the name (#348)
- Draw titles in bold on Linux (#357)
- Build one macOS Python package per processor (#360)


### Also new since 0.1.11

- Export public pages as a website (#311)
- Center block toolbars and keep Enter inside D2 diagrams (#314)
- Draw curved lines and arrows point by point (#315)
- Format and align text boxes and resize everything from eight handles (#317)
- Enlarge the sidebar logo and center it with the name (#318)
- Save edits on a thread of their own (#319)
- Save a whole graph as one file and back up every graph before an update (#323)
- Drop unused build switches and never-built designs (#320)
- Draw only what is in view, and prepare formulas and pictures in the background (#321)
- Import a graph a few pages at a time between frames (#322)
- Open graphs, PDFs and books, and copy pictures in the background (#324)
- Show added files before the disk confirms them, and mark damaged ones red (#325)
- Keep the audio player's event thread out of tests (#326)
- **Breaking:** Share from this device through the app's own encrypted server (#327)
- **Breaking:** Let the newest file win in the Typst folder (#328)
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
- Count one page as one in the website export summary (#313)
- Add and sync large files in the background, in parts (#316)

## [0.1.11] - 2026-12-26


### Added

- Kastalia, a local-first outliner and knowledge base

