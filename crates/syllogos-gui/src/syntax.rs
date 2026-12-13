/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Syntax highlighting for code and diagram blocks.
//
// Highlighting is gpui-kit's tree-sitter highlighter, with the grammars the workspace enables and
// D2's, registered here with its highlight query (copied unmodified from tree-sitter-d2, MIT; see
// `assets/licenses`). Colours come from the palette's `syntax` group, which theme files override in
// a `[syntax]` table, so code follows the light, dark and custom themes like everything else.
//
// The code editor highlights as it edits, incrementally. Code blocks at rest are highlighted once
// per text and theme and kept, so scrolling and redraws cost a lookup.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, Once};

// Third Party Imports
use gpui_kit::component::highlighter::{HighlightTheme, LanguageConfig, LanguageRegistry, SyntaxHighlighter};
use gpui_kit::component::input::Rope;
use gpui_kit::*;

// Local Imports
use crate::theme::Palette;

/* === Constants === */

/// The highlight query for D2.
const D2_HIGHLIGHTS: &str = include_str!("../../../assets/syntax/d2/highlights.scm");

/// How many highlighted code blocks are kept between frames.
const CACHE_LIMIT: usize = 256;

/// The longest code block highlighted at rest; longer ones show as plain text so a pasted log never
/// stalls a frame.
const MAX_LENGTH: usize = 64 * 1024;

/* === Macros === */

/* === Type Aliases === */

/// Highlighted ranges of a code block's text.
pub type Styles = Rc<Vec<(Range<usize>, HighlightStyle)>>;

/* === Structs === */

/// Highlighted code blocks at rest, by language and text, for the current theme.
#[derive(Default)]
pub struct Highlights {
    theme: RefCell<Option<Arc<HighlightTheme>>>,
    styles: RefCell<HashMap<(String, String), Styles>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Highlights {
    /// Highlights later blocks in `palette`'s colours, dropping what was highlighted before.
    pub fn set_palette(&self, palette: &Palette) {
        self.theme.replace(Some(theme(palette)));
        self.styles.borrow_mut().clear();
    }

    /// The highlighted ranges of `code` in the fence language `language`; empty when the language
    /// has no grammar.
    pub fn styles(&self, language: &str, code: &str) -> Styles {
        let Some(name) = grammar(language) else { return Styles::default() };
        if code.len() > MAX_LENGTH {
            return Styles::default();
        }
        let key = (name.to_owned(), code.to_owned());
        if let Some(found) = self.styles.borrow().get(&key) {
            return found.clone();
        }
        let theme = self.theme.borrow_mut().get_or_insert_with(|| theme(&Palette::light())).clone();
        let mut highlighter = SyntaxHighlighter::new(name);
        highlighter.update(None, &Rope::from(code), None);
        let styles: Styles = Rc::new(
            highlighter
                .styles(&(0..code.len()), theme.as_ref())
                .into_iter()
                .filter(|(range, style)| !range.is_empty() && *style != HighlightStyle::default())
                .collect(),
        );
        let mut cached = self.styles.borrow_mut();
        if cached.len() >= CACHE_LIMIT {
            cached.clear();
        }
        cached.insert(key, styles.clone());
        styles
    }
}

/* === Public Functions === */

/// Registers the grammars Syllogos adds to gpui-kit's, once per process.
pub fn register() {
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| {
        // The Query Tags Comments `@spell @comment`; the Highlighter Takes the First Name, So the
        // Spell-Check Tag, Which Has No Colour, Is Dropped.
        let highlights = D2_HIGHLIGHTS.replace("@spell ", "");
        let d2 = LanguageConfig::new("d2", tree_sitter::Language::new(tree_sitter_d2::LANGUAGE), Vec::new(), &highlights, "", "");
        LanguageRegistry::singleton().register("d2", &d2);
    });
}

/// The registered grammar a fence language names, through the usual short names (`rs`, `py`,
/// `js`, `ts`, `sh`, `yml`, …), or `None` when there is none.
pub fn grammar(language: &str) -> Option<&'static str> {
    register();
    let name = match language.to_ascii_lowercase().as_str() {
        "d2" => "d2",
        "rs" | "rust" => "rust",
        "py" | "python" | "pyi" => "python",
        "js" | "javascript" | "jsx" | "mjs" | "cjs" => "javascript",
        "ts" | "typescript" | "tsx" => "typescript",
        "sh" | "bash" | "shell" | "zsh" | "console" => "bash",
        "c" | "h" => "c",
        "cpp" | "c++" | "cc" | "hpp" | "cxx" => "cpp",
        "css" | "scss" => "css",
        "go" | "golang" => "go",
        "html" | "htm" | "xml" | "svg" => "html",
        "java" => "java",
        "json" | "jsonc" | "json5" => "json",
        "md" | "markdown" => "markdown",
        "sql" => "sql",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        _ => return None,
    };
    LanguageRegistry::singleton().language(name).filter(|config| config.has_grammar()).map(|_| name)
}

/// The highlight theme for `palette`: its syntax colours on the capture names the grammars use,
/// with the editor's chrome in the page's colours.
pub fn theme(palette: &Palette) -> Arc<HighlightTheme> {
    let code = palette.syntax;
    let color = |colour: Hsla| serde_json::json!({ "color": hex(colour) });
    let italic = |colour: Hsla| serde_json::json!({ "color": hex(colour), "font_style": "italic" });
    let captures = [
        ("attribute", color(code.tag)),
        ("boolean", color(code.number)),
        ("comment", italic(code.comment)),
        ("comment.doc", italic(code.comment)),
        ("constant", color(code.number)),
        ("constructor", color(code.kind)),
        ("enum", color(code.kind)),
        ("function", color(code.function)),
        ("keyword", color(code.keyword)),
        ("label", color(code.property)),
        ("link_text", color(code.string)),
        ("link_uri", color(code.string)),
        ("number", color(code.number)),
        ("operator", color(code.punctuation)),
        ("preproc", color(code.keyword)),
        ("property", color(code.property)),
        ("punctuation", color(code.punctuation)),
        ("punctuation.bracket", color(code.punctuation)),
        ("punctuation.delimiter", color(code.punctuation)),
        ("punctuation.list_marker", color(code.punctuation)),
        ("punctuation.special", color(code.keyword)),
        ("string", color(code.string)),
        ("string.escape", color(code.keyword)),
        ("string.regex", color(code.string)),
        ("string.special", color(code.number)),
        ("string.special.symbol", color(code.number)),
        ("tag", color(code.tag)),
        ("tag.doctype", color(code.tag)),
        ("title", color(code.keyword)),
        ("type", color(code.kind)),
        ("variable.special", color(code.keyword)),
        ("variant", color(code.kind)),
    ];
    let syntax: serde_json::Map<String, serde_json::Value> = captures.into_iter().map(|(name, style)| (name.to_owned(), style)).collect();
    let value = serde_json::json!({
        "name": if palette.dark { "Syllogos Dark" } else { "Syllogos Light" },
        "appearance": if palette.dark { "dark" } else { "light" },
        "style": {
            "editor.background": hex(palette.plate.opacity(0.)),
            "editor.foreground": hex(palette.ink),
            "editor.active_line.background": hex(palette.plate.opacity(0.)),
            "editor.line_number": hex(palette.faint),
            "editor.active_line_number": hex(palette.muted),
            "editor.invisible": hex(palette.faint.opacity(0.5)),
            "syntax": syntax,
        },
    });
    // Every Field Is Optional and Every Colour Is a Valid Hex String, So This Always Reads Back.
    Arc::new(serde_json::from_value(value).unwrap_or_else(|_| (*HighlightTheme::default_light()).clone()))
}

/* === Private Functions === */

/// A colour as `#rrggbbaa`.
fn hex(colour: Hsla) -> String {
    let rgba = Rgba::from(colour);
    let [r, g, b, a] = [rgba.r, rgba.g, rgba.b, rgba.a].map(|channel| (channel.clamp(0., 1.) * 255.).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn fence_languages_find_their_grammars() {
        assert_eq!(grammar("d2"), Some("d2"));
        assert_eq!(grammar("rs"), Some("rust"));
        assert_eq!(grammar("Python"), Some("python"));
        assert_eq!(grammar("yml"), Some("yaml"));
        assert_eq!(grammar("cobol"), None);
        assert_eq!(grammar(""), None);
    }

    #[::core::prelude::v1::test]
    fn themes_carry_the_palette_syntax_colours() {
        let palette = Palette::dark();
        let theme = theme(&palette);
        assert_eq!(theme.style.syntax.style("keyword").and_then(|style| style.color), Some(palette.syntax.keyword));
        assert_eq!(theme.style.syntax.style("keyword.function").and_then(|style| style.color), Some(palette.syntax.keyword));
        assert_eq!(theme.style.editor_foreground, Some(palette.ink));
    }

    #[::core::prelude::v1::test]
    fn code_is_highlighted_once_per_text() {
        let highlights = Highlights::default();
        highlights.set_palette(&Palette::light());
        let rust = highlights.styles("rust", "fn main() { let x = \"hi\"; }");
        assert!(!rust.is_empty());
        assert!(Rc::ptr_eq(&rust, &highlights.styles("rs", "fn main() { let x = \"hi\"; }")));
        let keyword = Palette::light().syntax.keyword;
        let near =
            |a: Option<Hsla>, b: Hsla| a.is_some_and(|a| (a.h - b.h).abs() < 0.01 && (a.s - b.s).abs() < 0.02 && (a.l - b.l).abs() < 0.01);
        assert!(rust.iter().any(|(range, style)| *range == (0..2) && near(style.color, keyword)), "{rust:?}");
        let d2 = highlights.styles("d2", "server -> db: query\nserver.shape: cylinder");
        assert!(!d2.is_empty(), "D2 is highlighted");
        let comment = highlights.styles("d2", "# note\na -> b");
        assert!(comment.iter().any(|(range, style)| range.start == 0 && style.font_style == Some(FontStyle::Italic)), "{comment:?}");
        assert!(highlights.styles("cobol", "MOVE 1 TO X").is_empty());
    }
}
