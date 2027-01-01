# Anki Bridge

**Send to Anki** sends [Typst notes](../../docs/anki.md) from
Kastalia to the collection currently open in Anki. Create the note types,
fields, templates, styling and decks in Anki first.

## Install and send

1. Install AnkiConnect in desktop Anki. Open the intended profile and use
   AnkiConnect API version 6 or later on `http://127.0.0.1:8765/`. This
   release cannot authenticate with an AnkiConnect API key.
2. To build from source, run `mise run plugin:anki` at the repository root
   with the `wasm32-unknown-unknown` Rust target available. The task builds
   the release guest, componentizes it with Harmos and produces
   `plugins/anki-bridge.kastalia-plugin` under Cargo's target directory
   (`target/` by default).
3. In Kastalia, open **Settings › Plugins**, enable **Developer Mode** for
   this unsigned build and install the package. Turn on **Anki Bridge** and
   review its permissions. Developer Mode must remain on for unsigned plugins.
4. Type `/set-up-anki-cards` once per graph, then write cards with `/basic`,
   `/basic-reversed` and `/cloze` or [kinds of your own](../../docs/anki.md).
5. Use `/send-to-anki` or **Send to Anki** in the palette or page menu.
   Selection takes priority over the focused block. With neither, the page
   menu sends notes from the entire page, including collapsed descendants.

The plugin reads up to 100 blocks at a time and refuses pages with more than
100 blocks side by side. Each batch has a 4 MiB budget for notes, including
repeated snippets. The bridge limits a command to 1,000 blocks and 1,000 notes.
If Typst files are still syncing, wait for the reload to finish and try again.
For a large page or a timeout, send smaller selections. Hover a block badge
for details. **Waiting** means you need to open Anki and send again.
There is no background retry. Sending a block that no longer contains
notes clears its badge.

## Test the package without changing Anki

After building with `mise run plugin:anki`, open Anki with AnkiConnect and
run the following in PowerShell from the repository root.

```powershell
$env:KASTALIA_ANKI_PLUGIN = (Resolve-Path target/plugins/anki-bridge.kastalia-plugin).Path
$env:KASTALIA_ANKI_LIVE = "1"
mise exec -- cargo test --locked -p kastalia-plugins --features runtime --lib real_anki_bridge -- --ignored --nocapture
```

The [runtime test](../../docs/plugins.md#test-the-packaged-anki-bridge)
sends a temporary page with no cards. It allows only a single `version`
request and expects “Sent 0 cards to Anki: 0 new, 0 updated, 0 unchanged.”
With `KASTALIA_ANKI_LIVE` unset, the test also accepts the warning that
AnkiConnect is unavailable. It skips if `KASTALIA_ANKI_PLUGIN` is unset.

## What changes in Anki

The bridge sends model and deck names, HTML fields and tags. It chooses the
first supplied field in Anki's model order for matching. Use a unique,
nonempty value. A card can update only the fields it names, and tags are
only added. Before filling `Audio`, the bridge reads the Anki note again
and skips that field if it has been filled. Avoid editing it during a send
because AnkiConnect reads and writes are separate operations.

If the model has an empty `Audio` field and the card omits it, the bridge
looks for the first audio attachment named `kastalia-*.mp3` on the block,
then its direct children. The bridge checks add eligibility before uploading
for a new note. It asks AnkiConnect to keep existing media and uses the
returned filename in the sound reference. The bridge ignores `speak` and
generates no speech.

## Matching and edits

1. The bridge tries saved note IDs from this device, then other devices.
   The model must match and either all Anki fields or the first field must
   still match the saved values. The snapshot excludes the requested deck.
   Check the active Anki profile before sending, since different collections
   can share IDs and first fields.
2. Keys are positions within the block. In a multi-card block the source
   first field must also match the receipt for that position. Inserting or
   reordering cards triggers a search for displaced cards. With only one
   card, editing the first field can update the linked note directly.
3. Missing notes, invalid links and older receipts without a first-field
   hash fall back to a search by model, exact deck (excluding subdecks)
   and first field. One exact result can be updated. Multiple results or
   a note already claimed in this send stop that card. With no match, Anki
   checks eligibility before adding the note.

If the graph changes before a receipt is saved, the bridge checks the
block's cards again. **Changed** means the receipt could not
be confirmed. Check Anki and send the block again.

Kastalia wins when a supplied field differs. The summary flags updates when
both sides changed. The bridge never deletes notes, moves existing cards
between decks or edits note types. Anki changes can persist if a later step
fails. Check Anki before retrying a failed send.

## Privacy

The plugin reads blocks, the values Typst works out in them, its own properties and eligible
attachments through Kastalia. Its only HTTP destination is the local
AnkiConnect endpoint. Block source and device keys
are excluded from requests. Typst can include project data in fields, so
review the note kinds in shared graphs before sending.

The graph stores device-specific note IDs and hashes as plugin properties.
These travel with graph sync and survive uninstall. **Sync After Sending**
is off by default. Enabling it asks Anki to sync the collection using Anki's
own account and settings. Anki's independent sync settings still apply.
