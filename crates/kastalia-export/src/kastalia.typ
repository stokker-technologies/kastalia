// Kastalia's built-in export template, served at /kastalia.typ. Every export imports it first, then
// the chosen template, whose names win: a template may define `template` alone, or also replace the
// colours and helpers below. See docs/pdf-templates.md.

// The light theme's ink.
#let ink = rgb("#161616")
#let muted = rgb("#6b6a64")
#let link-color = rgb("#8f4128")
#let tag-color = rgb("#8c6f3f")
#let plate = rgb("#efecdf")
#let rule = rgb("#d9d4be")

// A [[page reference]].
#let reference(body) = text(fill: link-color, body)

// A #tag.
#let tag(body) = text(fill: tag-color, body)

// A file attached to a block that is not an image, by name and size.
#let attachment(name, size) = block(above: 0.5em, below: 0.5em, text(size: 0.9em, fill: muted)[Attachment: #name · #size])

// A nested block at `depth` (1 for a top-level block's child). Top-level blocks are plain paragraphs.
#let nested(depth, body) = block(inset: (left: depth * 1.4em), spacing: 1.1em, body)

// The page: its style, its title and its properties (an array of (name, value) string pairs).
#let template(title: none, properties: (), body) = {
  set page(paper: "a4", margin: (x: 2.2cm, top: 2.4cm, bottom: 2.6cm), numbering: "1", number-align: right)
  set text(font: "Roboto", size: 10.5pt, fill: ink, lang: "en")
  set par(leading: 0.72em, spacing: 1.1em)
  show raw: set text(font: "Roboto Mono", size: 0.92em)
  show raw.where(block: false): box.with(fill: plate, inset: (x: 3pt), outset: (y: 3pt), radius: 2pt)
  show math.equation: set text(font: "New Computer Modern Math")
  if title != none {
    block(below: 1.1em, text(font: "Roboto Slab", size: 22pt, fill: ink, title))
  }
  if properties.len() > 0 {
    block(below: 1.4em, grid(
      columns: 2,
      column-gutter: 1.4em,
      row-gutter: 0.55em,
      ..properties.map(((name, value)) => (text(fill: muted, name), value)).flatten(),
    ))
  }
  body
}
