# PDF Export Templates

## Choosing a Template

In **Page Settings**, leave the PDF template at its default to use the graph's
`template.typ`, then the user's `template.typ` if the graph has none. When both are absent,
Kastalia uses the built-in layout. Choose **Built-In** to bypass both root templates for
this page. The project libraries still load.

To add a named choice, put a file or a folder in either [Typst project](typst.md).

| Project path | Page Settings name |
| --- | --- |
| `templates/Brief.typ` | Brief |
| `templates/Letter/template.typ` | Letter |

A graph definition wins over a user definition of the same name, even when one is a
folder and the other is a single file. If both forms exist in one project, the folder
wins. Names are case-sensitive and cannot start or end with whitespace. The value `built-in` is reserved. A missing choice
stops export with an error naming the template. Choose another entry or restore the file.

Kastalia imports a named template at its project path. In `templates/Letter/template.typ`,
`#import "colors.typ": *` loads `templates/Letter/colors.typ`, and `#image("logo.png")`
loads the logo beside it. Absolute paths start at the project root. Each dependency follows
the usual file overlay. See [the example](templates/example.typ).

## Migrating Older Templates

Migration copies the old `templates/` directory beside `settings.toml` into the user's
`typst/templates/`, keeping names used by existing pages. The old app selection also
becomes the root `typst/template.typ`, with its supporting files alongside it. These
are independent copies. Existing files keep their contents, and rerunning migration
fills in missing files. The old folder stays intact. Migration reports templates with
unsupported paths by name and continues with the others. A missing selection and failed
copies are reported separately so migration can resume when the files become available.

## What a Template Defines

For a project with both libraries and a root template, the default export starts like this.

```typst
#import "/kastalia.typ": *            // the built-in helpers and default template
#set bibliography(style: "chicago-author-date")
#import "/.kastalia-user-lib.typ": *  // user definitions when both libraries exist
#import "/lib.typ": *                 // effective library when present
#import "/anki.typ": *                // effective Anki note kinds when present
#import "/template.typ": *            // the chosen template, whose names win
#set document(title: "Page Title")
#show: template.with(title: "Page Title", properties: (("status", "draft"), ))
```

A named choice replaces the last import with its own path, for example
`#import "/templates/Letter/template.typ": *`. The built-in choice omits that import.
The page blocks follow the show rule.

A template defines `template(title: none, properties: (), body)`, which
sets the page and text styles, typesets the title and the properties (an array of name and value
string pairs) and returns `body`. It may also replace any of the built-in helpers by defining one of
the same name:

| Name | Used for |
| --- | --- |
| `ink`, `muted`, `link-color`, `tag-color`, `plate`, `rule` | Colours |
| `reference(body)` | A `[[page reference]]` |
| `tag(body)` | A `#tag` |
| `attachment(name, size)` | A file attached to a block that is not an image |
| `task-mark(status)` | The box before a task: empty, dotted, checked or struck through |
| `task-line(status: "todo", label: none, priority: none, scheduled: none, deadline: none, repeat: none, completed: none, body)` | A task, around its text |
| `section(title: none, properties: (), depth: 0)` | Each page after the first in an export of several pages; `depth` counts its exported ancestors |
| `query-heading(title)` | The page or group over what a query block lists |
| `query-table(widths, headings, ..rows)` | A query block's table: an array of strings per result, and a string for a group's heading |
| `nested(depth, body)` | A child block, `depth` levels down; top-level blocks are plain paragraphs |

A task prints as the app shows it, with its mark before the text and its priority, dates and repeat at
the end of the line. `status` is `"todo"`, `"doing"`, `"done"` or `"canceled"`: a status of the graph's
own naming arrives as the one it counts as, with its name in `label`. The other arguments are strings,
or `none` when unset: `priority` and `repeat` in words (`High`, `Every Week`), the dates as
`2026-12-24`. Every argument is always given. This version prints only the mark and the due date:

```typst
#let task-line(status: "todo", deadline: none, ..details, body) = {
  [#task-mark(status) #body]
  if deadline != none [ (due #deadline)]
}
```

A page's tags follow its title and properties as a line of `tag`s, and are not part of `properties`.
The page title, the properties, the tags and headings are sticky blocks, so none of them ends a sheet
without the text it introduces. In a template of your own, give the title's block `sticky: true`.

Code blocks are `raw` elements with `block: true` and their fence's language, so a template styles
them with `show raw.where(block: true)`. D2 diagrams arrive as vector images with their labels
outlined, drawn in the light theme's colours; a diagram that does not draw is printed as its source.

The PDF worker receives the document, project files, attached images and bundled fonts.
It cannot read other host files or access packages, the network or the clock through Typst.
A timeout or worker failure stops the export. Compilation errors name the file and line.

## Citations and References

Kastalia uses the project's [effective](citations.md) `bibliography.yml` for outline citations and
Typst code, including quote attributions. A PDF with citations ends with one
native Typst bibliography containing the works cited across all exported pages.
Kastalia supplies the `bibliography` call in the body. A template can style it
with ordinary set and show rules before it places `body`.

```typst
#let template(title: none, properties: (), body) = {
  set bibliography(title: [Sources], style: "ieee")
  set cite(style: "ieee")
  show bibliography: set text(size: 10pt)
  if title != none { heading(title) }
  body
}
```

The default is Chicago author-date. Omit the `set cite` rule to inherit the
bibliography's style, or use it to style citations separately. For a title change
alone, use `set bibliography(title: [Works cited])`. Use `title: none` to omit
the heading. Do not add a second bibliography call for the same file.

Export reports malformed entries with the key and line when available. It
keeps independently readable sources and prints unresolved citations as written.
