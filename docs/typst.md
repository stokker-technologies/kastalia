# Typst Projects

Edit a graph's Typst files in your usual editor. For a graph in its own folder, open
`typst/` beside `graph.db`. A loose database such as `notes.db` uses `notes.typst/`.
To share defaults across your graphs on this device, use the `typst/` folder beside
`settings.toml`. Other database extensions keep their full name, so `notes.sqlite` uses
`notes.sqlite.typst-project/`. Keep the personal and graph folders separate. Reconciliation
refuses aliases, nested roots and project state owned by another graph.

In the app, **Graph > Open Typst Folder** opens the graph's folder and **Graph > Open My Typst
Folder** the one for every graph. Both write missing starter files first. **Settings > Typst** picks
the editor they open in: the system default, Zed or VS Code. A saved file is typeset again at once.

Both folders can be absent. Creating a starter project writes only missing
copies of `typst.toml` and `lib.typ`.

## Files

| Optional file | Use |
| --- | --- |
| `typst.toml` | Standard Typst package manifest with `entrypoint = "lib.typ"` under `[package]` |
| `lib.typ` | Definitions imported before typesetting a block or exporting a page |
| `template.typ` | Default [PDF layout and helpers](pdf-templates.md) |
| `templates/<name>.typ` | Named PDF template in Page Settings |
| `templates/<name>/template.typ` | Named PDF template with its own sibling modules and assets |
| `bibliography.yml` | Hayagriva sources for use with Typst |
| `anki.typ` | [Anki note kinds](#anki-notes) for card evaluation, available by import in blocks and PDF exports |

Other modules, images, fonts and data may live in subfolders. For example, put this in
`lib.typ` and use `#callout[Check the units]` in a block.

```typst
#let callout(body) = box(stroke: blue, inset: 4pt, body)
```

The two trees form one virtual root. At each relative path the graph's file wins. Both
libraries load, user first and graph second. When both exist, the user's library is served as
`/.kastalia-user-lib.typ` so its relative imports still start at the root. A graph can therefore
override a module imported by the user library. Typst modules have their own scope. Import
a dependency explicitly inside a module that uses it. A template can use
`#import "/lib.typ": *` to access the effective library. The manifest does not install a package.

Named templates in the graph sync like other project files. When the graph and user
both define a template named `Letter`, the graph's entry wins. A relative import inside
`templates/Letter/template.typ` starts in `templates/Letter/`. The root `template.typ`
remains the default. Page Settings can select a name or the built-in layout instead.
See [PDF export templates](pdf-templates.md) for examples and migration from the old
`templates/` folder beside the settings file.

## Bibliography

Use a single Hayagriva YAML mapping in `bibliography.yml`. Each key names a source.
For a journal article, put the journal in the article's parent.

```yaml
diaz2020:
  type: Article
  title: Luz
  author: Díaz, María
  date: 2020
  parent:
    type: Periodical
    title: Sol
    volume: 10
    issue: 3
```

A graph file replaces the personal file in the overlay. If only the personal file
exists, adding or importing sources requires an explicit choice. Copying the personal
file shares its entire contents, including comments, with graph members. Starting
an empty graph bibliography hides personal sources in this graph. Neither choice
edits the personal file.

To add sources in the app, use **Graph > Add Bibliography Source…**, the command palette or
`/add-bibliography-source`. Type one source, or choose **Import File…** for every source in a
`.bib`, `.yml` or `.yaml` file. An empty key is made from the first author and the year.

Adding a source or importing a `.bib`, `.yml` or `.yaml` file appends new entries.
Existing bytes, comments and order stay intact. Identical entries are skipped.
A different source with an existing key is refused. Fix errors and duplicate keys
before adding entries. Use a block mapping as above, since a closed flow mapping
or explicit document end cannot be extended by appending text. If the file changes
in an editor, reload it before retrying. Read-only members cannot add sources.

Independent additions merge by key during sync. Conflicting changes to one key or
text that cannot be merged without loss follow the normal conflict-copy rules.

## Citations

Write `@diaz2020` to cite a source in a block. Add a supplement in brackets, as in
`@diaz2020[p. 7]`. The outline and typeset snippets use Chicago author-date.

Kastalia checks the graph's block labels first, then the effective bibliography.
If a block owns the name, `@name` shows the block text and `@name[text]` shows
the supplied text. If both a block and a source own it, the reference is ambiguous.
The app shows it as written in red, and PDF export reports the clash and prints the original reference. Rename the block
or the source to resolve it. Unknown references stay as written. Automatically
generated block labels avoid source keys.

Inside Typst code, use `@diaz2020` or `#cite(<diaz2020>)`. A label defined in
the snippet takes precedence there. For keys that cannot follow `@`, use
`#cite(label("a/b"))`. Snippets select literal targets in the block and omit the
reference list. Computed keys cannot be selected in advance.

A block quote places its attribution on a separate line. A label alone uses
Typst's prose citation form. Use content in brackets to supply your own wording
or a supplement.

```typst
#quote(block: true, attribution: <diaz2020>)[A quotation.]
#quote(block: true, attribution: [@diaz2020[p. 7]])[A quotation.]
#quote(block: true, attribution: [See #cite(<diaz2020>)])[A quotation.]
```

PDF export lists the cited works at the end of the document. See
[PDF templates](pdf-templates.md#citations-and-references) for styling.

## Built-in Helpers

Every snippet and PDF worker serves the same [built-in module](../crates/kastalia-typst/src/kastalia.typ)
at `/kastalia.typ`, even without a project. PDF exports import it automatically. In a snippet
or a project module such as `anki.typ`, import the helpers where you use them.

```typst
#import "/kastalia.typ": *
#let card(body) = reference(body)
```

The root path is reserved. Both user and graph copies of `kastalia.typ` at the root are
skipped and reported. A file such as `modules/kastalia.typ` remains an ordinary module.

## Anki Notes

Define note kinds as Typst functions in `typst/anki.typ`. To show cards in blocks and
PDF exports, add `#import "anki.typ": *` to `lib.typ`. To bring in just the kinds you
need, name them in the import, for example `#import "anki.typ": basic, cloze`.

Blocks and PDFs load the personal library first and the graph library second.
An unused `anki.typ` cannot override library names or break rendering. With an
explicit import, normal Typst scope and definition order apply. PDFs also load
the built-in helpers first and the chosen template last.

Card evaluation imports the effective `/anki.typ` when present, after both libraries
and before the block. It works even if neither library imports the kinds. As with
snippets, only literal citations in the block select bibliography entries.

`anki-note` takes non-empty strings for `model` and `deck` and a dictionary of `fields`.
Use strings, numbers or content with text, line breaks, bold and italic. Text is escaped
for HTML. A value of `none` omits a field. At least one field must remain. The first two
appear inline. Optional `speak` gives plain text for speech and `tags` takes an array of
strings. Match the model and field names in Anki. Use plain text without markup
for model, deck, field names, speech and tags. Each note can have up to 200 fields
and 100 tags. Each string, including each field after HTML escaping, can use up to
64 KiB of UTF-8. Invalid metadata rejects all notes in that block.

```typst
#import "/kastalia.typ": anki-note

#let ru-noun(gender: none, noun, translation) = anki-note(
  model: "Russian · Noun", deck: "Russian", speak: noun,
  fields: (Noun: noun, Translation: translation, Gender: gender),
)

#let ru-verb(forms: (), verb, translation) = {
  let persons = ("я", "ты", "он", "мы", "вы", "они")
  assert(forms.len() == 6, message: "Supply six verb forms")
  anki-note(
    model: "Russian · Verb", deck: "Russian", speak: verb,
    fields: (Verb: verb, Translation: translation, ..persons.zip(forms).to-dict()),
  )
}
```

Use the functions directly in a block.

```typst
#ru-noun(gender: "f")[душа][soul]
#ru-verb(forms: ("читаю", "читаешь", "читает", "читаем", "читаете", "читают"))[читать][to read]
```

For stock note types, copy the [starter kinds](../crates/kastalia-typst/src/anki-starter.typ)
into `anki.typ`. Creating a starter project leaves this file alone.

## What Travels

Only the graph folder participates in [sync](sync.md#typst-projects). Treat every file there
as shared. The user folder stays on this device, but a graph's Typst code can read the effective
overlay and put its contents into rendered output. Keep secrets out of both folders.
Review files before trusting a workspace in an external editor.

Use up to 256 files and 64 MiB per tree and in the combined project. If independent
changes exceed a limit, remove individual files or reduce their size to make room.
Kastalia keeps excess files in place while those reductions sync. The permitted extensions
are `.typ`, `.toml`, `.yaml`, `.yml`, `.bib`, `.csl`, `.json`, `.csv`, `.txt`, `.md`, `.markdown`,
`.png`, `.jpg`, `.jpeg`, `.gif`, `.webp`, `.svg`, `.bmp`, `.tif`, `.tiff`, `.ttf`, `.otf` and `.ttc`.
Paths may use up to 4096 UTF-8 bytes and each name up to 255. Hidden names beginning
with a dot, links, junctions, nonportable names and case collisions are skipped and reported.
Use slash-separated relative paths. A leading slash in Typst code refers to the virtual root.

On a conflict, look beside the original for a file such as `lib (conflict 2026-12-20).typ`.
Review it before the next sync, which treats it like any other project file. Delete individual
files to remove them on other devices. Removing the entire directory triggers restoration.
If two devices already published independent edits, the winning version occupies the path
and the losing device reports the superseded publication. Files awaiting sync downloads
stay pending, including new local files while a received edit is waiting for its bytes.

**Back up the whole graph folder.** Rolling and migration backups snapshot the SQLite database,
including committed file rows and hashes. They exclude the editable folder, pending edits,
blob bytes and the per-user folder. Back up the latter separately. For a loose database include
its sibling project and blob folders. The device's reconciliation state is disposable.

The server's built-in backup archives its databases and stored attachment blobs, including
project files that have reached the server. Unsynced files, conflict copies waiting to
upload and per-user defaults still need a local backup.
