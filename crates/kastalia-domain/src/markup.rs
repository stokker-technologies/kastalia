/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Inline markup in block text, in Typst style: `*strong*`, `_emph_`, `` `raw` `` and `$math$`, plus
// the graph's own references, `[[Page]]` links and tags.
//
// `#` enters Typst code, as in Typst: `#name[…]` or `#name(…)` is a function call and a bare `#name`
// a variable. Kastalia defines a variable for each tag, so `#project` tags a block and stays valid
// Typst; a tag of any name is written with the `tag` function, `#tag("Machine Learning")`. A name
// Typst or Kastalia already defines is not a tag: Kastalia's own variables, `#today`, `#yesterday`,
// `#tomorrow`, `#time` and `#page.title`, are filled in when a template is inserted, and Typst's,
// such as `#sym.arrow`, are typeset like a call. A tag with such a name is written `#tag("quote")`.
// A few calls are read here and drawn as styled text: `strong`, `emph`,
// `strike`, `underline`, `highlight`, `link`, `quote`, `sub`, `super` and `text(fill: …)`, with their
// content read as markup again. A timestamp shows its time, and `#file("blob:…", name: "plan.pdf")`
// is a file, shown as a card (see [`crate::file_block`]). Any call this does not read
// is a [`InlineKind::Typst`] run of its source, which the app typesets with Typst in a sandbox.
// A backslash escapes any marker, so `\#` writes a literal hash and `\*` a literal star. Raw and
// math spans are atomic: nothing inside them is markup or a reference.
//
// A block whose whole text is one call to a callout function, `#note[…]`, `#info[…]`, `#tip[…]`,
// `#success[…]`, `#warning[…]`, `#danger[…]`, `#example[…]` or `#question[…]`, is a coloured panel:
// [`callout`] reads it, and [`parse`] reads its body as the block's text. Kastalia's Typst helpers
// define the functions, so PDF export draws the same panels.
//
// A block may open with Typst's block markup: `= ` to `====== ` make it a heading of that level,
// and `+ ` an item of a numbered list. [`prefix`] reads it and [`parse`] leaves it out of the runs.
//
// A block whose text opens with three backticks is a fenced raw block, as Typst writes them: the
// rest of the first line names its language, and the lines up to a closing fence are its body,
// read as raw text. A `d2` block is drawn as a diagram, any other as code.
//
// A web address written out, `https://…` or `http://…` after a space or an opening bracket, is a
// link to it, up to the next space; punctuation that ends a sentence is left out of it.
//
// A block is referenced by its label, a short readable name the block keeps in its `label`
// property, as Typst references a labelled element: `@acme-kickoff` shows that block's text, and
// `@acme-kickoff[the kickoff]` shows the text given. `#embed(<acme-kickoff>)` written as a whole
// block embeds the block with its children, and `#embed("Acme")` a whole page, which reads as a link
// to it. Text written before labels references a block by its id, `((id))`, and embeds it with
// `{{embed ((id))}}` or `{{embed [[Page]]}}`; those still read, and opening a graph rewrites them.

/* === Modules === */

/// Subscript and superscript letters, so `#sub[2]` draws as `₂` in a run of text.
pub mod script {
    #[rustfmt::skip]
    const SUPER: &[(char, char)] = &[
        ('0', '⁰'), ('1', '¹'), ('2', '²'), ('3', '³'), ('4', '⁴'), ('5', '⁵'), ('6', '⁶'), ('7', '⁷'), ('8', '⁸'), ('9', '⁹'),
        ('+', '⁺'), ('-', '⁻'), ('=', '⁼'), ('(', '⁽'), (')', '⁾'), ('a', 'ᵃ'), ('b', 'ᵇ'), ('c', 'ᶜ'), ('d', 'ᵈ'), ('e', 'ᵉ'),
        ('f', 'ᶠ'), ('g', 'ᵍ'), ('h', 'ʰ'), ('i', 'ⁱ'), ('j', 'ʲ'), ('k', 'ᵏ'), ('l', 'ˡ'), ('m', 'ᵐ'), ('n', 'ⁿ'), ('o', 'ᵒ'),
        ('p', 'ᵖ'), ('r', 'ʳ'), ('s', 'ˢ'), ('t', 'ᵗ'), ('u', 'ᵘ'), ('v', 'ᵛ'), ('w', 'ʷ'), ('x', 'ˣ'), ('y', 'ʸ'), ('z', 'ᶻ'),
        ('A', 'ᴬ'), ('B', 'ᴮ'), ('D', 'ᴰ'), ('E', 'ᴱ'), ('G', 'ᴳ'), ('H', 'ᴴ'), ('I', 'ᴵ'), ('J', 'ᴶ'), ('K', 'ᴷ'), ('L', 'ᴸ'),
        ('M', 'ᴹ'), ('N', 'ᴺ'), ('O', 'ᴼ'), ('P', 'ᴾ'), ('R', 'ᴿ'), ('T', 'ᵀ'), ('U', 'ᵁ'), ('V', 'ⱽ'), ('W', 'ᵂ'), (' ', ' '),
    ];
    #[rustfmt::skip]
    const SUB: &[(char, char)] = &[
        ('0', '₀'), ('1', '₁'), ('2', '₂'), ('3', '₃'), ('4', '₄'), ('5', '₅'), ('6', '₆'), ('7', '₇'), ('8', '₈'), ('9', '₉'),
        ('+', '₊'), ('-', '₋'), ('=', '₌'), ('(', '₍'), (')', '₎'), ('a', 'ₐ'), ('e', 'ₑ'), ('h', 'ₕ'), ('i', 'ᵢ'), ('j', 'ⱼ'),
        ('k', 'ₖ'), ('l', 'ₗ'), ('m', 'ₘ'), ('n', 'ₙ'), ('o', 'ₒ'), ('p', 'ₚ'), ('r', 'ᵣ'), ('s', 'ₛ'), ('t', 'ₜ'), ('u', 'ᵤ'),
        ('v', 'ᵥ'), ('x', 'ₓ'), (' ', ' '),
    ];

    /// `text` in superscript (`raised`) or subscript letters, or `None` when one has no such letter.
    pub fn map(text: &str, raised: bool) -> Option<String> {
        let table = if raised { SUPER } else { SUB };
        text.chars().map(|c| table.iter().find(|(plain, _)| *plain == c).map(|(_, mapped)| *mapped)).collect()
    }
}

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::ops::Range;

// Third Party Imports

// Local Imports
use crate::file_block::InlineFile;
use crate::graph::NodeId;

/* === Constants === */

/// Characters a backslash makes literal.
const ESCAPABLE: &[char] = &['\\', '*', '_', '`', '$', '#', '[', ']', '=', '+', '~', '<', '@'];

/// What opens an embed; `}}` closes it.
const EMBED: &str = "{{embed ";

/// The language of a fence that holds a D2 diagram.
pub const DIAGRAM: &str = "d2";

/// The language of a fence that holds a drawing; `kastalia-ink` writes it.
const DRAWING: &str = "drawing";

/// The length of a block id in its hyphenated form.
const ID_LEN: usize = 36;

/// The length of a blob's hash, SHA-256 in hexadecimal.
const HASH_LEN: usize = 64;

/// Characters that end a bare `#tag` as Markdown habits and older Kastalia text write it.
const TAG_END: &[char] = &[',', '.', ';', ':', '!', '?', '(', ')', '[', ']', '*', '`', '$', '"', '\''];

/// The Typst functions drawn as styled text, offered first when a `#` name is typed.
pub const NATIVE: &[&str] = &["strike", "highlight", "underline", "link", "quote", "sub", "super", "text", "strong", "emph"];

/// The variables Kastalia fills in when a template is inserted, written `#today` and so on.
pub const VARIABLES: &[&str] = &["today", "yesterday", "tomorrow", "time", "page", "page.title"];

/// The names Typst's standard library and keywords take, with Kastalia's own functions, sorted, so
/// none of them is read as a tag. Taken from Typst 0.15's global scope.
#[rustfmt::skip]
const TYPST_SCOPE: &[&str] = &[
    "align", "alignment", "and", "angle", "aqua", "arguments", "array", "as", "assert", "auto", "bibliography", "black", "block",
    "blue", "bool", "bottom", "box", "break", "btt", "bytes", "calc", "cbor", "center", "circle", "cite", "cmyk", "colbreak",
    "color", "columns", "content", "context", "continue", "counter", "csv", "curve", "datetime", "decimal", "dictionary",
    "direction", "divider", "document", "duration", "eastern", "ellipse", "else", "emoji", "emph", "end", "enum", "eval", "false",
    "figure", "float", "footnote", "for", "fraction", "fuchsia", "function", "gradient", "gray", "green", "grid", "h", "heading",
    "here", "hide", "highlight", "horizon", "if", "image", "import", "in", "include", "int", "json", "label", "layout", "left",
    "length", "let", "lime", "line", "linebreak", "link", "list", "locate", "location", "lorem", "lower", "ltr", "luma", "maroon",
    "math", "measure", "metadata", "module", "move", "navy", "none", "not", "numbering", "oklab", "oklch", "olive", "or",
    "orange", "outline", "overline", "pad", "page", "pagebreak", "panic", "par", "parbreak", "path", "pdf", "place", "plugin",
    "polygon", "purple", "query", "quote", "range", "ratio", "raw", "read", "rect", "red", "ref", "regex", "relative", "repeat",
    "repr", "return", "rgb", "right", "rotate", "rtl", "scale", "selector", "set", "show", "silver", "skew", "smallcaps",
    "smartquote", "square", "stack", "start", "state", "str", "strike", "stroke", "strong", "sub", "super", "sym", "symbol",
    "sys", "table", "tag", "target", "teal", "terms", "text", "tiling", "time", "title", "toml", "top", "true", "ttb", "type",
    "underline", "upper", "v", "version", "while", "white", "xml", "yaml", "yellow",
];

/// The colour Typst highlights with when no fill is given.
pub const HIGHLIGHT: Color = Color([0xff, 0xfd, 0x11, 0xa1]);

/// Typst's named colours.
const NAMED: &[(&str, [u8; 3])] = &[
    ("black", [0x00, 0x00, 0x00]),
    ("gray", [0xaa, 0xaa, 0xaa]),
    ("silver", [0xdd, 0xdd, 0xdd]),
    ("white", [0xff, 0xff, 0xff]),
    ("navy", [0x00, 0x1f, 0x3f]),
    ("blue", [0x00, 0x74, 0xd9]),
    ("aqua", [0x7f, 0xdb, 0xff]),
    ("teal", [0x39, 0xcc, 0xcc]),
    ("eastern", [0x23, 0x9d, 0xad]),
    ("purple", [0xb1, 0x0d, 0xc9]),
    ("fuchsia", [0xf0, 0x12, 0xbe]),
    ("maroon", [0x85, 0x14, 0x4b]),
    ("red", [0xff, 0x41, 0x36]),
    ("orange", [0xff, 0x85, 0x1b]),
    ("yellow", [0xff, 0xdc, 0x00]),
    ("olive", [0x3d, 0x99, 0x70]),
    ("green", [0x2e, 0xcc, 0x40]),
    ("lime", [0x01, 0xff, 0x70]),
];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// How a run of text is styled. Everything but raw and math nests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub strong: bool,
    pub emph: bool,
    pub raw: bool,
    pub math: bool,
    pub strike: bool,
    pub underline: bool,

    /// The background of highlighted text.
    pub highlight: Option<Color>,

    /// The colour of text written with `text(fill: …)`.
    pub fill: Option<Color>,

    /// Set lower or higher than the line, with `sub` or `super`.
    pub script: Option<Script>,
}

/// An sRGB colour with alpha, as Typst writes `rgb("#rrggbbaa")`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Color(pub [u8; 4]);

/// One displayed run of a block: its text with markers removed, its style and its source bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inline {
    pub text: String,
    pub style: Style,
    pub kind: InlineKind,

    /// The bytes of the source text this run was read from, markers included.
    pub source: Range<usize>,
}

/// One reference found in block text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    /// The referenced page title, as written.
    pub title: String,

    /// The byte range of the whole reference, brackets and hash included.
    pub span: Range<usize>,

    pub kind: ReferenceKind,
}

/// A block written as a fenced raw block: ```` ```lang ```` on the first line, the body, and a
/// closing ```` ``` ```` on the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fence<'a> {
    /// The language after the opening fence, trimmed; empty when none is named.
    pub language: &'a str,

    /// The lines between the fences, without the newline before the closing fence.
    pub body: &'a str,

    /// Whether the closing fence is written yet; while typing a block it often is not.
    pub closed: bool,
}

/// The block markup a block opens with, and how many bytes it takes with its space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prefix {
    pub kind: PrefixKind,
    pub len: usize,
}

/// A Typst function call written in block text: `#name(args)[body]…`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call<'a> {
    pub name: &'a str,

    /// The text between the parentheses, when the call has them.
    pub args: Option<&'a str>,

    /// The bytes of each trailing content block, between its brackets, in the text the call was read from.
    pub bodies: Vec<Range<usize>>,

    /// The bytes after the call's last bracket or parenthesis.
    pub end: usize,
}

/// A part of a Typst call coloured while a block is edited, by its bytes in the block's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallToken {
    pub range: Range<usize>,
    pub kind: CallTokenKind,
}

/// One block reference found in block text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockRef {
    /// The referenced block.
    pub id: NodeId,

    /// The byte range of `((id))`, parentheses included.
    pub span: Range<usize>,

    /// Whether the reference is the target of an `{{embed …}}`.
    pub embed: bool,
}

/* === Enums === */

/// A block written as one Typst layout call with no body, `#columns(2)` or `#grid(columns: 3)`:
/// its child blocks are the columns or cells, drawn side by side and exported as the call's body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout<'a> {
    pub kind: LayoutKind,

    /// How many columns the children are laid out in.
    pub tracks: usize,

    /// The call's arguments as written, passed on unchanged when exporting.
    pub args: &'a str,
}

/// The Typst function a [`Layout`] calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutKind {
    /// `#columns(count)`: each child is one column.
    Columns,

    /// `#grid(columns: n)`: each child is one cell, filled row by row.
    Grid,
}

/// A block written as one callout call, such as `#warning[Mind the gap]` or
/// `#tip(title: "Shortcut")[…]`: a coloured panel with the body read as markup again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Callout<'a> {
    pub kind: CalloutKind,

    /// The `title:` given as a string, when there is one; the panel shows the kind's name without.
    pub title: Option<String>,

    /// The call's arguments as written, passed on unchanged when exporting.
    pub args: Option<&'a str>,

    /// The bytes of the body, between its brackets, in the block's text.
    pub body: Range<usize>,
}

/// The kinds of callout panel, each a function of Kastalia's Typst helpers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CalloutKind {
    Note,
    Info,
    Tip,
    Success,
    Warning,
    Danger,
    Example,
    Question,
}

/// What a block is as a whole. The app and every export match on it, so a new type of block is
/// named here and the compiler then asks each of them what to do with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockType<'a> {
    /// The D2 source of a diagram.
    Diagram(&'a str),

    /// The strokes of a drawing, as `kastalia-ink` writes them.
    Drawing(&'a str),

    /// A query, shown as its results.
    Query(&'a str),

    /// Any other fence, shown as code.
    Code(Fence<'a>),

    Embed(Embed),

    Layout(Layout<'a>),

    /// Inline markup: a paragraph, a heading, a numbered item or a callout.
    Text,
}

/// What a block written as one `{{embed …}}` shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Embed {
    /// A block and its children, by its label.
    Label(String),

    /// A block and its children, by its id, as text written before labels embeds one.
    Block(NodeId),

    /// A page's blocks, by the page's title as written.
    Page(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InlineKind {
    Plain,
    Reference {
        title: String,
        kind: ReferenceKind,
    },
    /// A web address written out, which opens in the browser.
    Url(String),
    /// Text that links to a web address, written `#link("url")[text]`.
    Link(String),
    /// A Typst function call this does not draw as text, as written: the app typesets it with Typst.
    Typst,
    /// A reference to one block, shown as that block's text. The run's text is the id until a view
    /// replaces it.
    BlockRef(NodeId),
    /// A reference to the block labelled `name`, written `@name`, shown as that block's text until
    /// a view replaces it; `custom` when it is written `@name[text]`, whose text it shows instead.
    Label {
        name: String,
        custom: bool,
    },
    /// A position in a recording, shown as a compact time.
    Timestamp {
        millis: u64,
        target: Option<Target>,
    },
    /// One of Kastalia's [`VARIABLES`], written `#today`, filled in when a template is inserted.
    Variable(String),
    /// A file, written `#file("blob:…", name: "plan.pdf", size: 48213)`; the run's text is its name.
    /// See [`crate::file_block`].
    File(Box<InlineFile>),
}

/// The block a timestamp names: by its label, `<name>`, or by its id, `((id))`, as text written
/// before labels names one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Label(String),
    Id(NodeId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReferenceKind {
    Link,
    Tag,
}

/// What a [`CallToken`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallTokenKind {
    /// A function's name: `#name` in markup, or a name called inside an argument list.
    Function,
    /// An argument's name, before its colon.
    Argument,
    String,
    /// A number, with its unit if it has one, such as `2pt` or `50%`.
    Number,
    /// A bare tag, `#rust`, or a call of the `tag` function's name.
    Tag,
    /// One of Kastalia's template variables, such as `#today`.
    Variable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrefixKind {
    /// `=` to `======`: a heading of level one to six.
    Heading(u8),
    /// `+`: an item of a numbered list.
    Numbered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Script {
    Sub,
    Super,
}

/* === Traits === */

/* === Implementations === */

impl CalloutKind {
    pub const ALL: [Self; 8] =
        [Self::Note, Self::Info, Self::Tip, Self::Success, Self::Warning, Self::Danger, Self::Example, Self::Question];

    /// The Typst function that draws it, such as `warning`, which is also its slash command.
    pub fn function(self) -> &'static str {
        match self {
            Self::Note => "note",
            Self::Info => "info",
            Self::Tip => "tip",
            Self::Success => "success",
            Self::Warning => "warning",
            Self::Danger => "danger",
            Self::Example => "example",
            Self::Question => "question",
        }
    }

    /// The name a panel without a title shows, in Title Case.
    pub fn title(self) -> &'static str {
        match self {
            Self::Note => "Note",
            Self::Info => "Info",
            Self::Tip => "Tip",
            Self::Success => "Success",
            Self::Warning => "Warning",
            Self::Danger => "Danger",
            Self::Example => "Example",
            Self::Question => "Question",
        }
    }

    pub fn from_function(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.function() == name)
    }
}

impl Call<'_> {
    /// Reads the position and optional recording of a timestamp call.
    pub fn timestamp(&self) -> Option<(u64, Option<Target>)> {
        if self.name != "time" || !self.bodies.is_empty() {
            return None;
        }
        let mut args = self.args?.split(',').map(str::trim);
        let millis = position(args.next()?)?;
        let target = match args.next() {
            None => None,
            Some(text) if text.len() == ID_LEN + 4 && text.starts_with("((") => Some(Target::Id(block_id(text)?)),
            Some(text) => Some(Target::Label(label_at(text).filter(|name| name.len() + 2 == text.len())?.to_owned())),
        };
        args.next().is_none().then_some((millis, target))
    }
}

impl Color {
    /// The colour a Typst expression names: a named colour such as `red`, `rgb("#f80")`,
    /// `rgb("#ff8800")`, `rgb("#ff880080")` or `rgb(255, 136, 0)`.
    pub fn parse(expression: &str) -> Option<Self> {
        let expression = expression.trim();
        if let Some((_, [red, green, blue])) = NAMED.iter().find(|(name, _)| *name == expression) {
            return Some(Self([*red, *green, *blue, 0xff]));
        }
        let inner = expression.strip_prefix("rgb(")?.strip_suffix(')')?.trim();
        if let Some(hex) = inner.strip_prefix('"').and_then(|inner| inner.strip_suffix('"')) {
            return Self::hex(hex.strip_prefix('#').unwrap_or(hex));
        }
        let channels: Vec<u8> = inner.split(',').map(|part| part.trim().parse::<u8>()).collect::<Result<_, _>>().ok()?;
        match channels[..] {
            [red, green, blue] => Some(Self([red, green, blue, 0xff])),
            [red, green, blue, alpha] => Some(Self([red, green, blue, alpha])),
            _ => None,
        }
    }

    fn hex(hex: &str) -> Option<Self> {
        if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let digit = |index: usize| u8::from_str_radix(&hex[index..=index], 16).ok();
        let pair = |index: usize| u8::from_str_radix(&hex[index..index + 2], 16).ok();
        match hex.len() {
            3 | 4 => {
                let mut channels = [0xff; 4];
                for (index, channel) in channels.iter_mut().enumerate().take(hex.len()) {
                    *channel = digit(index)? * 17;
                }
                Some(Self(channels))
            }
            6 | 8 => {
                let mut channels = [0xff; 4];
                for (index, channel) in channels.iter_mut().enumerate().take(hex.len() / 2) {
                    *channel = pair(index * 2)?;
                }
                Some(Self(channels))
            }
            _ => None,
        }
    }

    /// The colour as a Typst expression, `rgb("#rrggbbaa")`.
    pub fn typst(self) -> String {
        let [red, green, blue, alpha] = self.0;
        format!("rgb(\"#{red:02x}{green:02x}{blue:02x}{alpha:02x}\")")
    }
}

impl Script {
    /// The Typst function that sets text this way.
    pub fn function(self) -> &'static str {
        match self {
            Self::Sub => "sub",
            Self::Super => "super",
        }
    }
}

/// The tokenizer's position and open styles.
struct Parser<'a> {
    text: &'a str,
    cursor: usize,

    /// Where reading stops: the text's end, or the closing bracket of the call body being read.
    end: usize,
    style: Style,

    /// The address of the `link` whose text is being read.
    href: Option<String>,
    out: Vec<Inline>,
    pending: String,
    pending_start: usize,

    /// Reads text as Kastalia wrote it before it was plain Typst: `#tag` and `#[[Multi Word]]`
    /// are tags, and `<…>`, `@…` and bare `#name` are plain text. Only the migration reads so.
    legacy: bool,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str, start: usize) -> Self {
        Self {
            text,
            cursor: start,
            end: text.len(),
            style: Style::default(),
            href: None,
            out: Vec::new(),
            pending: String::new(),
            pending_start: start,
            legacy: false,
        }
    }

    fn rest(&self) -> &'a str {
        &self.text[self.cursor..self.end]
    }

    fn previous(&self) -> Option<char> {
        self.text[..self.cursor].chars().next_back()
    }

    fn plain_kind(&self) -> InlineKind {
        match &self.href {
            Some(href) => InlineKind::Link(href.clone()),
            None => InlineKind::Plain,
        }
    }

    /// Ends the plain run being collected, so a style change or reference starts a new one.
    fn flush(&mut self) {
        if !self.pending.is_empty() {
            self.out.push(Inline {
                text: std::mem::take(&mut self.pending),
                style: self.style,
                kind: self.plain_kind(),
                source: self.pending_start..self.cursor,
            });
        }
        self.pending_start = self.cursor;
    }

    fn push(&mut self, text: String, style: Style, kind: InlineKind, end: usize) {
        self.flush();
        self.out.push(Inline {
            text,
            style,
            kind,
            source: self.cursor..end,
        });
        self.cursor = end;
        self.pending_start = end;
    }

    /// A run shown though not written, such as the quotation marks around a `quote`: it takes no
    /// source, so a click on it lands at `at`.
    fn shown(&mut self, text: &str, at: usize) {
        self.flush();
        self.out.push(Inline {
            text: text.to_owned(),
            style: self.style,
            kind: self.plain_kind(),
            source: at..at,
        });
    }

    fn toggle(&mut self, marker: char, width: usize) {
        self.flush();
        match marker {
            '*' => self.style.strong = !self.style.strong,
            _ => self.style.emph = !self.style.emph,
        }
        self.cursor += width;
        self.pending_start = self.cursor;
    }

    fn run(mut self) -> Vec<Inline> {
        self.read();
        self.out
    }

    /// Reads up to `self.end`, then ends the last plain run.
    fn read(&mut self) {
        while let Some(c) = self.rest().chars().next() {
            if self.step(c) {
                continue;
            }
            self.pending.push(c);
            self.cursor += c.len_utf8();
        }
        self.flush();
    }

    /// Consumes markup at the cursor; returns false when `c` is plain text.
    fn step(&mut self, c: char) -> bool {
        let rest = self.rest();
        match c {
            '\\' => {
                let Some(next) = escape_marker(&rest[1..]) else { return false };
                self.pending.push(next);
                self.cursor += 1 + next.len_utf8();
                true
            }
            '`' | '$' => {
                let Some(end) = rest[1..].find(c) else { return false };
                let inner = rest[1..=end].to_owned();
                let mut style = self.style;
                if c == '`' {
                    style.raw = true
                } else {
                    style.math = true
                }
                let end = self.cursor + end + 2;
                self.push(inner, style, InlineKind::Plain, end);
                true
            }
            '[' => {
                let Some((title, width)) = bracketed(rest) else { return false };
                let kind = InlineKind::Reference {
                    title: title.to_owned(),
                    kind: ReferenceKind::Link,
                };
                self.push(title.to_owned(), self.style, kind, self.cursor + width);
                true
            }
            '#' if self.legacy => self.call() || self.legacy_tag(rest),
            '#' => self.call() || self.variable(rest),
            '@' if !self.legacy => self.label_ref(rest),
            'h' => self.url(rest),
            '(' => {
                let Some(id) = block_id(rest) else { return false };
                self.push(id.to_string(), self.style, InlineKind::BlockRef(id), self.cursor + ID_LEN + 4);
                true
            }
            '{' => self.embed(rest),
            '*' => {
                if self.style.strong {
                    self.toggle('*', 1);
                    return true;
                }
                let opens = rest[1..].chars().next().is_some_and(|next| !next.is_whitespace()) && closes(&rest[1..], '*', false);
                if opens {
                    self.toggle('*', 1);
                }
                opens
            }
            '_' => {
                let boundary_before = self.previous().is_none_or(|previous| !previous.is_alphanumeric());
                if self.style.emph {
                    let boundary_after = rest[1..].chars().next().is_none_or(|next| !next.is_alphanumeric());
                    if boundary_after {
                        self.toggle('_', 1);
                    }
                    return boundary_after;
                }
                let opens =
                    boundary_before && rest[1..].chars().next().is_some_and(|next| !next.is_whitespace()) && closes(&rest[1..], '_', true);
                if opens {
                    self.toggle('_', 1);
                }
                opens
            }
            _ => false,
        }
    }

    /// A Typst call at the cursor: drawn as styled text when it is one this reads, otherwise one
    /// [`InlineKind::Typst`] run of its source.
    fn call(&mut self) -> bool {
        let Some(call) = call(&self.text[..self.end], self.cursor) else { return false };
        let start = self.cursor;
        if let Some((millis, target)) = call.timestamp().filter(|(_, target)| !self.legacy || !matches!(target, Some(Target::Label(_)))) {
            self.push(time_label(millis), self.style, InlineKind::Timestamp { millis, target }, call.end);
            return true;
        }
        if self.native(&call) {
            return true;
        }
        let source = self.text[start..call.end].to_owned();
        self.push(source, Style::default(), InlineKind::Typst, call.end);
        true
    }

    /// Draws `call` as styled text when it is one this reads; false leaves the cursor where it was.
    fn native(&mut self, call: &Call) -> bool {
        let args = call.args.map(str::trim).unwrap_or_default();
        let mut style = self.style;
        let mut href = self.href.clone();
        let mut quote = false;
        match (call.name, call.bodies.len()) {
            ("strong", 1) if args.is_empty() => style.strong = true,
            ("emph", 1) if args.is_empty() => style.emph = true,
            ("strike", 1) if args.is_empty() => style.strike = true,
            ("underline", 1) if args.is_empty() => style.underline = true,
            ("quote", 1) if args.is_empty() => quote = true,
            ("highlight", 1) if args.is_empty() => style.highlight = Some(HIGHLIGHT),
            ("highlight", 1) => match fill(args) {
                Some(color) => style.highlight = Some(color),
                None => return false,
            },
            ("text", 1) => match fill(args) {
                Some(color) => style.fill = Some(color),
                None => return false,
            },
            ("sub" | "super", 1) if args.is_empty() => {
                let body = &self.text[call.bodies[0].clone()];
                // Only Plain Words Are Drawn Lower or Higher; Markup Inside Is Left to Typst.
                if body.is_empty()
                    || body.contains(['\\', '*', '_', '`', '$', '#', '['])
                    || script::map(body, call.name == "super").is_none()
                {
                    return false;
                }
                style.script = Some(if call.name == "sub" { Script::Sub } else { Script::Super });
            }
            ("tag", 0) if !self.legacy => {
                let Some(title) = string_literal(args).map(|title| title.trim().to_owned()).filter(|title| !title.is_empty()) else {
                    return false;
                };
                let kind = InlineKind::Reference {
                    title: title.clone(),
                    kind: ReferenceKind::Tag,
                };
                self.push(format!("#{title}"), self.style, kind, call.end);
                return true;
            }
            (crate::file_block::LANGUAGE, 0) if !self.legacy => {
                let Some(file) = InlineFile::read(args) else { return false };
                self.push(file.file.name.clone(), self.style, InlineKind::File(Box::new(file)), call.end);
                return true;
            }
            ("embed", 0) if !self.legacy => {
                if let Some(name) = label_at(args).filter(|name| name.len() + 2 == args.len()) {
                    let kind = InlineKind::Label { name: name.to_owned(), custom: false };
                    self.push(name.to_owned(), self.style, kind, call.end);
                    return true;
                }
                let Some(title) = string_literal(args).map(|title| title.trim().to_owned()).filter(|title| !title.is_empty()) else {
                    return false;
                };
                let kind = InlineKind::Reference {
                    title: title.clone(),
                    kind: ReferenceKind::Link,
                };
                self.push(title, self.style, kind, call.end);
                return true;
            }
            ("link", 0 | 1) => {
                let Some(url) = string_literal(args) else { return false };
                if url.is_empty() {
                    return false;
                }
                href = Some(url.clone());
                if call.bodies.is_empty() {
                    self.push(url.clone(), self.style, InlineKind::Link(url), call.end);
                    return true;
                }
            }
            _ => return false,
        }
        let body = call.bodies[0].clone();
        self.flush();
        let (saved_style, saved_href, saved_end) = (self.style, std::mem::replace(&mut self.href, href), self.end);
        self.style = style;
        if quote {
            self.shown("\u{201c}", body.start);
        }
        self.cursor = body.start;
        self.pending_start = body.start;
        self.end = body.end;
        self.read();
        if quote {
            self.shown("\u{201d}", body.end);
        }
        self.style = saved_style;
        self.href = saved_href;
        self.end = saved_end;
        self.cursor = call.end;
        self.pending_start = call.end;
        true
    }

    fn url(&mut self, rest: &'a str) -> bool {
        let Some(address) = url_at(rest, self.previous()) else { return false };
        self.push(address.to_owned(), self.style, InlineKind::Url(address.to_owned()), self.cursor + address.len());
        true
    }

    /// An `{{embed ((id))}}` or `{{embed [[Page]]}}`: the braces and the word are hidden, and the
    /// reference inside is read as it would be on its own.
    fn embed(&mut self, rest: &'a str) -> bool {
        let Some((inner, width)) = embed_target(rest) else { return false };
        let lead = inner.as_ptr() as usize - rest.as_ptr() as usize;
        self.flush();
        self.cursor += lead;
        self.pending_start = self.cursor;
        let start = self.cursor;
        let consumed = match inner.as_bytes()[0] {
            b'(' => self.step('('),
            _ => self.step('['),
        };
        debug_assert!(consumed && self.cursor == start + inner.len());
        self.cursor = start - lead + width;
        self.pending_start = self.cursor;
        true
    }

    /// A reference to a labelled block, `@name`, or `@name[text]` with the text to show.
    fn label_ref(&mut self, rest: &'a str) -> bool {
        if self.previous().is_some_and(|previous| previous.is_alphanumeric() || previous == '_') {
            return false;
        }
        let Some(name) = reference_at(rest) else { return false };
        let after = self.cursor + 1 + name.len();
        if self.text[after..self.end].starts_with('[')
            && let Some(close) = scan(&self.text[..self.end], after, Bracket::Custom)
        {
            let shown = self.text[after + 1..close].to_owned();
            let kind = InlineKind::Label { name: name.to_owned(), custom: true };
            self.push(shown, self.style, kind, close + 1);
            return true;
        }
        let kind = InlineKind::Label { name: name.to_owned(), custom: false };
        self.push(name.to_owned(), self.style, kind, after);
        true
    }

    /// A tag as Kastalia wrote it before it was plain Typst: `#[[Multi Word]]`, or a bare `#name` up to a space
    /// or punctuation, which may be `#to-do` or `#Projects/Acme` from before bare tags were letters
    /// and digits; at least one letter makes it a tag, so `#42` stays text.
    fn legacy_tag(&mut self, rest: &'a str) -> bool {
        if !self.previous().is_none_or(char::is_whitespace) {
            return false;
        }
        if let Some((title, width)) = bracketed(&rest[1..]) {
            let kind = InlineKind::Reference {
                title: title.to_owned(),
                kind: ReferenceKind::Tag,
            };
            self.push(format!("#{title}"), self.style, kind, self.cursor + width + 1);
            return true;
        }
        let end = rest[1..].find(|c: char| c.is_whitespace() || TAG_END.contains(&c)).unwrap_or(rest.len() - 1);
        let title = &rest[1..=end];
        // Text Already Written the New Way Is Left Alone: a Variable, or Typst's `#sym.arrow`.
        let field = rest[end + 1..].strip_prefix('.').is_some_and(|after| after.starts_with(char::is_alphabetic));
        let variable = matches!(title, "today" | "yesterday" | "tomorrow" | "time");
        if end == 0 || !title.chars().any(char::is_alphabetic) || field || variable {
            return false;
        }
        let kind = InlineKind::Reference {
            title: title.to_owned(),
            kind: ReferenceKind::Tag,
        };
        self.push(format!("#{title}"), self.style, kind, self.cursor + end + 1);
        true
    }

    /// A bare `#name` or `#name.field`: a tag, a Kastalia variable, or Typst's own, typeset like a
    /// call.
    fn variable(&mut self, rest: &'a str) -> bool {
        let len = name_len(&rest[1..]);
        if len == 0 {
            return false;
        }
        let name = &rest[1..=len];
        let end = self.cursor + 1 + len;
        if VARIABLES.contains(&name) {
            self.push(format!("#{name}"), self.style, InlineKind::Variable(name.to_owned()), end);
        } else if tag_name(name) {
            let kind = InlineKind::Reference {
                title: name.to_owned(),
                kind: ReferenceKind::Tag,
            };
            self.push(format!("#{name}"), self.style, kind, end);
        } else {
            self.push(format!("#{name}"), Style::default(), InlineKind::Typst, end);
        }
        true
    }
}

/* === Public Functions === */

/// Splits block text into styled runs, for rendering. A fenced raw block is one raw run of its body.
pub fn parse(text: &str) -> Vec<Inline> {
    if let Some(fence) = fence(text) {
        let start = fence.body.as_ptr() as usize - text.as_ptr() as usize;
        return vec![Inline {
            text: fence.body.to_owned(),
            style: Style { raw: true, ..Style::default() },
            kind: InlineKind::Plain,
            source: start..start + fence.body.len(),
        }];
    }
    // A Callout's Body Is the Block's Text: Its Links, Tags and References Count, and It Shows in Place.
    if let Some(callout) = callout(text) {
        let mut parser = Parser::new(text, callout.body.start);
        parser.end = callout.body.end;
        return parser.run();
    }
    let start = prefix(text).map_or(0, |prefix| prefix.len);
    Parser::new(text, start).run()
}

/// Whether `name` can be a block's label, written `<name>` and referenced as `@name`: letters,
/// digits, `-`, `_`, `.` and `:`, at least one a letter, not ending in `.` or `:`.
pub fn label_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(label_char) && name.chars().any(char::is_alphabetic) && !name.ends_with(['.', ':'])
}

/// Whether `name` can be written as a bare tag, `#name`: a Typst identifier (letters, digits, `_`
/// and `-`, opening with a letter or `_`) with at least one letter, that neither Kastalia's
/// [`VARIABLES`] nor Typst's own scope already name. Any other tag is written `#tag("Name")`.
pub fn tag_name(name: &str) -> bool {
    name_len(name) == name.len()
        && !name.contains('.')
        && name.chars().any(char::is_alphabetic)
        && !VARIABLES.contains(&name)
        && TYPST_SCOPE.binary_search(&name).is_err()
}

/// A tag as written: `#rust`, or `#tag("Machine Learning")` for a name that is not a [`tag_name`].
pub fn tag_markup(title: &str) -> String {
    if tag_name(title) { format!("#{title}") } else { format!("#tag({})", typst_string(title)) }
}

/// `text` written as a Typst string literal.
pub fn typst_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `text` as Kastalia writes it now that it is plain Typst, when it was written before: tags
/// `#[[Machine Learning]]`, `#Projects/Acme` or `#quote` become `#tag("Machine Learning")` and so on
/// (`#rust` stays), template placeholders `<% today %>` become `#today`, and a bare `#name` that
/// was text before, such as the one in `a#b`, is escaped so it reads as it did; `None` when nothing
/// changes.
pub fn from_legacy(text: &str) -> Option<String> {
    if fence(text).is_some() || !text.contains(['#', '<', '@']) {
        return None;
    }
    let start = prefix(text).map_or(0, |prefix| prefix.len);
    let mut parser = Parser::new(text, start);
    parser.legacy = true;
    let mut edits: Vec<(Range<usize>, String)> = parser
        .run()
        .into_iter()
        .filter_map(|inline| match inline.kind {
            InlineKind::Reference { title, kind: ReferenceKind::Tag } => Some((inline.source, tag_markup(&title))),
            _ => None,
        })
        .collect();
    edits.extend(placeholders(text));
    edits.sort_by_key(|(range, _)| range.start);
    let mut out = String::with_capacity(text.len() + 8);
    let mut last = 0;
    for (range, replacement) in &edits {
        if range.start < last {
            continue;
        }
        escape_new(&text[last..range.start], &mut out);
        out.push_str(replacement);
        last = range.end;
    }
    escape_new(&text[last..], &mut out);
    (out != text).then_some(out)
}

/// The block markup `text` opens with: `= ` to `====== ` for a heading, `+ ` for a numbered item.
pub fn prefix(text: &str) -> Option<Prefix> {
    let equals = text.len() - text.trim_start_matches('=').len();
    if (1..=6).contains(&equals) && text[equals..].starts_with(' ') {
        return Some(Prefix {
            kind: PrefixKind::Heading(equals as u8),
            len: equals + 1,
        });
    }
    text.starts_with("+ ").then_some(Prefix { kind: PrefixKind::Numbered, len: 2 })
}

/// The Typst function call starting with the `#` at byte `at` of `text`: a name directly followed by
/// a parenthesized argument list, content blocks in brackets, or both. `None` when the name is not
/// followed by one, or a bracket is never closed, so the text stays a tag or plain text.
pub fn call(text: &str, at: usize) -> Option<Call<'_>> {
    let rest = text.get(at..)?.strip_prefix('#')?;
    let name_end = name_len(rest);
    if name_end == 0 {
        return None;
    }
    let name = &rest[..name_end];
    let mut cursor = at + 1 + name_end;
    let mut args = None;
    if text[cursor..].starts_with('(') {
        let close = scan(text, cursor, Bracket::Arguments)?;
        args = Some(&text[cursor + 1..close]);
        cursor = close + 1;
    }
    let mut bodies = Vec::new();
    while text[cursor..].starts_with('[') {
        let close = scan(text, cursor, Bracket::Content)?;
        bodies.push(cursor + 1..close);
        cursor = close + 1;
    }
    (args.is_some() || !bodies.is_empty()).then_some(Call { name, args, bodies, end: cursor })
}

/// The parts of Typst calls in `text` to colour while it is edited: each `#name` directly followed
/// by a bracket or parenthesis, as typed, even before the call is closed, and inside a closed
/// argument list its argument names, strings, numbers and the functions it calls. Raw and math
/// spans, escapes and fenced blocks hold none.
pub fn call_tokens(text: &str) -> Vec<CallToken> {
    let mut out = Vec::new();
    if fence(text).is_some() {
        return out;
    }
    let mut index = prefix(text).map_or(0, |prefix| prefix.len);
    while let Some(c) = text[index..].chars().next() {
        match c {
            '\\' => {
                index += 1 + text[index + 1..].chars().next().map_or(0, char::len_utf8);
                continue;
            }
            '`' | '$' => {
                if let Some(end) = text[index + 1..].find(c) {
                    index += end + 2;
                    continue;
                }
            }
            '#' => {
                let name_end = name_len(&text[index + 1..]);
                let after = index + 1 + name_end;
                // A File Is Shown as a Card, Not as Its Call.
                if let Some(end) = file_end(text, index) {
                    index = end;
                    continue;
                }
                if name_end > 0 && text[after..].starts_with(['(', '[']) {
                    out.push(CallToken {
                        range: index..after,
                        kind: CallTokenKind::Function,
                    });
                    if text[after..].starts_with('(')
                        && let Some(close) = scan(text, after, Bracket::Arguments)
                    {
                        code_tokens(text, after + 1..close, &mut out);
                        index = close + 1;
                    } else {
                        index = after;
                    }
                    continue;
                }
                // A Bare Name Is a Tag or a Template Variable; Typst's Own Names Are Left Plain.
                let name = &text[index + 1..after];
                let kind = match () {
                    _ if name_end == 0 => None,
                    _ if VARIABLES.contains(&name) => Some(CallTokenKind::Variable),
                    _ if tag_name(name) => Some(CallTokenKind::Tag),
                    _ => None,
                };
                if let Some(kind) = kind {
                    out.push(CallToken { range: index..after, kind });
                    index = after;
                    continue;
                }
            }
            _ => {}
        }
        index += c.len_utf8();
    }
    out
}

/// The function a call in `text` names at byte `offset`, with the bytes of its name: the `#name`
/// of a call, or a function called inside an argument list. The name is given without its hash.
pub fn call_name_at(text: &str, offset: usize) -> Option<(Range<usize>, &str)> {
    call_tokens(text)
        .into_iter()
        .filter(|token| token.kind == CallTokenKind::Function)
        .find(|token| token.range.start <= offset && offset <= token.range.end)
        .map(|token| (token.range.clone(), text[token.range].trim_start_matches('#')))
}

/// Text with Markdown habits written in Kastalia's form: `**strong**` as `*strong*`, `~~gone~~` as
/// `#strike[gone]`, `==marked==` as `#highlight[marked]` and `[label](https://…)` as
/// `#link("https://…")[label]`. Raw and math spans, references and calls are left as written.
pub fn from_habits(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while cursor < text.len() {
        if let Some((end, replacement)) = habit(text, cursor, false) {
            out.push_str(&replacement);
            cursor = end;
            continue;
        }
        let skip = skip_atomic(text, cursor);
        out.push_str(&text[cursor..skip]);
        cursor = skip;
    }
    out
}

/// The Markdown habit that ends at byte `caret` of `text`, just typed: the bytes it spans and the
/// Kastalia form that replaces them.
pub fn habit_before(text: &str, caret: usize) -> Option<(Range<usize>, String)> {
    let line_start = text[..caret].rfind('\n').map_or(0, |index| index + 1);
    let mut cursor = line_start;
    while cursor < caret {
        if let Some((end, replacement)) = habit(text, cursor, true) {
            // Its End Was There Already, as in `#[[T|]]`, so What Was Typed Does Not Finish It.
            if end > caret {
                return None;
            }
            // A Tag Habit Ends Where the Space Typed After It Starts.
            let spaced = text[end..caret].chars().next().is_some_and(char::is_whitespace) && text[end..caret].chars().count() == 1;
            if end == caret || (spaced && text[cursor..].starts_with('#')) {
                return Some((cursor..end, replacement));
            }
            cursor = end;
            continue;
        }
        cursor = skip_atomic(text, cursor);
    }
    None
}

/// The blobs `text` references as `blob:<hash>`, as a word of its own like the pictures on a
/// drawing, or as the string a `#file(…)` call opens with, so garbage collection and sync keep them.
/// A hash is lowercase hexadecimal SHA-256.
pub fn blob_refs(text: &str) -> impl Iterator<Item = &str> {
    text.match_indices("blob:").filter_map(|(at, marker)| {
        let hash = text.get(at + marker.len()..at + marker.len() + HASH_LEN).filter(|hash| is_hash(hash))?;
        let before = text[..at].chars().next_back();
        let after = text[at + marker.len() + HASH_LEN..].chars().next();
        let word = before.is_none_or(char::is_whitespace) && after.is_none_or(char::is_whitespace);
        (word || (before == Some('"') && after == Some('"'))).then_some(hash)
    })
}

/// Whether `text` is a blob's hash: lowercase hexadecimal SHA-256.
pub(crate) fn is_hash(text: &str) -> bool {
    text.len() == HASH_LEN && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

impl<'a> BlockType<'a> {
    pub fn of(text: &'a str) -> Self {
        if let Some(fence) = fence(text) {
            return match fence.language {
                DIAGRAM => Self::Diagram(fence.body),
                DRAWING => Self::Drawing(fence.body),
                crate::query::LANGUAGE => Self::Query(fence.body),
                _ => Self::Code(fence),
            };
        }
        match embed(text) {
            Some(embed) => Self::Embed(embed),
            None => layout(text).map_or(Self::Text, Self::Layout),
        }
    }

    /// Whether the block is written as a fence, whose body is not inline markup.
    pub fn is_fence(&self) -> bool {
        !matches!(self, Self::Embed(_) | Self::Layout(_) | Self::Text)
    }
}

/// The fenced raw block `text` is written as, when it opens with three backticks on a line naming
/// at most a language. A fence closes at the first line that is only three backticks; text after
/// it belongs to the body, so nothing a block holds is ever hidden.
pub fn fence(text: &str) -> Option<Fence<'_>> {
    let rest = text.strip_prefix("```")?;
    let (first, after) = rest.split_once('\n').unwrap_or((rest, ""));
    let language = first.trim();
    if language.contains(char::is_whitespace) || language.contains('`') {
        return None;
    }
    let body_start = text.len() - after.len();
    let mut offset = 0;
    for line in after.split_inclusive('\n') {
        if line.trim_end() == "```" && after[offset + line.len()..].trim().is_empty() {
            let body = after[..offset].strip_suffix('\n').unwrap_or(&after[..offset]);
            return Some(Fence {
                language,
                body: &text[body_start..body_start + body.len()],
                closed: true,
            });
        }
        offset += line.len();
    }
    Some(Fence {
        language,
        body: &text[body_start..],
        closed: false,
    })
}

/// Every page reference in `text`, in order of appearance. Raw and math spans hold none.
pub fn references(text: &str) -> Vec<Reference> {
    parse(text)
        .into_iter()
        .filter_map(|inline| match inline.kind {
            InlineKind::Reference { title, kind } => Some(Reference {
                title: title.trim().to_owned(),
                span: inline.source,
                kind,
            }),
            InlineKind::Plain
            | InlineKind::Url(_)
            | InlineKind::Link(_)
            | InlineKind::Typst
            | InlineKind::BlockRef(_)
            | InlineKind::Timestamp { .. }
            | InlineKind::Label { .. }
            | InlineKind::Variable(_)
            | InlineKind::File(_) => None,
        })
        .collect()
}
/// Every block reference in `text`, embeds included, in order of appearance.
pub fn block_refs(text: &str) -> Vec<BlockRef> {
    parse(text)
        .into_iter()
        .filter_map(|inline| match inline.kind {
            InlineKind::Timestamp { target: Some(Target::Id(id)), .. } => {
                let start = inline.source.start + text[inline.source].find("((")?;
                Some(BlockRef {
                    id,
                    span: start..start + ID_LEN + 4,
                    embed: false,
                })
            }
            InlineKind::BlockRef(id) => Some(BlockRef {
                id,
                embed: text[..inline.source.start].ends_with(EMBED),
                span: inline.source,
            }),
            _ => None,
        })
        .collect()
}

/// The most columns a [`Layout`] draws; Typst takes more, but no screen fits them.
pub const LAYOUT_TRACKS: usize = 12;

/// The layout a block whose whole text is one `#columns(…)` or `#grid(…)` call without a content
/// block lays its children out in. A call with a body is ordinary Typst, typeset as written.
pub fn layout(text: &str) -> Option<Layout<'_>> {
    let text = text.trim();
    let call = call(text, 0).filter(|call| call.end == text.len() && call.bodies.is_empty())?;
    let args = call.args?;
    let parts = arguments(args);
    let named = |name: &str| {
        parts.iter().find_map(|part| part.split_once(':').filter(|(key, _)| key.trim() == name).map(|(_, value)| value.trim()))
    };
    let (kind, tracks) = match call.name {
        "columns" => {
            let positional = parts.iter().map(|part| part.trim()).find(|part| !part.contains(':'));
            let count = positional.or_else(|| named("count")).map_or(Some(2), |count| count.parse::<usize>().ok())?;
            (LayoutKind::Columns, count)
        }
        "grid" => {
            let tracks = match named("columns") {
                None => 1,
                Some(value) => match value.strip_prefix('(').and_then(|value| value.strip_suffix(')')) {
                    Some(list) => arguments(list).iter().filter(|track| !track.trim().is_empty()).count(),
                    None => value.parse::<usize>().ok().unwrap_or(1),
                },
            };
            (LayoutKind::Grid, tracks)
        }
        _ => return None,
    };
    Some(Layout {
        kind,
        tracks: tracks.clamp(1, LAYOUT_TRACKS),
        args,
    })
}

/// The callout a block whose whole text is one call to a callout function with a single body is,
/// such as `#note[Read this first]`. Any other call is ordinary Typst, typeset as written.
pub fn callout(text: &str) -> Option<Callout<'_>> {
    let start = text.len() - text.trim_start().len();
    let end = text.trim_end().len();
    let call = call(text, start).filter(|call| call.end == end && call.bodies.len() == 1)?;
    let kind = CalloutKind::from_function(call.name)?;
    let title = call.args.and_then(|args| {
        arguments(args).into_iter().find_map(|part| {
            let (key, value) = part.split_once(':')?;
            (key.trim() == "title").then(|| string_literal(value.trim())).flatten()
        })
    });
    Some(Callout {
        kind,
        title,
        args: call.args,
        body: call.bodies[0].clone(),
    })
}

/// The top-level arguments of a Typst argument list, split at commas outside brackets and strings.
fn arguments(args: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut quoted, mut start) = (0usize, false, 0);
    let mut chars = args.char_indices();
    while let Some((at, char)) = chars.next() {
        match char {
            '\\' if quoted => {
                chars.next();
            }
            '"' => quoted = !quoted,
            '(' | '[' | '{' if !quoted => depth += 1,
            ')' | ']' | '}' if !quoted => depth = depth.saturating_sub(1),
            ',' if !quoted && depth == 0 => {
                out.push(&args[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    if !args[start..].trim().is_empty() {
        out.push(&args[start..]);
    }
    out
}

/// What a block whose whole text is one `{{embed …}}` embeds.
pub fn embed(text: &str) -> Option<Embed> {
    let text = text.trim();
    if let Some(call) = call(text, 0).filter(|call| call.name == "embed" && call.end == text.len() && call.bodies.is_empty()) {
        let args = call.args?.trim();
        if let Some(name) = label_at(args).filter(|name| name.len() + 2 == args.len()) {
            return Some(Embed::Label(name.to_owned()));
        }
        return string_literal(args).map(|title| title.trim().to_owned()).filter(|title| !title.is_empty()).map(Embed::Page);
    }
    let (inner, width) = embed_target(text)?;
    if width != text.len() {
        return None;
    }
    match block_id(inner) {
        Some(id) => Some(Embed::Block(id)),
        None => bracketed(inner).map(|(title, _)| Embed::Page(title.to_owned())),
    }
}

/// Writes a timestamp, optionally naming the recording it plays by its label.
pub fn timestamp(millis: u64, target: Option<&str>) -> String {
    let time = time_label(millis);
    match target {
        Some(label) => format!("#time({time}, <{label}>)"),
        None => format!("#time({time})"),
    }
}

/// How a reference to the block labelled `label` is written.
pub fn block_ref(label: &str) -> String {
    format!("@{label}")
}

/// How an embed of the block labelled `label` is written.
pub fn block_embed(label: &str) -> String {
    format!("#embed(<{label}>)")
}

/// How an embed of the page titled `title` is written.
pub fn page_embed(title: &str) -> String {
    format!("#embed({})", typst_string(title))
}

/// How a reference to block `id` was written before labels, as imports still write one until the
/// graph gives the block a label.
pub fn id_ref(id: NodeId) -> String {
    format!("(({id}))")
}

/// Every reference to a labelled block in `text`, embeds and timestamps included, in order: the
/// label and the bytes that name it, which a rename rewrites.
pub fn label_refs(text: &str) -> Vec<(String, Range<usize>)> {
    parse(text)
        .into_iter()
        .filter_map(|inline| {
            let source = &text[inline.source.clone()];
            let name = match inline.kind {
                InlineKind::Label { name, .. } => name,
                InlineKind::Timestamp { target: Some(Target::Label(name)), .. } => name,
                _ => return None,
            };
            let offset = if source.starts_with('@') { 1 } else { source.find('<')? + 1 };
            let at = inline.source.start + offset;
            Some((name.clone(), at..at + name.len()))
        })
        .collect()
}

/// Writes literal text as markup, escaping the same markers the parser accepts.
pub fn escape(mut text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    while let Some(ch) = text.chars().next() {
        // The parser keeps every character inside a bare URL, including backslashes.
        if ch == 'h'
            && let Some(address) = url_at(text, out.chars().next_back())
        {
            out.push_str(address);
            text = &text[address.len()..];
            continue;
        }
        if escape_marker(text).is_some() {
            out.push('\\');
        }
        out.push(ch);
        text = &text[ch.len_utf8()..];
    }
    out
}

/// The text a reader sees: markers removed, references shown by their label and files by their name.
pub fn plain(text: &str) -> String {
    parse(text).into_iter().map(|inline| inline.text).collect()
}

/// The key two titles share when they name the same page: the title's
/// [canonical](crate::namespace::canonical) form, lowercased, so spacing around a namespace
/// separator never makes two pages of one.
pub fn normalize(title: &str) -> String {
    match title.contains(crate::namespace::SEPARATOR) {
        true => crate::namespace::canonical(title).to_lowercase(),
        false => title.trim().to_lowercase(),
    }
}

/* === Private Functions === */

/// A backslash escapes an opening parenthesis only where a block reference can start.
fn escape_marker(rest: &str) -> Option<char> {
    let ch = rest.chars().next()?;
    (ESCAPABLE.contains(&ch) || block_id(rest).is_some()).then_some(ch)
}

/// The bare URL at the start of `rest`, excluding trailing punctuation.
fn url_at(rest: &str, previous: Option<char>) -> Option<&str> {
    if !previous.is_none_or(|previous| previous.is_whitespace() || matches!(previous, '(' | '<' | '"' | '\'')) {
        return None;
    }
    if !(rest.starts_with("https://") || rest.starts_with("http://")) {
        return None;
    }
    let mut end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    while let Some(last) = rest[..end].chars().next_back() {
        let unbalanced = last == ')' && rest[..end].matches('(').count() < rest[..end].matches(')').count();
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '"' | '\'' | '>') || unbalanced {
            end -= last.len_utf8();
        } else {
            break;
        }
    }
    let address = &rest[..end];
    if address.trim_start_matches("https://").trim_start_matches("http://").is_empty() {
        return None;
    }
    Some(address)
}

/// The bytes of the Typst identifier, with any `.field`s, that `rest` opens with; 0 when none.
fn name_len(rest: &str) -> usize {
    let mut name_end = 0;
    for (index, c) in rest.char_indices() {
        let valid = if index == 0 {
            c.is_alphabetic() || c == '_'
        } else {
            c.is_alphanumeric() || matches!(c, '_' | '-') || (c == '.' && rest[index + 1..].starts_with(|next: char| next.is_alphabetic()))
        };
        if !valid {
            break;
        }
        name_end = index + c.len_utf8();
    }
    // A Hyphen Ending the Name Is Text After It, as in `#yesterday-#tomorrow`.
    rest[..name_end].trim_end_matches('-').len()
}

/// Whether `c` may be part of a label, as Typst reads one.
fn label_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':')
}

/// The name of the label, `<name>`, that `rest` opens with.
fn label_at(rest: &str) -> Option<&str> {
    let inner = rest.strip_prefix('<')?;
    let end = inner.find(|c: char| !label_char(c))?;
    let name = &inner[..end];
    (inner[end..].starts_with('>') && name.chars().any(char::is_alphabetic)).then_some(name)
}

/// The label a reference, `@name`, at the start of `rest` names; a `.` or `:` ending it ends the
/// sentence instead, as in Typst.
fn reference_at(rest: &str) -> Option<&str> {
    let inner = rest.strip_prefix('@')?;
    let end = inner.find(|c: char| !label_char(c)).unwrap_or(inner.len());
    let name = inner[..end].trim_end_matches(['.', ':']);
    name.chars().any(char::is_alphabetic).then_some(name)
}

/// The template placeholders in `text` written the way Kastalia wrote them before variables were
/// Typst's, `<% today %>`, with the variable each becomes, `#today`. Unknown ones stay as written.
fn placeholders(text: &str) -> Vec<(Range<usize>, String)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(open) = text[from..].find("<%").map(|at| from + at) {
        let Some(close) = text[open + 2..].find("%>").map(|at| open + 2 + at) else { break };
        let name = text[open + 2..close].split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        let variable = match name.as_str() {
            "today" | "yesterday" | "tomorrow" | "time" => Some(format!("#{name}")),
            "page" | "current page" => Some("#page.title".to_owned()),
            _ => None,
        };
        if let Some(variable) = variable {
            out.push((open..close + 2, variable));
        }
        from = close + 2;
    }
    out
}

/// Appends `text` to `out` with a backslash before each bare `#name`, so text written before a
/// bare name was markup reads as it did.
fn escape_new(text: &str, out: &mut String) {
    let mut last = 0;
    for inline in Parser::new(text, 0).run() {
        // After a Space a Bare Name Was a Tag, Converted Already, or Is Left Alone as the New Way Writes It.
        let glued = text[..inline.source.start].chars().next_back().is_some_and(|previous| !previous.is_whitespace());
        let bare = glued && text[inline.source.clone()].starts_with('#') && call(text, inline.source.start).is_none();
        // A Variable Is Left as It Is: Converting Writes Them, So Converted Text Converts to Itself.
        let new = bare && matches!(inline.kind, InlineKind::Reference { kind: ReferenceKind::Tag, .. } | InlineKind::Typst);
        if new {
            out.push_str(&text[last..inline.source.start]);
            out.push('\\');
            last = inline.source.start;
        }
    }
    out.push_str(&text[last..]);
}

fn time_label(millis: u64) -> String {
    let minutes = millis / 60_000;
    let seconds = millis / 1000 % 60;
    let mut label =
        if minutes < 60 { format!("{minutes}:{seconds:02}") } else { format!("{}:{:02}:{seconds:02}", minutes / 60, minutes % 60) };
    let fraction = millis % 1000;
    if fraction != 0 {
        label.push_str(&format!(".{fraction:03}"));
    }
    label
}

fn position(text: &str) -> Option<u64> {
    fn digits(field: &str) -> Option<u64> {
        if !field.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        field.parse().ok()
    }

    fn pair(field: &str) -> Option<u64> {
        digits(field).filter(|value| field.len() == 2 && *value < 60)
    }

    let (whole, fraction) = match text.split_once('.') {
        None => (text, 0),
        Some((whole, part)) if (1..=3).contains(&part.len()) => (whole, digits(part)? * 10_u64.pow(3 - part.len() as u32)),
        _ => return None,
    };
    let (prefix, seconds) = whole.rsplit_once(':')?;
    let minutes = match prefix.split_once(':') {
        Some((hours, minutes)) => digits(hours)?.checked_mul(60)?.checked_add(pair(minutes)?)?,
        None => digits(prefix)?,
    };
    minutes.checked_mul(60_000)?.checked_add(pair(seconds)? * 1000 + fraction)
}

/// The tokens of Typst code in `range` of `text`, an argument list: names before a colon are
/// arguments, names before a parenthesis are functions, and strings and numbers with their units.
/// A content block inside is markup again, so calls in it are read as in block text.
fn code_tokens(text: &str, range: Range<usize>, out: &mut Vec<CallToken>) {
    let bytes = text.as_bytes();
    let mut index = range.start;
    while index < range.end {
        let Some(c) = text[index..range.end].chars().next() else { break };
        if c == '(' && block_id(&text[index..range.end]).is_some() {
            // A Block Reference Is One Id, Not Numbers and Names.
            index += ID_LEN + 4;
        } else if c == '"' {
            let mut at = index + 1;
            while at < range.end && bytes[at] != b'"' {
                at += if bytes[at] == b'\\' { 2 } else { 1 };
            }
            let end = (at + 1).min(range.end);
            out.push(CallToken {
                range: index..end,
                kind: CallTokenKind::String,
            });
            index = end;
        } else if c.is_ascii_digit() || (c == '.' && text[index + 1..range.end].starts_with(|next: char| next.is_ascii_digit())) {
            let len = text[index..range.end].find(|c: char| !(c.is_alphanumeric() || c == '.' || c == '%')).unwrap_or(range.end - index);
            out.push(CallToken {
                range: index..index + len,
                kind: CallTokenKind::Number,
            });
            index += len;
        } else if c.is_alphabetic() || c == '_' {
            let len = name_len(&text[index..range.end]);
            let after = text[index + len..range.end].trim_start();
            let kind = if after.starts_with(':') {
                Some(CallTokenKind::Argument)
            } else if after.starts_with('(') && after.len() == text[index + len..range.end].len() {
                Some(CallTokenKind::Function)
            } else {
                None
            };
            if let Some(kind) = kind {
                out.push(CallToken { range: index..index + len, kind });
            }
            index += len;
        } else if c == '[' {
            let Some(close) = scan(text, index, Bracket::Content).filter(|close| *close < range.end) else { break };
            for token in call_tokens(&text[index + 1..close]) {
                out.push(CallToken {
                    range: token.range.start + index + 1..token.range.end + index + 1,
                    kind: token.kind,
                });
            }
            index = close + 1;
        } else {
            index += c.len_utf8();
        }
    }
}

enum Bracket {
    Arguments,
    Content,
    Custom,
}

/// The byte of the matching bracket. Typst content can contain nested calls,
/// as in a quote attribution. Custom text in `@name[…]` is plain and leaves
/// such calls to the inline parser, so a timestamp remains interactive.
fn scan(text: &str, open: usize, bracket: Bracket) -> Option<usize> {
    let close = match bracket {
        Bracket::Arguments => ')',
        Bracket::Content | Bracket::Custom => ']',
    };
    let mut stack = vec![close];
    let mut index = open + 1;
    let bytes = text.as_bytes();
    while index < text.len() {
        let c = text[index..].chars().next()?;
        let markup = stack.last() == Some(&']');
        match c {
            '\\' if markup => {
                index += 1 + text[index + 1..].chars().next().map_or(0, char::len_utf8);
                continue;
            }
            '`' | '$' if markup => {
                let end = text[index + 1..].find(c)?;
                index += end + 2;
                continue;
            }
            '#' if markup && !matches!(bracket, Bracket::Custom) => {
                let rest = &text[index + 1..];
                let name = name_len(rest);
                if name > 0 && rest[name..].starts_with('(') {
                    stack.push(')');
                    index += name + 2;
                    continue;
                }
            }
            '"' if !markup => {
                let mut at = index + 1;
                loop {
                    match *bytes.get(at)? {
                        b'\\' => at += 2,
                        b'"' => break,
                        _ => at += 1,
                    }
                }
                index = at + 1;
                continue;
            }
            '(' if !markup => stack.push(')'),
            '{' if !markup => stack.push('}'),
            '[' => stack.push(']'),
            ')' | '}' | ']' => {
                if stack.pop() != Some(c) {
                    return None;
                }
                if stack.is_empty() {
                    return Some(index);
                }
            }
            _ => {}
        }
        index += c.len_utf8();
    }
    None
}

/// The colour of a `fill: …` argument list, the only argument `text` and `highlight` are drawn with.
fn fill(args: &str) -> Option<Color> {
    Color::parse(args.trim().strip_prefix("fill")?.trim_start().strip_prefix(':')?)
}

/// The value of a Typst string literal that is the whole of `text`.
pub(crate) fn string_literal(text: &str) -> Option<String> {
    let inner = text.trim().strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                escaped @ ('\\' | '"') => out.push(escaped),
                _ => return None,
            },
            '"' => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

/// Where the `#file(…)` call starting at byte `at` of `text` ends, when one does.
fn file_end(text: &str, at: usize) -> Option<usize> {
    let call = text[at..].starts_with("#file(").then(|| call(text, at)).flatten()?;
    InlineFile::read(call.args?).filter(|_| call.bodies.is_empty()).map(|_| call.end)
}

/// Where plain reading continues after the byte at `cursor`: past a whole raw or math span, an
/// escape, a reference or a call, so habits are never read inside one.
fn skip_atomic(text: &str, cursor: usize) -> usize {
    let rest = &text[cursor..];
    let c = rest.chars().next().unwrap_or_default();
    let next = cursor + c.len_utf8();
    match c {
        '\\' => next + rest[1..].chars().next().map_or(0, char::len_utf8),
        '`' | '$' => rest[1..].find(c).map_or(next, |end| cursor + end + 2),
        '[' => bracketed(rest).map_or(next, |(_, width)| cursor + width),
        '#' => call(text, cursor).map_or(next, |call| call.end),
        _ => next,
    }
}

/// A Markdown habit starting at byte `start` of `text`: where it ends and its Kastalia form.
fn habit(text: &str, start: usize, typing: bool) -> Option<(usize, String)> {
    let rest = &text[start..];
    let previous = text[..start].chars().next_back();
    if previous == Some('\\') {
        return None;
    }
    if rest.starts_with('#') && previous.is_none_or(char::is_whitespace) {
        return tag_habit(text, start, typing);
    }
    for (marker, open, close) in [("**", "*", "*"), ("~~", "#strike[", "]"), ("==", "#highlight[", "]")] {
        let Some(after) = rest.strip_prefix(marker) else { continue };
        // A Tripled Marker Is Not This Habit.
        if after.starts_with(&marker[..1]) || previous == marker.chars().next() {
            continue;
        }
        let end = after.find(marker)?;
        let inner = &after[..end];
        let valid = !inner.is_empty()
            && !inner.contains('\n')
            && !inner.starts_with(char::is_whitespace)
            && !inner.ends_with(char::is_whitespace)
            && !inner.contains(&marker[..1]);
        return valid.then(|| (start + marker.len() * 2 + end, format!("{open}{}{close}", from_habits(inner))));
    }
    if rest.starts_with('[') && !rest.starts_with("[[") && previous != Some('[') && previous != Some('#') {
        let label_end = rest.find(']')?;
        let label = &rest[1..label_end];
        let after = rest[label_end + 1..].strip_prefix('(')?;
        let url_end = after.find(')')?;
        let url = &after[..url_end];
        let valid = !label.is_empty()
            && !label.contains(['[', '\n'])
            && !url.is_empty()
            && !url.contains(char::is_whitespace)
            && !url.contains(['"', '\\', '(']);
        return valid.then(|| (start + label_end + 2 + url_end + 1, format!("#link(\"{url}\")[{}]", from_habits(label))));
    }
    None
}

/// A tag written as Markdown and older Kastalia write one, starting at byte `start` of `text`:
/// `#[[Machine Learning]]`, or a bare `#name` that is not a Typst name, such as `#Projects/Acme` or
/// `#quote`, followed by a space (while `typing`) or the end of the text. A variable, a field such as
/// `#sym.arrow` and a call stay as written.
fn tag_habit(text: &str, start: usize, typing: bool) -> Option<(usize, String)> {
    let rest = &text[start + 1..];
    if let Some((title, width)) = bracketed(rest) {
        return Some((start + 1 + width, tag_markup(title)));
    }
    if call(text, start).is_some() {
        return None;
    }
    let end = rest.find(|c: char| c.is_whitespace() || TAG_END.contains(&c)).unwrap_or(rest.len());
    let word = &rest[..end];
    let closed = match rest[end..].chars().next() {
        Some(next) => next.is_whitespace(),
        None => !typing,
    };
    let valid = closed && word.chars().any(char::is_alphabetic) && !word.contains('.') && !tag_name(word) && !VARIABLES.contains(&word);
    valid.then(|| (start + 1 + end, tag_markup(word)))
}

/// A `[[title]]` at the start of `text`: its trimmed title and the bytes it spans.
fn bracketed(text: &str) -> Option<(&str, usize)> {
    let inner = text.strip_prefix("[[")?;
    let end = inner.find("]]")?;
    let title = &inner[..end];
    (!title.contains("[[") && !title.trim().is_empty()).then_some((title.trim(), end + 4))
}

/// The block id of a `((id))` at the start of `text`.
fn block_id(text: &str) -> Option<NodeId> {
    let inner = text.strip_prefix("((")?;
    let id = inner.get(..ID_LEN)?;
    if !inner[ID_LEN..].starts_with("))") || !id.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b'-') {
        return None;
    }
    NodeId::parse(id)
}

/// The target of an `{{embed …}}` at the start of `text`, trimmed, and the bytes the embed spans,
/// when it is exactly one `((id))` or `[[title]]`.
fn embed_target(text: &str) -> Option<(&str, usize)> {
    let after = text.strip_prefix(EMBED)?;
    let end = after.find("}}")?;
    let inner = after[..end].trim();
    let whole = match block_id(inner) {
        Some(_) => inner.len() == ID_LEN + 4,
        None => bracketed(inner).is_some_and(|(_, width)| width == inner.len()),
    };
    whole.then_some((inner, EMBED.len() + end + 2))
}

/// Whether `text` holds a closing `marker` preceded by a non-space, before any raw or math span.
fn closes(text: &str, marker: char, word_boundary: bool) -> bool {
    let mut previous: Option<char> = None;
    let mut chars = text.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if c == '\\' {
            chars.next();
            previous = None;
            continue;
        }
        if c == marker && previous.is_some_and(|previous| !previous.is_whitespace()) {
            let after = text[index + c.len_utf8()..].chars().next();
            if !word_boundary || after.is_none_or(|after| !after.is_alphanumeric()) {
                return true;
            }
        }
        previous = Some(c);
    }
    false
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_block_callout_call_is_a_callout_with_its_body_and_title() {
        let text = "#warning[Mind *the* gap]";
        let found = callout(text).unwrap();
        assert_eq!(found.kind, CalloutKind::Warning);
        assert_eq!(&text[found.body.clone()], "Mind *the* gap");
        assert_eq!(found.title, None);
        let text = "  #tip(title: \"Say \\\"hi\\\"\")[Press Tab] ";
        let found = callout(text).unwrap();
        assert_eq!(found.kind, CalloutKind::Tip);
        assert_eq!(found.title.as_deref(), Some("Say \"hi\""));
        assert_eq!(&text[found.body.clone()], "Press Tab");
        assert_eq!(callout("#note[a] and more"), None, "a call inside text stays a snippet");
        assert_eq!(callout("#note(title: [x])[a]").unwrap().title, None);
        assert_eq!(callout("#box[a]"), None);
        assert_eq!(callout("#note"), None, "a bare name is a tag");
        assert_eq!(callout("#note[a][b]"), None);
        let inlines = parse("#info[See [[Plans]] now]");
        assert_eq!(inlines.iter().map(|inline| inline.text.as_str()).collect::<String>(), "See Plans now");
        assert_eq!(references("#info[See [[Plans]] now]")[0].title, "Plans");
        assert_eq!(plain("#note[Hello]"), "Hello");
        for kind in CalloutKind::ALL {
            assert_eq!(CalloutKind::from_function(kind.function()), Some(kind));
        }
    }

    #[test]
    fn bodiless_columns_and_grid_calls_are_layouts() {
        let tracks = |text: &str| layout(text).map(|layout| (layout.kind, layout.tracks));
        assert_eq!(tracks("#columns(2)"), Some((LayoutKind::Columns, 2)));
        assert_eq!(tracks(" #columns(3, gutter: 2em) "), Some((LayoutKind::Columns, 3)));
        assert_eq!(tracks("#columns(gutter: 1em)"), Some((LayoutKind::Columns, 2)), "Typst's default count");
        assert_eq!(tracks("#grid(columns: 3, gutter: 1em)"), Some((LayoutKind::Grid, 3)));
        assert_eq!(tracks("#grid(columns: (1fr, 2fr), gutter: 1em)"), Some((LayoutKind::Grid, 2)));
        assert_eq!(tracks("#grid(columns: 40)"), Some((LayoutKind::Grid, LAYOUT_TRACKS)));
        assert_eq!(layout("#grid(columns: 3, gutter: 1em)").unwrap().args, "columns: 3, gutter: 1em");
        assert_eq!(tracks("#columns(2)[text]"), None, "a call with a body is typeset");
        assert_eq!(tracks("see #columns(2)"), None);
        assert_eq!(tracks("#columns(x)"), None);
        assert_eq!(tracks("#box(width: 2em)"), None);
    }

    #[test]
    fn text_from_before_typst_markup_is_converted() {
        let convert = |text: &str| from_legacy(text);
        assert_eq!(
            convert("plan #to-do and #Projects/Acme, see #rust. `#not-me` #[[Big Plan]]").as_deref(),
            Some("plan #to-do and #tag(\"Projects/Acme\"), see #rust. `#not-me` #tag(\"Big Plan\")")
        );
        assert_eq!(convert("only #rust and #café"), None);
        assert_eq!(convert("```\n#[[x]]\n```"), None, "fences hold no tags");
        assert_eq!(convert("a #quote and a #page").as_deref(), Some("a #tag(\"quote\") and a #tag(\"page\")"), "Typst's names");
        assert_eq!(convert("issue#done, C# and #42").as_deref(), Some("issue\\#done, C# and #42"), "text stays text");
        assert_eq!(
            convert("<% today %> at <%TIME%> on <% Current  Page %>, <% weather %>").as_deref(),
            Some("#today at #time on #page.title, <% weather %>")
        );
        assert_eq!(convert("#strike[old] #link(\"https://a.b\")[x]"), None, "calls stay");
        for converted in ["plan #to-do and #tag(\"Projects/Acme\")", "#today at #time on #page.title", "a #sym.arrow b"] {
            assert_eq!(convert(converted), None, "{converted} is already current");
        }
    }

    #[test]
    fn tags_are_typst_variables_or_the_tag_function() {
        let tags = |text: &str| -> Vec<(String, String)> {
            parse(text)
                .into_iter()
                .filter_map(|inline| match inline.kind {
                    InlineKind::Reference { title, kind: ReferenceKind::Tag } => Some((title, inline.text)),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(
            tags("learn #rust and #to-do, now #tag(\"Machine Learning\")"),
            [
                ("rust".to_owned(), "#rust".to_owned()),
                ("to-do".to_owned(), "#to-do".to_owned()),
                ("Machine Learning".to_owned(), "#Machine Learning".to_owned())
            ]
        );
        assert!(tags("#quote #red #sym.arrow #today #42 \\#rust").is_empty(), "Typst's names, variables, numbers and escapes");
        let kinds: Vec<InlineKind> = parse("#today #page.title #sym.arrow")
            .into_iter()
            .map(|inline| inline.kind)
            .filter(|kind| *kind != InlineKind::Plain)
            .collect();
        assert_eq!(kinds, [InlineKind::Variable("today".into()), InlineKind::Variable("page.title".into()), InlineKind::Typst]);
        assert_eq!(tag_markup("rust"), "#rust");
        assert_eq!(tag_markup("to-do"), "#to-do");
        assert_eq!(tag_markup("Machine Learning"), "#tag(\"Machine Learning\")");
        assert_eq!(tag_markup("2026"), "#tag(\"2026\")");
        assert_eq!(tag_markup("quote"), "#tag(\"quote\")");
        assert_eq!(tag_markup("say \"hi\""), "#tag(\"say \\\"hi\\\"\")");
        assert!(TYPST_SCOPE.windows(2).all(|pair| pair[0] < pair[1]), "sorted for binary search");
    }

    #[test]
    fn web_addresses_are_links_without_trailing_punctuation() {
        let urls = |text: &str| -> Vec<String> {
            parse(text)
                .into_iter()
                .filter_map(|inline| match inline.kind {
                    InlineKind::Url(url) => Some(url),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(urls("see https://example.com/a_b*c."), ["https://example.com/a_b*c"]);
        assert_eq!(urls("(at https://en.wikipedia.org/wiki/Rust_(language)) ok"), ["https://en.wikipedia.org/wiki/Rust_(language)"]);
        assert_eq!(urls("xhttps://no `https://raw` https:// http://a.b"), ["http://a.b"]);
        assert_eq!(plain("go to https://a.b/_x_ now"), "go to https://a.b/_x_ now");
    }

    fn titles(text: &str) -> Vec<(String, ReferenceKind)> {
        references(text).into_iter().map(|reference| (reference.title, reference.kind)).collect()
    }

    fn styled(text: &str) -> Vec<(String, Style)> {
        parse(text).into_iter().map(|inline| (inline.text, inline.style)).collect()
    }

    const STRONG: Style = Style { strong: true, ..PLAIN };
    const EMPH: Style = Style { emph: true, ..PLAIN };
    const BOTH: Style = Style { strong: true, emph: true, ..PLAIN };
    const PLAIN: Style = Style {
        strong: false,
        emph: false,
        raw: false,
        math: false,
        strike: false,
        underline: false,
        highlight: None,
        fill: None,
        script: None,
    };

    #[test]
    fn finds_links_and_tags_in_order() {
        let found = titles("Met [[Ada Lovelace]] about #engines and #tag(\"Analytical Engine\").");
        assert_eq!(
            found,
            vec![
                ("Ada Lovelace".to_owned(), ReferenceKind::Link),
                ("engines".to_owned(), ReferenceKind::Tag),
                ("Analytical Engine".to_owned(), ReferenceKind::Tag),
            ]
        );
    }

    #[test]
    fn ignores_unclosed_empty_and_mid_word_markers() {
        assert!(titles("an [[unclosed link and [[ ]] and issue#42").is_empty());
    }

    #[test]
    fn strong_emph_and_nesting() {
        assert_eq!(
            styled("a *bold _both_* and _it_"),
            vec![("a ".into(), PLAIN), ("bold ".into(), STRONG), ("both".into(), BOTH), (" and ".into(), PLAIN), ("it".into(), EMPH),]
        );
    }

    #[test]
    fn snake_case_unclosed_and_spaced_markers_stay_literal() {
        assert_eq!(plain("snake_case_name and 2 * 3 and *open"), "snake_case_name and 2 * 3 and *open");
    }

    #[test]
    fn raw_and_math_are_atomic() {
        let runs = parse("run `cargo [[x]] #y` and $a_1 * b$");
        assert!(titles("run `cargo [[x]] #y` and $a_1 * b$").is_empty());
        assert_eq!(runs[1].text, "cargo [[x]] #y");
        assert!(runs[1].style.raw);
        assert_eq!(runs[3].text, "a_1 * b");
        assert!(runs[3].style.math);
    }

    #[test]
    fn escapes_write_markers_literally() {
        assert_eq!(plain(r"\#notatag and \*star\*"), "#notatag and *star*");
        assert!(titles(r"\#notatag").is_empty());
    }

    #[test]
    fn escaped_text_round_trips() {
        for text in [
            "https://example.com/a_b",
            "See (http://example.com/a_b*c~d). Then *literal*.",
            "xhttps://example.com/_not_a_url_",
            "((0193b2c4-5d6e-7f80-9a1b-2c3d4e5f6a7b))",
            "(((0193b2c4-5d6e-7f80-9a1b-2c3d4e5f6a7b)))",
            "[[page]]",
            "#tag",
            r"\path\\file\*",
            "$x$",
            "`code`",
        ] {
            assert_eq!(plain(&escape(text)), text);
        }
        let url = "https://example.com/a_b*c~d";
        assert_eq!(parse(&escape(url))[0].kind, InlineKind::Url(url.into()));
    }

    #[test]
    fn escaped_references_are_plain_text() {
        let text = "((0193b2c4-5d6e-7f80-9a1b-2c3d4e5f6a7b)) and [[page]]";
        assert!(parse(&escape(text)).iter().all(|inline| inline.kind == InlineKind::Plain));
    }

    #[test]
    fn a_block_has_one_type() {
        assert_eq!(BlockType::of("```d2\na -> b\n```"), BlockType::Diagram("a -> b"));
        assert_eq!(BlockType::of("```drawing\nsize 720 240\n```"), BlockType::Drawing("size 720 240"));
        assert_eq!(BlockType::of("```query\nlist\n```"), BlockType::Query("list"));
        assert!(matches!(BlockType::of("```rust\nfn main() {}\n```"), BlockType::Code(fence) if fence.language == "rust"));
        assert_eq!(BlockType::of("#embed(\"Acme\")"), BlockType::Embed(Embed::Page("Acme".into())));
        assert!(matches!(BlockType::of("#columns(2)"), BlockType::Layout(layout) if layout.tracks == 2));
        for text in ["", "plain", "= Heading", "#note[Read this]", "see #embed(\"Acme\")"] {
            assert_eq!(BlockType::of(text), BlockType::Text, "{text}");
        }
    }

    #[test]
    fn fences_name_a_language_and_hold_raw_text() {
        let text = "```d2\na -> b: [[not a link]]\nb -> c\n```";
        let found = fence(text).unwrap();
        assert_eq!(
            found,
            Fence {
                language: "d2",
                body: "a -> b: [[not a link]]\nb -> c",
                closed: true
            }
        );
        assert!(titles(text).is_empty());
        let runs = parse(text);
        assert_eq!(runs.len(), 1);
        assert!(runs[0].style.raw);
        assert_eq!(&text[runs[0].source.clone()], found.body);
    }

    #[test]
    fn open_and_unnamed_fences_and_lookalikes() {
        assert_eq!(
            fence("```\nplain"),
            Some(Fence {
                language: "",
                body: "plain",
                closed: false
            })
        );
        assert_eq!(
            fence("```rust"),
            Some(Fence {
                language: "rust",
                body: "",
                closed: false
            })
        );
        assert_eq!(fence("```\n```").map(|fence| (fence.body, fence.closed)), Some(("", true)));
        // A Closing Fence Followed by More Text Is Part of the Body.
        assert!(!fence("```\na\n```\nb").unwrap().closed);
        assert_eq!(fence("```a b```"), None);
        assert_eq!(fence("``not a fence``"), None);
    }

    #[test]
    fn timestamps_keep_the_call_and_label_the_position() {
        for (time, millis, label) in [
            ("00:42.000", 42_000, "0:42"),
            ("90:00", 5_400_000, "1:30:00"),
            ("12:34.5", 754_500, "12:34.500"),
            ("1:02:03.04", 3_723_040, "1:02:03.040"),
            ("0:00.001", 1, "0:00.001"),
        ] {
            let source = format!("#time( {time} )");
            let runs = parse(&source);
            assert_eq!(runs[0].source, 0..source.len());
            assert_eq!(runs[0].kind, InlineKind::Timestamp { millis, target: None });
            assert_eq!(plain(&source), label);
        }
        let id = NodeId(17);
        for millis in [0, 1, 59_999, 3_600_000, u64::MAX] {
            assert_eq!(parse(&timestamp(millis, None))[0].kind, InlineKind::Timestamp { millis, target: None });
            let target = Some(Target::Label("talk".into()));
            assert_eq!(parse(&timestamp(millis, Some("talk")))[0].kind, InlineKind::Timestamp { millis, target });
        }
        let text = format!("é #time( 12:34 , (({id})) ) now");
        let found = block_refs(&text);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, id);
        assert!(!found[0].embed);
        assert_eq!(&text[found[0].span.clone()], id_ref(id));
        assert_eq!(plain(&text), "é 12:34 now");
        assert_eq!(label_refs("#time(1:00, <talk>) and @talk."), [("talk".to_owned(), 13..17), ("talk".to_owned(), 25..29)]);
    }

    #[test]
    fn invalid_timestamps_stay_typst() {
        for args in [
            "",
            "42",
            "+1:00",
            "1:1",
            "1:60",
            "1:2:03",
            "1:60:00",
            "1:00.",
            "0:00.1234",
            "0:00.a",
            "1:00,",
            "1:00, ((bad))",
            "1:00, x, y",
            "18446744073709551616:01",
            "5124095576030:25:51.616",
        ] {
            let source = format!("#time({args})");
            assert_eq!(parse(&source)[0].kind, InlineKind::Typst, "{source}");
        }
        let id = NodeId(17);
        for text in ["#time(1:00)[body]".into(), format!("#time(1:00, (({id})), (({id})))"), format!("#time(1:00, (({id}))x)")] {
            assert_eq!(parse(&text)[0].kind, InlineKind::Typst);
            assert!(block_refs(&text).is_empty());
        }
        for text in ["12:34", r"\#time(12:34)", "`#time(12:34)`", "$#time(12:34)$", "```text\n#time(12:34)\n```"] {
            assert!(!parse(text).iter().any(|run| matches!(run.kind, InlineKind::Timestamp { .. })));
        }
    }

    #[test]
    fn block_refs_and_embeds() {
        let id = NodeId::parse("0193b2c4-5d6e-7f80-9a1b-2c3d4e5f6a7b").unwrap();
        let text = format!("see (({id})) and {{{{embed (({id}))}}}} and {{{{embed [[Rust]]}}}}");
        let found = block_refs(&text);
        assert_eq!(found.len(), 2);
        assert_eq!(&text[found[0].span.clone()], format!("(({id}))"));
        assert!(!found[0].embed);
        assert!(found[1].embed);
        assert_eq!(titles(&text), vec![("Rust".to_owned(), ReferenceKind::Link)]);
        assert_eq!(plain(&text), format!("see {id} and {id} and Rust"));
        assert_eq!(embed(&format!("{{{{embed (({id}))}}}}")), Some(Embed::Block(id)));
        assert_eq!(embed("{{embed [[Big Page]]}}"), Some(Embed::Page("Big Page".into())));
        assert_eq!(embed(&block_embed("kickoff")), Some(Embed::Label("kickoff".into())));
        assert_eq!(embed(&format!("  {}  ", page_embed("Big Page"))), Some(Embed::Page("Big Page".into())));
        assert_eq!(embed(&format!("x {}", block_embed("kickoff"))), None);
        assert_eq!(embed("{{embed ((nope))}}"), None);
        assert_eq!(plain("((not an id)) {{embed}} {{video x}}"), "((not an id)) {{embed}} {{video x}}");
        assert!(block_refs(&format!("`(({id}))`")).is_empty(), "raw text holds no references");
    }

    #[test]
    fn labels_reference_blocks_as_typst_does() {
        let kinds = |text: &str| -> Vec<(InlineKind, String)> {
            parse(text).into_iter().filter(|inline| inline.kind != InlineKind::Plain).map(|inline| (inline.kind, inline.text)).collect()
        };
        let label = |name: &str, custom: bool| InlineKind::Label { name: name.into(), custom };
        assert_eq!(kinds("see @acme-kickoff."), [(label("acme-kickoff", false), "acme-kickoff".into())]);
        assert_eq!(kinds("see @kickoff[the *kickoff*] now"), [(label("kickoff", true), "the *kickoff*".into())]);
        assert!(kinds("mail me@example.com, \\@x or @42").is_empty(), "an address, an escape and a number stay text");
        assert_eq!(kinds("#embed(<kickoff>)"), [(label("kickoff", false), "kickoff".into())]);
        assert_eq!(
            kinds("#embed(\"Acme\")"),
            [(
                InlineKind::Reference {
                    title: "Acme".into(),
                    kind: ReferenceKind::Link
                },
                "Acme".into()
            )]
        );
        assert!(label_name("acme-kickoff") && label_name("v1.2") && !label_name("42") && !label_name("end.") && !label_name("a b"));
        assert_eq!(block_ref("kickoff"), "@kickoff");
        assert_eq!(block_embed("kickoff"), "#embed(<kickoff>)");
        assert_eq!(page_embed("Big \"Page\""), "#embed(\"Big \\\"Page\\\"\")");
    }

    #[test]
    fn references_keep_their_source_span() {
        let text = "see [[Rust]] and #gpui now";
        let found = references(text);
        assert_eq!(&text[found[0].span.clone()], "[[Rust]]");
        assert_eq!(&text[found[1].span.clone()], "#gpui");
        assert_eq!(plain(text), "see Rust and #gpui now");
    }

    #[test]
    fn headings_and_numbered_items_open_a_block() {
        assert_eq!(prefix("== Plans"), Some(Prefix { kind: PrefixKind::Heading(2), len: 3 }));
        assert_eq!(prefix("+ first"), Some(Prefix { kind: PrefixKind::Numbered, len: 2 }));
        assert_eq!(prefix("==no space"), None);
        assert_eq!(prefix("======= seven"), None);
        assert_eq!(prefix("a = b"), None);
        assert_eq!(plain("= *Big* idea"), "Big idea");
        assert_eq!(parse("= Title")[0].source, 2..7);
        assert_eq!(plain(r"\= not a heading"), "= not a heading");
    }

    #[test]
    fn a_name_followed_by_a_bracket_is_a_call_and_a_bare_name_a_tag() {
        assert_eq!(
            titles("#rust and #tag(\"Machine Learning\") and #highlight"),
            vec![("rust".to_owned(), ReferenceKind::Tag), ("Machine Learning".to_owned(), ReferenceKind::Tag)],
            "a name Typst defines is not a tag"
        );
        assert!(titles("#strike[old] #text(fill: red)[warn] #rust[1]").is_empty());
        assert_eq!(
            titles("#to-do #Projects/Acme #café #42 #v2 #a_b"),
            vec![
                ("to-do".to_owned(), ReferenceKind::Tag),
                ("Projects".to_owned(), ReferenceKind::Tag),
                ("café".to_owned(), ReferenceKind::Tag),
                ("v2".to_owned(), ReferenceKind::Tag),
                ("a_b".to_owned(), ReferenceKind::Tag)
            ],
            "a bare tag is a Typst identifier with at least one letter; anything else ends it"
        );
        assert_eq!(titles("#rust [1]"), vec![("rust".to_owned(), ReferenceKind::Tag)]);
        // An Unclosed Call Is Typst's Own Name While It Is Being Typed.
        assert!(titles("#strike[old").is_empty());
        assert_eq!(plain(r"\#strike[x]"), "#strike[x]");
    }

    #[test]
    fn call_tokens_colour_names_arguments_strings_and_numbers() {
        let text = r##"see #quote[Don *Q*] and #text(fill: rgb("#f00"), size: 2pt)[#strike[x]]"##;
        let tokens: Vec<(&str, CallTokenKind)> = call_tokens(text).into_iter().map(|token| (&text[token.range], token.kind)).collect();
        use CallTokenKind::*;
        assert_eq!(
            tokens,
            vec![
                ("#quote", Function),
                ("#text", Function),
                ("fill", Argument),
                ("rgb", Function),
                ("\"#f00\"", String),
                ("size", Argument),
                ("2pt", Number),
                ("#strike", Function),
            ]
        );
    }

    #[test]
    fn call_tokens_follow_typing_and_skip_tags_raw_and_escapes() {
        let names = |text: &str| -> Vec<String> { call_tokens(text).into_iter().map(|token| text[token.range].to_owned()).collect() };
        assert_eq!(names("#quote[Don"), ["#quote"], "an open call is coloured as it is typed");
        assert_eq!(names("#tag and #[[Multi Word]]"), Vec::<String>::new());
        assert_eq!(names(r"`#raw[x]` $#m(x)$ \#esc[x]"), Vec::<String>::new());
        assert_eq!(names("```typst\n#box[x]\n```"), Vec::<String>::new());
        assert_eq!(names("= #emph[Title]"), ["#emph"]);
        let stamp = "#time(1:02, ((0190a3c4-5d6e-7f80-9a1b-2c3d4e5f6a7b)))";
        let tokens: Vec<&str> = call_tokens(stamp).into_iter().map(|token| &stamp[token.range]).collect();
        assert_eq!(tokens, ["#time", "1", "02"], "a block reference in the arguments stays uncoloured");
    }

    #[test]
    fn call_tokens_colour_bare_tags_and_template_variables() {
        let text = "#rust on #today, #page.title, #sym.arrow and \\#esc";
        let tokens: Vec<(&str, CallTokenKind)> = call_tokens(text).into_iter().map(|token| (&text[token.range], token.kind)).collect();
        assert_eq!(
            tokens,
            [("#rust", CallTokenKind::Tag), ("#today", CallTokenKind::Variable), ("#page.title", CallTokenKind::Variable)],
            "Typst's own names and escapes stay plain"
        );
    }

    #[test]
    fn call_name_at_finds_the_function_under_an_offset() {
        let text = r##"a #text(fill: rgb("#f00"))[b]"##;
        assert_eq!(call_name_at(text, 2), Some((2..7, "text")));
        assert_eq!(call_name_at(text, 5), Some((2..7, "text")));
        assert_eq!(call_name_at(text, 15), Some((14..17, "rgb")));
        assert_eq!(call_name_at(text, 10), None, "an argument name is not a function");
        assert_eq!(call_name_at(text, 0), None);
    }

    #[test]
    fn calls_balance_brackets_strings_and_raw_spans() {
        let text = r#"see #box(stroke: (paint: red), inset: 2pt)[a [b] `]` \] "q"]! after"#;
        let found = call(text, 4).unwrap();
        assert_eq!(found.name, "box");
        assert_eq!(found.args, Some("stroke: (paint: red), inset: 2pt"));
        assert_eq!(&text[found.end..], "! after");
        assert_eq!(&text[found.bodies[0].clone()], r#"a [b] `]` \] "q""#);
        let text = r#"#f("a)b")[x][y]"#;
        assert_eq!(call(text, 0).unwrap().bodies.len(), 2);
        assert_eq!(call("#calc.pow(2, 3)", 0).unwrap().name, "calc.pow");
        assert!(call("#f(a]", 0).is_none());
        assert!(call("#f", 0).is_none());
        assert!(call("#(1)", 0).is_none());
    }

    #[test]
    fn native_calls_draw_styled_text_with_markup_inside() {
        let runs = parse("a #strike[old *bold*] b");
        assert_eq!(runs[1].text, "old ");
        assert!(runs[1].style.strike && !runs[1].style.strong);
        assert_eq!(runs[2].text, "bold");
        assert!(runs[2].style.strike && runs[2].style.strong);
        assert_eq!(runs[3].text, " b");
        assert_eq!(runs[3].style, PLAIN);
        assert_eq!(plain("#highlight[x] #underline[y] #emph[z] #strong[w]"), "x y z w");
        assert_eq!(parse("#highlight[x]")[0].style.highlight, Some(HIGHLIGHT));
        assert_eq!(parse("#highlight(fill: rgb(\"#00ff00\"))[x]")[0].style.highlight, Some(Color([0, 255, 0, 255])));
        assert_eq!(parse("#text(fill: red)[x]")[0].style.fill, Some(Color([0xff, 0x41, 0x36, 0xff])));
        assert_eq!(titles("#strike[see [[Rust]]]"), vec![("Rust".to_owned(), ReferenceKind::Link)]);
    }

    #[test]
    fn links_quotes_and_scripts() {
        let runs = parse(r#"go #link("https://a.b")[*there*] or #link("https://c.d")"#);
        assert_eq!(runs[1].text, "there");
        assert!(runs[1].style.strong);
        assert_eq!(runs[1].kind, InlineKind::Link("https://a.b".into()));
        assert_eq!(runs[3].text, "https://c.d");
        assert_eq!(runs[3].kind, InlineKind::Link("https://c.d".into()));
        assert_eq!(plain("she said #quote[hi]"), "she said \u{201c}hi\u{201d}");
        let runs = parse("H#sub[2]O and x#super[n+1]");
        assert_eq!(runs[1].text, "2");
        assert_eq!(runs[1].style.script, Some(Script::Sub));
        assert_eq!(runs[3].style.script, Some(Script::Super));
        assert_eq!(script::map("n+1", true).as_deref(), Some("ⁿ⁺¹"));
        // A Letter With No Subscript Form Is Left to Typst.
        assert_eq!(parse("x#sub[q]")[1].kind, InlineKind::Typst);
    }

    #[test]
    fn block_quotes_keep_their_attributions_in_one_typst_run() {
        for attribution in ["[@k]", "[#cite(<k>)]", "<k>", r#"[#cite(label("a]b"), supplement: [p. 7])]"#] {
            let quote = format!("#quote(block: true, attribution: {attribution})[Words]");
            let runs = parse(&quote);
            assert_eq!(runs.len(), 1, "{quote}");
            assert_eq!(runs[0].kind, InlineKind::Typst);
            assert_eq!(runs[0].text, quote);
            assert_eq!(runs[0].source, 0..quote.len());
        }
    }

    #[test]
    fn other_calls_are_typst_runs_of_their_source() {
        let runs = parse("a #box(fill: red)[x] and #quote(block: true)[y] and #text(size: 2em)[z]");
        let typst: Vec<&str> = runs.iter().filter(|run| run.kind == InlineKind::Typst).map(|run| run.text.as_str()).collect();
        assert_eq!(typst, ["#box(fill: red)[x]", "#quote(block: true)[y]", "#text(size: 2em)[z]"]);
        assert_eq!(&"a #box(fill: red)[x]"[runs[1].source.clone()], "#box(fill: red)[x]");
    }

    #[test]
    fn colors_read_as_typst_writes_them() {
        assert_eq!(Color::parse("rgb(\"#f80\")"), Some(Color([0xff, 0x88, 0x00, 0xff])));
        assert_eq!(Color::parse("rgb(\"ff880080\")"), Some(Color([0xff, 0x88, 0x00, 0x80])));
        assert_eq!(Color::parse("rgb(1, 2, 3)"), Some(Color([1, 2, 3, 255])));
        assert_eq!(Color::parse("blue"), Some(Color([0x00, 0x74, 0xd9, 0xff])));
        assert_eq!(Color::parse("luma(50%)"), None);
        assert_eq!(Color([1, 2, 3, 4]).typst(), "rgb(\"#01020304\")");
    }

    #[test]
    fn markdown_habits_turn_into_kastalia_markup() {
        assert_eq!(from_habits("**a** ~~b~~ ==c== [d](https://e.f)"), r#"*a* #strike[b] #highlight[c] #link("https://e.f")[d]"#);
        assert_eq!(from_habits("`**raw**` and $a==b$ and [[Page]](x) and \\**x**"), "`**raw**` and $a==b$ and [[Page]](x) and \\**x**");
        assert_eq!(from_habits("a == b and ** x** and ***y***"), "a == b and ** x** and ***y***");
        assert_eq!(habit_before("so ~~old~~", 10), Some((3..10, "#strike[old]".into())));
        assert_eq!(habit_before("so ~~old~", 9), None);
        assert_eq!(habit_before("[x](https://a.b) then", 21), None);
        assert_eq!(habit_before("go [x](https://a.b)", 19), Some((3..19, r#"#link("https://a.b")[x]"#.into())));
    }

    #[test]
    fn tags_typed_or_pasted_the_markdown_way_become_typst() {
        assert_eq!(
            from_habits("#[[Big Plan]] #Projects/Acme #quote #rust #today #sym.arrow #strike[x] #quote, a#b"),
            r#"#tag("Big Plan") #tag("Projects/Acme") #tag("quote") #rust #today #sym.arrow #strike[x] #quote, a#b"#
        );
        assert_eq!(from_habits("end #table"), r#"end #tag("table")"#);
        assert_eq!(habit_before("a #quote ", 9), Some((2..8, r#"#tag("quote")"#.into())));
        assert_eq!(habit_before("a #quote", 8), None, "not while the name is being typed");
        assert_eq!(habit_before("a #rust ", 8), None, "a bare tag is written as typed");
        assert_eq!(habit_before("a #[[Two Words]]", 16), Some((2..16, r#"#tag("Two Words")"#.into())));
    }

    #[test]
    fn typing_inside_a_habit_leaves_it_alone() {
        assert_eq!(habit_before("a #[[T]]", 6), None, "the brackets close themselves as the title is typed");
        assert_eq!(habit_before("**word**", 2), None, "the opening marks written last");
        assert_eq!(habit_before("go [x](https://a.b)", 10), None);
    }
}
