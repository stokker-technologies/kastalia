# Anki Bridge

**Send to Anki** sends [Typst notes](../../docs/typst.md#anki-notes) from
Kastalia to the collection currently open in Anki. Create the note types,
fields, templates, styling and decks in Anki first.

## Install and send

1. Install AnkiConnect in desktop Anki. Open the intended profile and use
   AnkiConnect API version 6 or later on `http://127.0.0.1:8765/`. This
   release cannot authenticate with an AnkiConnect API key.
2. To build from source, run `mise run plugin:anki` at the repository root
   with the `wasm32-unknown-unknown` Rust target available. The task builds
   the release guest, componentizes it with Harmos and produces
   `target/plugins/anki-bridge.kastalia-plugin`.
3. In Kastalia, open **Settings › Plugins**, enable **Developer Mode** for
   this unsigned build and install the package. Turn on **Anki Bridge** and
   review its permissions. Developer Mode must remain on for unsigned plugins.
4. Use `/send-to-anki` or **Send to Anki** in the palette or page menu.
   Selection takes priority over the focused block. With neither, the page
   menu sends notes from the entire page, including collapsed descendants.

The host evaluates up to 100 blocks per batch and refuses lists of more than
100 siblings. The bridge limits a command to 1,000 blocks and 1,000 notes.
For a large page or a timeout, send smaller selections. Hover a block badge
for details. **Waiting** means you need to open Anki and send again.
There is no background retry.

## What changes in Anki

The bridge sends model and deck names, HTML fields and tags. It chooses the
first supplied field in Anki's model order for matching. Use a unique,
nonempty value. A card can update only the fields it names, and tags are
only added. A nonempty `Audio` field is always preserved.

If the model has an empty `Audio` field and the card omits it, the bridge
looks for the first audio attachment named `kastalia-*.mp3` on the block,
then its direct children. It uploads the file under its original name and
inserts a sound reference. Use distinct filenames. The bridge ignores
`speak` and generates no speech.

## Matching and edits

Each note in a block has a positional key. **Reordering notes can change
which Anki note gets updated.** Keep one note per block when possible.

1. The bridge checks this installation's saved note ID in Anki. Check your
   active profile before sending, especially after switching collections.
2. If there's no live local link, an ID from another device must match the
   saved SHA-256 digest of the expected Anki state, including fields and tags.
3. Otherwise it searches by model, deck and first field. A single result must
   have the expected model and exact first field value. Several results stop
   that card. With no match, Anki checks eligibility before adding the note.

Kastalia wins when a supplied field differs. The summary flags updates when
both sides changed. The bridge never deletes notes, moves existing cards
between decks or edits note types. Anki changes can persist if a later step
fails. Check Anki before retrying a failed send.

## Privacy

The plugin reads blocks, evaluated notes, its own properties and eligible
attachments through Kastalia. Its only HTTP destination is the local
AnkiConnect endpoint. Block source, device keys and evaluation fingerprints
are excluded from requests. Typst can include project data in fields, so
review the note kinds in shared graphs before sending.

The graph stores device-specific note IDs and hashes as plugin properties.
These travel with graph sync and survive uninstall. **Sync After Sending**
is off by default. Enabling it asks Anki to sync the collection using Anki's
own account and settings. Anki's independent sync settings still apply.
