# Changelog

All notable changes to this project will be documented in this file.

## [0.1.11] - 2026-12-24


### Changed

- Compile the tests on Linux arm64 (#305)
- Link the Linux arm64 release with lld (#307)
- Wait for a stopped server to close its log before replacing it (#309)
- Cover tags that were never published in the release notes (#310)


### Fixed

- Start over after a server's log went back and others wrote to it (#308)
