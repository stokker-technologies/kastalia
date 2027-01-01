# Anki Notes

Write flashcards in your outline as notes that **Send to Anki** hands over. All of this comes with the
[Anki Bridge plugin](../plugins/anki/README.md): install it and turn it on in **Settings › Plugins**. The note kinds
live in a graph's or your own [Typst project](typst.md).

## Set Up and Define Kinds

Type `/set-up-anki-cards` to get `/basic`, `/basic-reversed` and `/cloze` in a graph.
The command writes the plugin's [starter kinds](../plugins/anki/anki.typ)
only if the graph has no `anki.typ`. It appends `#import "anki.typ": *` to the graph's `lib.typ`,
creating the library if needed, so cards show in blocks and PDF exports and can be sent.
It keeps any existing import, including a selection such as `#import "/anki.typ": ru-noun`.
Cards keep showing in blocks and exports when the plugin is off. Its commands need it on.

Define your own kinds as top-level functions in `anki.typ`. The graph's file replaces
the entire personal file for this graph. Each function gives a slash command with the
same name. Start a helper's name with `_` to keep it out of the menu. A `//` comment
directly above a function supplies the menu title. Without one, `ru-noun` appears as
**Ru Noun**. If titles repeat, the menu adds the function name to each one.
Closure bindings such as `#let word = x => x` also create commands. Kastalia skips
functions with destructured parameters and shows the problem line under **Set Up Anki Cards**.
A syntax error hides the file's commands until you fix it.

Blocks and PDFs load the personal library first and the graph library second. A kind that neither
library imports is unknown in blocks. Normal Typst scope and definition order apply. As with
[snippets](citations.md#cite-a-source), only literal citations in the block select bibliography entries.

The starter's `_note` helper takes strings for `model` and `deck` and a dictionary of `fields`.
Use strings, numbers or content with text, line breaks, bold and italic. Text is escaped
for HTML. A value of `none` omits a field. At least one field must remain. The first two
appear inline. Optional `speak` gives the words that [Fill Missing Audio](voice.md#fill-missing-audio)
speaks, and `tags` takes an array of single words. Match the model and field names in Anki.
A note can have up to 200 fields and 100 tags. One unreadable note holds back every note in its block.
Add these kinds to the end of `anki.typ`, for example.

```typst
// Russian noun
#let ru-noun(gender: none, noun, translation) = _note(
  model: "Russian · Noun", deck: "Russian", speak: noun,
  fields: (Noun: noun, Translation: translation, Gender: gender),
)

#let ru-verb(forms: (), verb, translation) = {
  let persons = ("я", "ты", "он", "мы", "вы", "они")
  assert(forms.len() == 6, message: "Supply six verb forms")
  _note(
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

An `anki.typ` from an earlier version imports `anki-note` from `/kastalia.typ` instead. It keeps working.
