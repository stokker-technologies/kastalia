# Citations

Keep sources in a graph's or your own [Typst project](typst.md) and cite them from any block.

## Add Sources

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

## Cite a Source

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

PDF export lists the cited works at the end of the document, and a [website](websites.md) at the end of
each page. See [PDF templates](pdf-templates.md#citations-and-references) for styling the PDF's.
