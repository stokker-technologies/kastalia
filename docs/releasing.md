# Releasing

For maintainers. Contributors need only [CONTRIBUTING.md](../CONTRIBUTING.md).

Nobody tags by hand. Every green validation of `dev` runs **Release**, which opens or refreshes a
`release/v<version>` pull request into `dev` with the version bump and `CHANGELOG.md`, and nothing else. The
next version is git-cliff's patch bump. Merging that pull request is the release: `dev`'s validation of the
merge also builds, tests and packages every platform from that exact commit (`package.yml`), and only when all
of it is green does Release tag the commit, fast-forward `main` to it and publish those packages (`publish.yml`).

When that validation fails, nothing is tagged or published. Re-run its failed jobs, which is enough when Apple
or a runner was only slow, or merge a fix into `dev`: the next green push opens a pull request for the same
version again.

The organization's GitHub App (variable `STKR_BOT_CLIENT_ID`, secret `STKR_BOT_PRIVATE_KEY`) opens the
release and update pull requests, so CI validates them like any other. It also tags the release, moves `main`
and publishes the GitHub release. The app needs Contents, Pull requests and Workflows write, a place on the
list of who may push `main`, and one on the bypass list of the ruleset that protects `v*` tags. Publish stages the GitHub release as a
draft and publishes it once its assets match what the run built, as dokime does.

Publish signs `SHA256SUMS` with [minisign](https://jedisct1.github.io/minisign/) and then checks the published
files against it. `SIGNING_PUBLIC_KEY` in `publish.yml` holds the public key's second line, which the README and
[SECURITY.md](../SECURITY.md#verifying-releases) show too. The secret `STKR_SIGNING_KEY` holds the secret key's
second line, created without a password. With a public key but no secret, nothing is tagged or published; with
neither, a release ships unsigned. CI rehearses with a throwaway key: `mise run release:sign --rehearse` (Linux
only). App updates have [a key of their own](#signing-app-updates).

The packaging jobs sign the installers with the company's two scripts, copied unchanged into `tools/scripts`:
`macos.sh` (Developer ID certificate, notarization with an App Store Connect team key) and `authenticode.ps1`
(Azure Artifact Signing). Each lists the secrets it needs at its top. Without any, the build stays unsigned; with
only some, or when signing or a check of the result fails, packaging fails and nothing is released. A signed
macOS app runs under the hardened runtime, whose exceptions are in `assets/macos/Entitlements.plist`.

Everything that signs reads its keys from the environment `signing`: the checksums, the installers and the app
updates. It admits `dev`, where releases run, and `v*` tags. The environment `release` holds what publishes.
A manual run of **Release / Package** on `dev` builds and signs everything without making a release.

Each release also gets a **What's New** page: `assets/whats-new/pages/<version>.md`, written as a
Kastalia outline with drawings, diagrams and small pictures or GIFs, which the app shows on the first
start after updating. Add it to `dev` before merging the release pull request, which every refresh writes
anew from `dev`; a release without one falls back to the latest page.
[assets/whats-new/README.md](../assets/whats-new/README.md) describes the format.

The nightly photographs the showcase graph and commits the new `docs/screenshots` to the open release pull
request, so the README in the tag shows that release. A manual run of **Screenshots** does it sooner. If it
fails, the pull request keeps the pictures it has. A scene is a few lines in `tools/scripts/showcase.py`; try
one with `mise run screenshots --only <scene>`.

## What a Release Holds

Stokker's products share one release layout:

- **Names:** `kastalia-<version>-<Rust target>.<extension>`, such as `kastalia-0.1.13-x86_64-pc-windows-msvc-setup.exe`.
  Files that programs fetch keep the names those programs ask for: `latest.json` and `SHA256SUMS`.
- **Text:** a downloads table, then the changelog, whose Security section is always there.
  `tools/scripts/release_text.py` makes the table from the files being published. A file it has no place for
  stops the release, so a new kind of file needs a place there first.
- **Compliance:** `kastalia-compliance-<version>.zip`, from `tools/scripts/compliance.py`: licenses, component lists,
  the dependency audit with its accepted exceptions, and the test counts.
- **Python package:** only [PyPI](https://pypi.org/project/kastalia/) has it. The packaging run keeps its wheels apart from
  the release files, and the upload to PyPI takes them from there.

A commit whose title is `fix(security): …`, or a fix that names a `RUSTSEC-` or `GHSA-` advisory in its title, goes
under Security. For a fault in Kastalia's own code, publish a GitHub advisory with the release too.

`mise run audit` checks the dependencies every night and before a release is built. Each advisory needs an update or an
entry in `tools/config/exceptions.toml` with a reason, an owner and an end date. The audit fails once that date has
passed, and also when an entry no longer applies.

## The Claude Integration

`integrations/claude` is a plugin for Claude, not one of Kastalia's own [plugins](plugins.md): the connection to the
installed program and a skill that teaches Claude how pages, tasks and queries work. Claude's directory reads that
folder from `main`, so a new version goes out with each release, whose version it carries, and its README is the
listing's description. After a change, check it with `claude plugin validate integrations/claude` and try it with
`claude --plugin-dir integrations/claude` while the app is open. The
[developer portal](https://claude.ai/directory/manage) shows each version's review.

## Signing App Updates

The release workflow signs the Windows zip and setup, the macOS archive and the AppImages after packaging
and Authenticode or Apple signing, checks the signatures against `assets/update/public-key.txt`, and writes
`latest.json` with `tools/scripts/update_feed.py`. The environment `signing` holds these secrets:

| Secret | Value |
| --- | --- |
| `UPDATE_SIGNING_KEY` | The private key file's contents, as `cargo packager signer generate` writes it |
| `UPDATE_SIGNING_KEY_PASSWORD` | Its password, or unset for a key without one |

To create the key once, keep the private key in a password manager, and commit the public key:

```sh
cargo packager signer generate --path kastalia-update.key   # asks for a password
gh secret set UPDATE_SIGNING_KEY --env signing < kastalia-update.key
gh secret set UPDATE_SIGNING_KEY_PASSWORD --env signing    # paste the password
cp kastalia-update.key.pub assets/update/public-key.txt
```

Every installed copy trusts the key it was built with, so a lost private key means installed copies
can no longer update themselves; they still offer the download page. While the public key file is empty,
releases ship without a feed. With a public key, a missing or different private key stops the release.
