# Syntax

Everything you can write in a block. The markup is [Typst's](https://typst.app/docs/reference/syntax/),
plus `[[Page]]` for links. Type `/` in a block to insert most of it from a menu, and click a block to see
its source.

## Text

| Write | Get | Shortcut |
| --- | --- | --- |
| `*strong*` | Bold | `Ctrl+B` |
| `_emphasis_` | Italic | `Ctrl+I` |
| `` `raw` `` | Code, with nothing inside read as markup | |
| `#underline[text]` | Underlined | `Ctrl+U` |
| `#strike[text]` | Struck through | `Ctrl+Shift+S` |
| `#highlight[text]` | Highlighted | `Ctrl+Shift+H` |
| `#highlight(fill: aqua)[text]` | Highlighted in another colour | |
| `#text(fill: red)[text]` | Coloured | |
| `H#sub[2]O`, `mc#super[2]` | Subscript and superscript | |
| `#quote[text]` | In quotation marks | |

Styles nest, as in `*bold and _both_*`. A `*` or `_` with a space after it stays text, and so do the
underscores in `snake_case`.

A colour is one of Typst's names (`black`, `gray`, `silver`, `white`, `navy`, `blue`, `aqua`, `teal`,
`eastern`, `purple`, `fuchsia`, `maroon`, `red`, `orange`, `yellow`, `olive`, `green`, `lime`) or a value such
as `rgb("#ff8800")`.

## Headings and Lists

These go at the very start of a block, with a space after them.

| Write | Get |
| --- | --- |
| `= Title` | Heading; `==` and `===` are smaller |
| `+ Item` | Numbered item, counted among its neighbours |

Levels four to six, `====` to `======`, are bold at text size. A bulleted list needs no markup, because every
block is a bullet.

## Links, Tags and References

| Write | Get |
| --- | --- |
| `[[Page]]` | Link to a page, by its title or an alias, ignoring case |
| `[[Projects/Acme]]` | Link to the page Acme under Projects |
| `#idea` | Tag |
| `#tag("Machine Learning")` | Tag with a space or other characters in its name |
| `@label` | Another block's text, live |
| `@label[your words]` | Reference to that block, shown as your words |
| `#embed(<label>)` | The whole block with its children, when it is all the block says |
| `#embed("Page")` | A whole page, in the same way |
| `https://example.org` | Web link |
| `#link("https://example.org")[text]` | Web link with its own text |
| `@source`, `@source[p. 7]` | [Citation](citations.md) from the bibliography |

Typing `[[` lists pages, `#` lists tags and `((` searches blocks. Picking a block writes its `@label`. You can
also right-click a bullet to copy a reference to it.

A bare tag is made of letters, digits, `_` and `-`. It opens with a letter or `_` and holds at least one letter,
so `#42` stays text. Names that Typst uses itself, such as `table` or `red`, need the long form,
`#tag("table")`. Kastalia writes it for you when you type `#table` and a space.

## Math

| Write | Get |
| --- | --- |
| `$a^2 + b^2$` | Formula in the line |
| `$ sum_(i=1)^n i $` | Formula on its own line: a space inside each dollar sign |

Formulas are in [Typst's math syntax](https://typst.app/docs/reference/math/), not LaTeX: `1/2` is a
fraction, `sqrt(x)` a root and `alpha` a Greek letter. Two dollar signs in one block make a formula, so write
prices as `\$5`.

## Callouts

`#note`, `#info`, `#tip`, `#success`, `#warning`, `#danger`, `#example` and `#question` turn a whole block into
a panel. The title is optional.

```typst
#warning(title: "Station 4")[Swap the panel before the next storm.]
```

![Two callout panels above a two-column layout](screenshots/callouts-light.png)

## Columns and Grids

A block that says only one of these lays its children out side by side, up to 12 across.

| Write | Get |
| --- | --- |
| `#columns(2)` | Each child block is a column |
| `#grid(columns: 3)` | Each child block is a cell, filled row by row |

`/columns 3` and `/grid 4` write them with empty blocks inside.

## Code, Diagrams and Queries

A block that opens with three backticks is a fence. The word after them says what it holds, and three
backticks on a line of their own close it.

````text
```rust
fn main() {}
```
````

| Word | Get |
| --- | --- |
| A language, or nothing | Code |
| `d2` | Diagram, in the [D2 language](https://d2lang.com) |
| `query` | Live results, in the [query language](queries.md) |
| `drawing` | Drawing. Insert it with `/drawing`; the app writes its lines |

Highlighted languages are Bash, C, C++, CSS, D2, Go, HTML, Java, JavaScript, JSON, Markdown, Python, Rust, SQL,
TOML, TypeScript and YAML. Short names such as `rs`, `py` and `ts` work too. Code in any other language is
shown plain.

## Tasks

A status in capitals and a space at the start of a block make it a task: `TODO`, `DOING`, `DONE`, `CANCELED`,
`LATER`, `NOW`, or [a status of your own](tasks.md#name-your-own-statuses). The word then leaves the text and
becomes a property. Priorities, dates and repeats are [properties](task-properties.md) too, set from the
marker's right-click menu.

## Files and Recordings

| Write | Get |
| --- | --- |
| `#file("blob:…", name: "plan.pdf", size: 48213)` | Picture, player or file card. The app writes it when you drop, paste or attach a file |
| `#time(1:40)` | Timestamp that plays the [recording](recordings.md) from there. `1:02:03.5` has hours and fractions |
| `#time(1:40, <label>)` | The same, for the recording in the block with that label |

## Other Typst Functions

Any other call, `#name(…)` or `#name[…]`, is typeset by Typst and shown in its place.

| Write | Get |
| --- | --- |
| `#box(stroke: 0.5pt, inset: 2pt)[text]` | Text in a box |
| `#sym.arrow.r`, `#emoji.rocket` | A symbol; `/symbol` lists them all |

Each call is typeset on its own, so a `#let`, `#set` or `#import` in a block does not reach the next call. Put
your own functions in the graph's [Typst project](typst.md) and call them from any block.

Typst's markup for bulleted lists (`-`), term lists (`/`) and comments (`//`) stays text in a block.

## Template Variables

These are filled in when you insert a template with `/template`. Anywhere else they stay as written.

| Write | Get |
| --- | --- |
| `#today`, `#yesterday`, `#tomorrow` | Link to that day's journal |
| `#time` | The time, such as `19:24` |
| `#page.title` | Link to the page the template is inserted in |

## Plain Characters

A backslash makes the next character plain text: `\*`, `\_`, `` \` ``, `\$`, `\#`, `\@`, `\[`, `\]`, `\<`, `\=`,
`\+`, `\~` and `\\`.

## Markdown You May Type

These change into the form above as you type or paste them.

| Type | Becomes |
| --- | --- |
| `**bold**` | `*bold*` |
| `~~gone~~` | `#strike[gone]` |
| `==marked==` | `#highlight[marked]` |
| `[text](https://example.org)` | `#link("https://example.org")[text]` |
| `#[[Machine Learning]]` | `#tag("Machine Learning")` |

Whole Markdown notes come in through [File > Import](importing.md).
