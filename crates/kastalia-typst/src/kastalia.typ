// Kastalia's built-in helpers and default PDF template, served at /kastalia.typ in every worker.
// PDF exports import this module first. See docs/pdf-templates.md.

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

// Callout panels, which the `/note`, `/warning`, … slash commands write: a tinted box with a rule
// in the kind's colour on its left, a title, which is the kind's name unless one is given, and the
// body. The app draws a block written as one such call the same way, in the theme's colours.
// Redefine a kind in lib.typ to restyle it in exports, such as
// `#let warning(title: none, body) = callout("warning", title: title, body)` with other colours.
#let callout-colors = (
  note: rgb("#5f6b7a"),
  info: rgb("#2f5a96"),
  tip: rgb("#2e7d6b"),
  success: rgb("#3c6e40"),
  warning: rgb("#a8741a"),
  danger: rgb("#a6463f"),
  example: rgb("#6b4f8a"),
  question: rgb("#8c6f3f"),
)

#let callout(kind, title: none, body) = {
  let color = callout-colors.at(kind, default: muted)
  let name = if title == none { upper(kind.first()) + kind.slice(1) } else { title }
  // A Block Spans the Text Width by Itself; on a Page of Auto Width It Fits Its Text.
  block(
    above: 0.8em,
    below: 0.8em,
    fill: color.lighten(91%),
    stroke: (left: 2.5pt + color),
    radius: (right: 3pt),
    inset: (left: 10pt, right: 10pt, y: 8pt),
    {
      block(below: 0.5em, sticky: true, text(fill: color, weight: "bold", size: 0.92em, name))
      body
    },
  )
}

#let note(title: none, body) = callout("note", title: title, body)
#let info(title: none, body) = callout("info", title: title, body)
#let tip(title: none, body) = callout("tip", title: title, body)
#let success(title: none, body) = callout("success", title: title, body)
#let warning(title: none, body) = callout("warning", title: title, body)
#let danger(title: none, body) = callout("danger", title: title, body)
#let example(title: none, body) = callout("example", title: title, body)
#let question(title: none, body) = callout("question", title: title, body)

// Emit one note for the worker and show its first two populated fields inline.
#let anki-note(model: none, deck: none, fields: (:), speak: none, tags: ()) = {
  if type(model) != str or model.trim() == "" { panic("Anki model must be a non-empty string") }
  if type(deck) != str or deck.trim() == "" { panic("Anki deck must be a non-empty string") }
  if type(fields) != dictionary or not fields.values().any(v => v != none) {
    panic("Anki fields must be a dictionary with at least one non-none value")
  }
  if type(tags) != array or not tags.all(t => type(t) == str) {
    panic("Anki tags must be an array of strings")
  }

  let convert(value, html: true) = {
    if type(value) == str {
      if not html { return value }
      return value.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
    }
    if type(value) in (int, float, decimal) { return str(value) }
    let message = "Anki fields hold text, bold and italic. Unsupported: "
    if type(value) != content { panic(message + repr(type(value))) }
    let element = value.func()
    // Shorthands and escapes are symbols. Raw text also carries a string.
    if value.has("text") and type(value.text) == str {
      return convert(value.text, html: html)
    }
    if element == [ ].func() { return " " }
    if element == linebreak { return if html { "<br>" } else { "\n" } }
    if element == smartquote { return if value.at("double", default: true) { "\"" } else { "'" } }
    if element == [].func() {
      return value.children.map(child => convert(child, html: html)).fold("", (a, b) => a + b)
    }
    if element == strong or element == emph {
      let body = convert(value.body, html: html)
      if not html { return body }
      if element == strong { return "<b>" + body + "</b>" }
      return "<i>" + body + "</i>"
    }
    panic(message + repr(element))
  }

  let values = fields.pairs().filter(((_, v)) => v != none)
  let encoded = values.map(((key, v)) => (key, convert(v))).to-dict()
  let speech = if speak != none { convert(speak, html: false) }
  [#metadata((kind: "anki-note", version: 1, model: model, deck: deck,
    fields: encoded, speak: speech, tags: tags))<kastalia-anki-note>]

  set text(size: 0.9em)
  box(stroke: 0.5pt + rule, radius: 2pt, inset: (x: 4pt, y: 2pt), {
    [#(values.first().last())]
    if values.len() > 1 {
      h(4pt)
      box(stroke: (left: 0.5pt + rule), inset: (left: 4pt), [#(values.at(1).last())])
    }
  })
}

// A file attached to a block that is not an image, by name and size: a card with the file's
// extension as a badge, set apart from the text around it.
#let attachment(name, size) = {
  let parts = name.split(".")
  let extension = if parts.len() > 1 and parts.last().len() <= 5 { upper(parts.last()) } else { "FILE" }
  block(above: 0.6em, below: 0.6em, breakable: false, box(
    stroke: 0.6pt + rule,
    radius: 3pt,
    inset: (left: 5pt, right: 9pt, y: 5pt),
    grid(
      columns: 2,
      column-gutter: 7pt,
      align: horizon,
      box(fill: plate, radius: 2pt, inset: (x: 4pt, y: 3pt), text(font: "Roboto Mono", size: 0.7em, weight: "bold", fill: tag-color, extension)),
      [#text(size: 0.92em, name) #h(4pt) #text(size: 0.8em, fill: muted, size)],
    ),
  ))
}

// The box before a task's text, drawn rather than typed, since the bundled fonts have no check marks:
// empty for "todo", with a dot for "doing", a check for "done" and a slash for "canceled".
#let task-mark(status) = {
  let color = if status == "doing" { link-color } else { muted }
  let pen = (paint: color, thickness: 0.075em, cap: "round", join: "round")
  let at(x, y) = (x * 0.76em, y * 0.76em)
  box(width: 0.76em, height: 0.76em, baseline: 0.03em, {
    place(rect(width: 100%, height: 100%, radius: 0.14em, stroke: pen, fill: if status == "done" { plate }))
    if status == "doing" {
      place(center + horizon, circle(radius: 0.15em, fill: color))
    } else if status == "done" {
      place(curve(stroke: (..pen, thickness: 0.1em), curve.move(at(0.24, 0.52)), curve.line(at(0.43, 0.72)), curve.line(at(0.77, 0.3))))
    } else if status == "canceled" {
      place(curve(stroke: pen, curve.move(at(0.26, 0.74)), curve.line(at(0.74, 0.26))))
    }
  })
}

// A task: its mark, its text and, at the end of the line, what the app's chips say. `status` is
// "todo", "doing", "done" or "canceled", which is what a status of the graph's own naming counts as;
// `label` is that status's name and `none` for the four built-in ones. The rest are strings, or `none`
// when unset: the priority and the repeat in words, the dates as YYYY-MM-DD.
#let task-line(
  status: "todo",
  label: none,
  priority: none,
  scheduled: none,
  deadline: none,
  repeat: none,
  completed: none,
  body,
) = {
  let closed = status in ("done", "canceled")
  let urgent = priority in ("Urgent", "High")
  let details = (
    label,
    if completed != none [Done #completed],
    if priority != none { text(fill: if urgent and not closed { callout-colors.danger } else { muted }, priority) },
    if scheduled != none [Scheduled #scheduled],
    if deadline != none [Due #deadline],
    repeat,
  ).filter(detail => detail != none).map(box)
  grid(
    columns: (auto, 1fr),
    column-gutter: 0.5em,
    task-mark(status),
    {
      if closed { text(fill: muted, body) } else { body }
      if details.len() > 0 {
        h(1em)
        h(1fr)
        text(size: 0.82em, weight: "regular", fill: muted, details.join([ #sym.dot.c ]))
      }
    },
  )
}

// A nested block at `depth` (1 for a top-level block's child). Top-level blocks are plain paragraphs.
#let nested(depth, body) = block(inset: (left: depth * 1.4em), spacing: 1.1em, body)

// A further page in an export of several pages: its title, set smaller the deeper it sits under
// the exported pages above it (`depth` 0 for a page whose parent is not exported), then its
// properties, which all stay on the sheet of the text after them. A page at depth 0 starts on a new
// sheet.
#let section(title: none, properties: (), depth: 0) = {
  if depth == 0 { pagebreak(weak: true) }
  let size = if depth <= 1 { 17pt } else if depth == 2 { 14pt } else { 12pt }
  block(above: 2em, below: 0.9em, sticky: true, text(font: "Roboto Slab", size: size, fill: ink, title))
  if properties.len() > 0 {
    block(below: 1.2em, sticky: true, grid(
      columns: 2,
      column-gutter: 1.4em,
      row-gutter: 0.55em,
      ..properties.map(((name, value)) => (text(fill: muted, name), value)).flatten(),
    ))
  }
}

// A query block that lists blocks sets this above each group of them: the title of their page, or what
// the query groups by.
#let query-heading(title) = block(above: 1em, below: 0.6em, sticky: true, text(size: 0.85em, weight: "bold", fill: muted, title))

// A query block that shows a table: the widths and headings of its columns, then an array of strings for
// each result. A string among them is the heading of the group under it.
#let query-table(widths, headings, ..rows) = block(above: 0.8em, below: 0.8em, {
  set text(size: 0.9em)
  set par(leading: 0.5em)
  table(
    columns: widths,
    stroke: (x, y) => (bottom: 0.5pt + rule),
    inset: (x: 4pt, y: 5pt),
    table.header(..headings.map(heading => text(weight: "bold", fill: muted, heading))),
    ..rows
      .pos()
      .map(row => if type(row) == str { (table.cell(colspan: widths.len(), strong(row)),) } else { row })
      .flatten(),
  )
})

// The page: its style, its title and its properties (an array of (name, value) string pairs).
#let template(title: none, properties: (), body) = {
  set page(paper: "a4", margin: (x: 2.2cm, top: 2.4cm, bottom: 2.6cm), numbering: "1", number-align: right)
  set text(font: "Roboto", size: 10.5pt, fill: ink, lang: "en")
  set par(leading: 0.72em, spacing: 1.1em)
  show raw: set text(font: "Roboto Mono", size: 0.92em)
  show raw.where(block: false): box.with(fill: plate, inset: (x: 3pt), outset: (y: 3pt), radius: 2pt)
  show raw.where(block: true): block.with(width: 100%, fill: plate, inset: (x: 8pt, y: 7pt), radius: 3pt, above: 0.6em, below: 0.6em)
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
