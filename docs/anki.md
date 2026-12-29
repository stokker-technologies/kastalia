# Anki Notes

Write flashcards in your outline as notes that **Send to Anki** hands over. The note kinds live in a graph's or
your own [Typst project](typst.md).

## Set Up and Define Kinds

Run **Set Up Anki Cards** to get `/basic`, `/basic-reversed` and `/cloze` in a new graph.
The command writes the [starter kinds](../crates/kastalia-typst/src/anki-starter.typ)
only if the graph has no `anki.typ`. To show cards in blocks and PDF exports, it appends
`#import "anki.typ": *` to the graph's `lib.typ`, creating the library if needed.
It keeps any existing import, including a selection such as `#import "/anki.typ": ru-noun`.

Define your own kinds as top-level functions in `anki.typ`. The graph's file replaces
the entire personal file for this graph. Each function gives a slash command with the
same name. Start a helper's name with `_` to keep it out of the menu. A `//` comment
directly above a function supplies the menu title. Without one, `ru-noun` appears as
**Ru Noun**. If titles repeat, the menu adds the function name to each one.
Closure bindings such as `#let word = x => x` also create commands. Kastalia skips
functions with destructured parameters and shows the problem line under **Set Up Anki Cards**.
A syntax error hides the file's commands until you fix it.

Blocks and PDFs load the personal library first and the graph library second.
An unused `anki.typ` cannot override library names or break rendering. With an
explicit import, normal Typst scope and definition order apply. PDFs also load
the built-in helpers first and the chosen template last.

Card evaluation imports the effective `/anki.typ` when present, after both libraries
and before the block. It works even if neither library imports the kinds. As with
[snippets](citations.md#cite-a-source), only literal citations in the block select bibliography entries.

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

// Russian noun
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

With these definitions, `/ru-noun` inserts `#ru-noun[noun][translation]` and selects
`noun`. Each positional parameter gets a pair of brackets. Named parameters and argument
sinks are left out. A function with no positional parameters gets `()` instead. Add
named arguments such as `gender` or `forms` directly in the block.

```typst
#ru-noun(gender: "f")[душа][soul]
#ru-verb(forms: ("читаю", "читаешь", "читает", "читаем", "читаете", "читают"))[читать][to read]
```
