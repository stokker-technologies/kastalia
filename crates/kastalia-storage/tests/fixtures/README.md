# Storage Fixtures

Golden graphs, one per schema version a build wrote. `tests/integration/fixtures.rs` opens a copy
of each with the current build and checks that it migrates, keeps its backup, reads back the same
graph and still takes edits. [docs/storage.md](../../../../docs/storage.md) describes the format.

| File | Schema | Written by |
| --- | --- | --- |
| `v1.sql` | 1 | Hand-written from the verbatim version 1 schema; no release wrote version 1 |
| `v4.db` | 4 | Kastalia v0.1.2, from `tests/integration/fixture_graph.rs` |

Versions 2 and 3 only existed in development builds before v0.1.0, so no build is left to record
them; the version 1 fixture migrates through both.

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
