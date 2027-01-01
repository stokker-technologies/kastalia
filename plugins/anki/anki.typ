// Anki cards, written by the Anki Bridge plugin. lib.typ imports them: #import "anki.typ": *
// Write #basic[front][back] or #basic-reversed[front][back] for both directions.
// For cloze deletions use #cloze(extra: [hint])[The capital is {{c1::Paris}}.]
// Pass deck: "Study" to any kind to override the default deck.
#import "/kastalia.typ": spoken

// One Anki note: what Send to Anki reads, and its first two fields drawn inline. Fields hold
// text, bold and italic, and none leaves one out. Kinds of your own call this.
#let _note(model: none, deck: none, fields: (:), speak: none, tags: ()) = {
  let fields = fields.pairs().filter(((_, value)) => value != none).to-dict()
  [#metadata((model: model, deck: deck, fields: fields, tags: tags))<anki-note>]
  if speak != none { spoken(speak) }
  set text(size: 0.9em)
  box(stroke: 0.5pt + luma(210), radius: 2pt, inset: (x: 4pt, y: 2pt), {
    fields.values().slice(0, calc.min(2, fields.len())).map(value => [#value]).join(h(4pt) + sym.bar.v + h(4pt))
  })
}

#let basic(front, back, deck: "Default") = _note(
  model: "Basic", deck: deck,
  fields: (Front: front, Back: back),
)

#let basic-reversed(front, back, deck: "Default") = _note(
  model: "Basic (and reversed card)", deck: deck,
  fields: (Front: front, Back: back),
)

#let cloze(text, extra: none, deck: "Default") = _note(
  model: "Cloze", deck: deck,
  fields: (Text: text, "Back Extra": extra),
)
