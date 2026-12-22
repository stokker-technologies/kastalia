// An example Kastalia PDF export template. Save a copy as `template.typ` in a Typst folder: the
// graph's, from Graph > Open Typst Folder, or your own for every graph, from Open My Typst Folder.
//
// Kastalia imports its built-in helpers first and this file after them, so any name defined here
// wins. `template` styles the whole page; the others are optional and fall back to the built-in ones:
//
//   ink, muted, link-color, tag-color, plate, rule    colours
//   reference(body)                                   a [[page reference]]
//   tag(body)                                         a #tag
//   attachment(name, size)                            a non-image file attached to a block
//   task-mark(status), task-line(status: .., body)    a task's box, and the task with its dates
//   nested(depth, body)                               a child block, `depth` levels down
//
// A template that needs images or fonts can be a folder instead: name the entry `template.typ` and
// put logos, `.ttf`/`.otf` fonts and other files beside it, then read them by relative path.
// The bundled fonts are Roboto, Roboto Slab, Roboto Mono and New Computer Modern Math.

#let ink = rgb("#1b1b1b")
#let muted = rgb("#707070")

// Child blocks as plain paragraphs, without indenting them.
#let nested(depth, body) = body

#let template(title: none, properties: (), body) = {
  set page(
    paper: "a4",
    margin: (x: 2.5cm, top: 3cm, bottom: 2.5cm),
    header: context {
      if counter(page).get().first() > 1 {
        set text(size: 8.5pt, fill: muted)
        title
        h(1fr)
        counter(page).display()
      }
    },
  )
  set text(font: "Roboto", size: 10.5pt, fill: ink, lang: "en")
  show heading: set text(font: "Roboto Slab")
  set par(justify: true, leading: 0.7em, spacing: 0.7em, first-line-indent: 1.2em)
  show raw: set text(font: "Roboto Mono", size: 0.92em)
  show math.equation: set text(font: "New Computer Modern Math")

  // Sticky Blocks Stay on the Sheet of the Text After Them.
  block(width: 100%, sticky: true, align(center, text(font: "Roboto Slab", size: 20pt, weight: "bold", title)))
  if properties.len() > 0 {
    let facts = properties.map(((name, value)) => [#name: #value]).join([ · ])
    block(width: 100%, sticky: true, align(center, text(size: 9pt, fill: muted, facts)))
  }
  v(1.2em)
  body
}
