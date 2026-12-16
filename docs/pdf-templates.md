# PDF Export Templates

File > Export > Page as PDF… (or Export as PDF… in a page's menu) writes a page, chosen in the Export PDF dialog, as a PDF or PDF/A-2b through Typst (`kastalia-export`). Blocks are
a way of writing, not part of the text, so the export shows no bullets or guides: each block is a
paragraph, and a child block is indented under its parent. How the page looks is set by a template,
chosen in the Export PDF dialog or in Settings > PDF Export. Settings stores the choice in `settings.toml` as `export_template`.

## Where Templates Live

Templates are in the `templates` folder next to `settings.toml` (`%APPDATA%\Kastalia\templates` on
Windows, `$XDG_CONFIG_HOME/kastalia/templates` elsewhere). Settings > PDF Export > Open Templates
Folder creates it with `example.typ.sample`, a commented starting point (the same file as
[`templates/example.typ`](templates/example.typ)).

A template is either:

- **a single `.typ` file**, named after the template (`Report.typ` is "Report"), or
- **a folder** holding `template.typ` as its entry, beside the files it reads: logos and other
  images, imported `.typ` modules, and `.ttf`, `.otf` or `.ttc` fonts, which join the bundled ones
  for that export.

A single file covers most templates. The folder form exists because a Typst file cannot embed an
image or a font, so a letterhead with a logo or a house font needs somewhere to keep them. This is
the same split Typst itself makes between a lone `.typ` file and a package folder, without a package
manifest: the folder's name is the template's name.

Templates are read again at every export, so an edit applies at the next one without restarting.

## What a Template Defines

Every export compiles a document that starts like this:

```typst
#import "/kastalia.typ": *            // the built-in helpers and default template
#import "/template/template.typ": *   // the chosen template, whose names win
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

Block text reaches Typst only as string literals, so nothing a person typed can run as Typst code;
templates are code the person installed themselves and run with the same sandbox as the page: no
access to the system, the network or files outside the template.

A template that fails to compile fails the export, and the error names the template file and line.
