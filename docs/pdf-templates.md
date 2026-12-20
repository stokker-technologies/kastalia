# PDF Export Templates

A PDF export uses `template.typ` from the graph's [Typst project](typst.md), then the user's
project if the graph has none. Without either file the built-in layout applies. The template
may use sibling modules, images and fonts. See [the example](templates/example.typ).

When migrating the old `export_template` setting, copy the chosen file as `template.typ` or
the chosen folder's project files into the user project once. An existing `template.typ`
takes precedence. The original `templates` folder stays in place.

## What a Template Defines

Every export compiles a document that starts like this:

```typst
#import "/kastalia.typ": *            // the built-in helpers and default template
#import "/.kastalia-user-lib.typ": *  // user definitions when both libraries exist
#import "/lib.typ": *                 // effective library when present
#import "/template.typ": *            // the chosen template, whose names win
#set document(title: "Page Title")
#show: template.with(title: "Page Title", properties: (("status", "draft"), ))
```

and then holds the blocks. A template defines `template(title: none, properties: (), body)`, which
sets the page and text styles, typesets the title and the properties (an array of name and value
string pairs) and returns `body`. It may also replace any of the built-in helpers by defining one of
the same name:

| Name | Used for |
| --- | --- |
| `ink`, `muted`, `link-color`, `tag-color`, `plate`, `rule` | Colours |
| `reference(body)` | A `[[page reference]]` |
| `tag(body)` | A `#tag` |
| `attachment(name, size)` | A file attached to a block that is not an image |
| `section(title: none, properties: (), depth: 0)` | Each page after the first in an export of several pages; `depth` counts its exported ancestors |
| `nested(depth, body)` | A child block, `depth` levels down; top-level blocks are plain paragraphs |

Code blocks are `raw` elements with `block: true` and their fence's language, so a template styles
them with `show raw.where(block: true)`. D2 diagrams arrive as vector images with their labels
outlined, drawn in the light theme's colours; a diagram that does not draw is printed as its source.

The PDF worker receives the document, project files, attached images and bundled fonts.
It cannot read other host files or access packages, the network or the clock through Typst.
A timeout or worker failure stops the export. Compilation errors name the file and line.
