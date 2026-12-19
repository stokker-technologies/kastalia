# Storage Fixtures

Golden graphs, one per schema version a build wrote. `tests/integration/fixtures.rs` opens a copy
of each with the current build and checks that it migrates, keeps its backup, reads back the same
graph and still takes edits. [docs/storage.md](../../../../docs/storage.md) describes the format.

| File | Schema | Written by |
| --- | --- | --- |
| `v4.db` | 4 | Kastalia v0.1.2, from `tests/integration/fixture_graph.rs` |
| `v5.db` | 5 | dev, recorded with the version 5 step, from `tests/integration/fixture_graph.rs` |
| `v6.db` | 6 | dev, recorded with the version 6 step (pages store their own names), from `tests/integration/fixture_graph.rs` |
| `v7.db` | 7 | dev, original operations, field winners and structural history |

Versions 1 to 3 only existed in development builds before v0.1.0, so no build is left to record
them. Versions 1 and 2 are refused as too old; version 3 is tested as the version 4 fixture without
its file rows.

## Rules

- A recorded fixture is never edited or re-recorded. `SHA256SUMS` pins every file, and the test
  fails when one changes.
- Every schema version from 4 on needs a fixture. When a release bumps `schema::VERSION`, record
  the new version from that release's tag:

  ```sh
  KASTALIA_RECORD_FIXTURE=1 cargo test -p kastalia-storage --test integration record_fixture -- --ignored
  sha256sum v*.sql v*.db > SHA256SUMS   # in this folder
  ```

- Keep the edits in `fixture_graph.rs`, since older fixtures hold exactly them. Append edits for a
  new feature at the end, and check them only for fixtures recorded from that version on.
