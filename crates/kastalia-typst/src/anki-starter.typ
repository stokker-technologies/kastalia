// Save as anki.typ. To show cards in blocks and PDFs, add #import "anki.typ": * to lib.typ.
// Write #basic[front][back] or #basic-reversed[front][back] for both directions.
// For cloze deletions use #cloze(extra: [hint])[The capital is {{c1::Paris}}.]
// Pass deck: "Study" to any kind to override the default deck.
#import "/kastalia.typ": anki-note

#let basic(front, back, deck: "Default") = anki-note(
  model: "Basic", deck: deck,
  fields: (Front: front, Back: back),
)

#let basic-reversed(front, back, deck: "Default") = anki-note(
  model: "Basic (and reversed card)", deck: deck,
  fields: (Front: front, Back: back),
)

#let cloze(text, extra: none, deck: "Default") = anki-note(
  model: "Cloze", deck: deck,
  fields: (Text: text, "Back Extra": extra),
)
