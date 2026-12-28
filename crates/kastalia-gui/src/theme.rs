/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Palettes and theme files. The organization pack (`crate::pack`) supplies the light and dark themes and
// any others; users add their own as TOML or JSON files in the config directory's `themes` folder,
// each overriding any colors of the pack's light or dark theme. The light and dark palettes here are
// the last fallback, should the pack's own themes leave colors out.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::borrow::Cow;
use std::path::Path;
use std::sync::OnceLock;

// Third Party Imports
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;
use serde::Deserialize;

// Local Imports
use crate::pack::{Families, Pack};

/* === Constants === */

/// The family names of the bundled Roboto faces, which the default organization pack names.
pub const SANS: &str = "Roboto";
pub const SLAB: &str = "Roboto Slab";
pub const MONO: &str = "Roboto Mono";

/// The families the organization pack names, set once at launch; the Roboto faces until then.
static FAMILIES: OnceLock<(&'static str, &'static str, &'static str)> = OnceLock::new();

/// Block text size and line height, shared by rendered and edited blocks so they line up exactly.
pub const TEXT_SIZE: f32 = 15.;
pub const LINE_HEIGHT: f32 = 24.;

/// The smallest and largest zoom, and the step Zoom In and Zoom Out take.
pub const ZOOM_RANGE: (f32, f32) = (0.8, 2.0);
pub const ZOOM_STEP: f32 = 0.1;

/// The example written to a fresh themes folder, so users have a template to copy.
const EXAMPLE: &str = r##"# A Kastalia theme. Copy this file, rename it and change any colors; the rest come from `base`.
# Themes are TOML or JSON. Pick one from the theme button at the bottom of the sidebar. A theme
# with the same name as one in the installed organization pack replaces it for you alone.

name = "Example Night"
base = "dark"   # "light" or "dark": the organization pack's light or dark theme

[colors]
# ground = "#111111"       # page background
# sidebar = "#151515"      # sidebar and raised panels
# plate = "#1a1a1a"        # hover, selection and reference panels
# ink = "#ddd9c8"          # text
# muted = "#a5a294"        # secondary text
# faint = "#6e6c63"        # bullets, guides and hints
# rule = "#ddd9c836"       # hairlines, with alpha
# accent = "#c9714f"       # the interaction accent
# link = "#c9714f"         # references
# bronze = "#a88a52"       # rare material cue
# danger = "#dc7770"       # errors
# journal = "#b89a5e"      # Graph View: journal days
# page = "#c9714f"         # Graph View: pages
# tag = "#8dae8f"          # Graph View: tags

[syntax]
# Code highlighting in code and diagram blocks.
# keyword = "#d08463"
# string = "#9dbf95"
# number = "#c8a86a"       # numbers, booleans and constants
# comment = "#7a776d"
# function = "#86a9d6"
# type = "#b89bcb"         # types, constructors and enums
# property = "#ddd9c8"     # properties and labels
# punctuation = "#9e9b8f"  # operators, brackets and delimiters
# tag = "#dc7770"          # markup tags and attributes

[callouts]
# The panels /note, /warning and the other callouts draw: the rule, title and a tint of the background.
# note = "#9aa5b1"
# info = "#86a9d6"
# tip = "#7cc0ae"
# success = "#9dbf95"
# warning = "#d9a95b"
# danger = "#dc7770"
# example = "#b89bcb"
# question = "#c8a86a"
"##;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Every color the app paints with.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub dark: bool,
    pub ground: Hsla,
    pub sidebar: Hsla,
    pub plate: Hsla,
    pub ink: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub rule: Hsla,
    pub accent: Hsla,
    pub link: Hsla,
    pub bronze: Hsla,
    pub danger: Hsla,
    // Graph View node colours: journal days, pages and tags.
    pub journal: Hsla,
    pub page: Hsla,
    pub tag: Hsla,
    /// Code colours, for syntax highlighting.
    pub syntax: Syntax,

    /// The colours of callout panels, one per kind.
    pub callouts: Callouts,
}

/// The colour of each kind of callout panel: its rule and title, and a tint of it behind the body.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Callouts {
    pub note: Hsla,
    pub info: Hsla,
    pub tip: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub example: Hsla,
    pub question: Hsla,
}

/// The colours code is highlighted in. Each names a group of tree-sitter captures; captures it does
/// not name keep the text colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Syntax {
    pub keyword: Hsla,
    pub string: Hsla,
    pub number: Hsla,
    pub comment: Hsla,
    pub function: Hsla,
    pub kind: Hsla,
    pub property: Hsla,
    pub punctuation: Hsla,
    pub tag: Hsla,
}

/// A named palette the user can pick.
#[derive(Clone, Debug)]
pub struct Named {
    pub name: String,
    pub palette: Palette,
}

/// A theme file: a base and any colors it overrides.
#[derive(Debug, Deserialize)]
struct File {
    name: String,

    #[serde(default)]
    base: Base,

    #[serde(default)]
    colors: Overrides,

    #[serde(default)]
    syntax: SyntaxOverrides,

    #[serde(default)]
    callouts: CalloutOverrides,
}

#[derive(Debug, Default, Deserialize)]
struct CalloutOverrides {
    note: Option<String>,
    info: Option<String>,
    tip: Option<String>,
    success: Option<String>,
    warning: Option<String>,
    danger: Option<String>,
    example: Option<String>,
    question: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct SyntaxOverrides {
    keyword: Option<String>,
    string: Option<String>,
    number: Option<String>,
    comment: Option<String>,
    function: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    property: Option<String>,
    punctuation: Option<String>,
    tag: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct Overrides {
    ground: Option<String>,
    sidebar: Option<String>,
    plate: Option<String>,
    ink: Option<String>,
    muted: Option<String>,
    faint: Option<String>,
    rule: Option<String>,
    accent: Option<String>,
    link: Option<String>,
    bronze: Option<String>,
    danger: Option<String>,
    journal: Option<String>,
    page: Option<String>,
    tag: Option<String>,
}

/// How much larger than normal page text is drawn, from View > Zoom.
#[derive(Clone, Copy, Debug)]
pub struct Zoom(pub f32);

/// Maximum page text width at normal zoom, or no limit in Wide Mode.
pub struct ContentWidth(pub Option<u16>);

/* === Enums === */

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Base {
    #[default]
    Light,

    Dark,
}

/* === Traits === */

/* === Implementations === */

impl Callouts {
    /// The colour of `kind`'s panel.
    pub fn of(&self, kind: kastalia_domain::markup::CalloutKind) -> Hsla {
        use kastalia_domain::markup::CalloutKind;
        match kind {
            CalloutKind::Note => self.note,
            CalloutKind::Info => self.info,
            CalloutKind::Tip => self.tip,
            CalloutKind::Success => self.success,
            CalloutKind::Warning => self.warning,
            CalloutKind::Danger => self.danger,
            CalloutKind::Example => self.example,
            CalloutKind::Question => self.question,
        }
    }
}

impl Global for Zoom {}
impl Global for ContentWidth {}

impl Global for Palette {}

impl Palette {
    /// The active palette, which [`install`] sets.
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_else(Self::light)
    }

    /// Carbon on paper.
    pub fn light() -> Self {
        Self {
            dark: false,
            ground: hex(0xEFECDF),
            sidebar: hex(0xE6E2D2),
            plate: hex(0xD9D4BE),
            ink: hex(0x161616),
            muted: hex(0x161616).blend(hex(0xEFECDF).opacity(0.32)),
            faint: hex(0x161616).blend(hex(0xEFECDF).opacity(0.58)),
            rule: hex(0x161616).opacity(0.16),
            accent: hex(0xB0563A),
            link: hex(0x8F4128),
            bronze: hex(0x8C6F3F),
            danger: hex(0xA6463F),
            journal: hex(0x8C6F3F),
            page: hex(0xB0563A),
            tag: hex(0x5B7A5E),
            syntax: Syntax {
                keyword: hex(0x8F4128),
                string: hex(0x3C6E40),
                number: hex(0x8C6F3F),
                comment: hex(0x161616).blend(hex(0xEFECDF).opacity(0.5)),
                function: hex(0x2F5A96),
                kind: hex(0x6B4F8A),
                property: hex(0x161616),
                punctuation: hex(0x161616).blend(hex(0xEFECDF).opacity(0.38)),
                tag: hex(0xA6463F),
            },
            callouts: Callouts {
                note: hex(0x5F6B7A),
                info: hex(0x2F5A96),
                tip: hex(0x2E7D6B),
                success: hex(0x3C6E40),
                warning: hex(0xA8741A),
                danger: hex(0xA6463F),
                example: hex(0x6B4F8A),
                question: hex(0x8C6F3F),
            },
        }
    }

    /// The instrument panel at night: carbon, not navy, with warm paper ink.
    pub fn dark() -> Self {
        Self {
            dark: true,
            ground: hex(0x111111),
            sidebar: hex(0x151515),
            plate: hex(0x1F1F1E),
            ink: hex(0xDDD9C8),
            muted: hex(0xDDD9C8).blend(hex(0x111111).opacity(0.3)),
            faint: hex(0xDDD9C8).blend(hex(0x111111).opacity(0.58)),
            rule: hex(0xDDD9C8).opacity(0.14),
            accent: hex(0xC9714F),
            link: hex(0xC9714F),
            bronze: hex(0xA88A52),
            danger: hex(0xDC7770),
            journal: hex(0xB89A5E),
            page: hex(0xC9714F),
            tag: hex(0x8DAE8F),
            syntax: Syntax {
                keyword: hex(0xD08463),
                string: hex(0x9DBF95),
                number: hex(0xC8A86A),
                comment: hex(0xDDD9C8).blend(hex(0x111111).opacity(0.52)),
                function: hex(0x86A9D6),
                kind: hex(0xB89BCB),
                property: hex(0xDDD9C8),
                punctuation: hex(0xDDD9C8).blend(hex(0x111111).opacity(0.4)),
                tag: hex(0xDC7770),
            },
            callouts: Callouts {
                note: hex(0x9AA5B1),
                info: hex(0x86A9D6),
                tip: hex(0x7CC0AE),
                success: hex(0x9DBF95),
                warning: hex(0xD9A95B),
                danger: hex(0xDC7770),
                example: hex(0xB89BCB),
                question: hex(0xC8A86A),
            },
        }
    }

    fn apply(mut self, overrides: &Overrides, syntax: &SyntaxOverrides, callouts: &CalloutOverrides) -> Result<Self, String> {
        let fields: [(&Option<String>, &mut Hsla); 14] = [
            (&overrides.ground, &mut self.ground),
            (&overrides.sidebar, &mut self.sidebar),
            (&overrides.plate, &mut self.plate),
            (&overrides.ink, &mut self.ink),
            (&overrides.muted, &mut self.muted),
            (&overrides.faint, &mut self.faint),
            (&overrides.rule, &mut self.rule),
            (&overrides.accent, &mut self.accent),
            (&overrides.link, &mut self.link),
            (&overrides.bronze, &mut self.bronze),
            (&overrides.danger, &mut self.danger),
            (&overrides.journal, &mut self.journal),
            (&overrides.page, &mut self.page),
            (&overrides.tag, &mut self.tag),
        ];
        let code: [(&Option<String>, &mut Hsla); 9] = [
            (&syntax.keyword, &mut self.syntax.keyword),
            (&syntax.string, &mut self.syntax.string),
            (&syntax.number, &mut self.syntax.number),
            (&syntax.comment, &mut self.syntax.comment),
            (&syntax.function, &mut self.syntax.function),
            (&syntax.kind, &mut self.syntax.kind),
            (&syntax.property, &mut self.syntax.property),
            (&syntax.punctuation, &mut self.syntax.punctuation),
            (&syntax.tag, &mut self.syntax.tag),
        ];
        let panels: [(&Option<String>, &mut Hsla); 8] = [
            (&callouts.note, &mut self.callouts.note),
            (&callouts.info, &mut self.callouts.info),
            (&callouts.tip, &mut self.callouts.tip),
            (&callouts.success, &mut self.callouts.success),
            (&callouts.warning, &mut self.callouts.warning),
            (&callouts.danger, &mut self.callouts.danger),
            (&callouts.example, &mut self.callouts.example),
            (&callouts.question, &mut self.callouts.question),
        ];
        for (text, slot) in fields.into_iter().chain(code).chain(panels) {
            if let Some(text) = text {
                *slot = parse_color(text).ok_or_else(|| format!("bad color {text:?}"))?;
            }
        }
        Ok(self)
    }
}

/* === Public Functions === */

/// The current zoom: 1 is normal size.
pub fn zoom(cx: &App) -> f32 {
    cx.try_global::<Zoom>().map_or(1., |zoom| zoom.0)
}

/// A UI text size or line height, given in pixels at normal size, that follows the text size
/// setting. It is measured in rems, and the window's rem is the block text size at the current
/// zoom, so the sidebar, menus, dialogs and settings grow and shrink with the page text.
pub fn ui(pixels: f32) -> Rems {
    rems(pixels / TEXT_SIZE)
}

/// Block text's size at the current zoom.
pub fn text_px(cx: &App) -> Pixels {
    px(TEXT_SIZE * zoom(cx))
}

/// Block text's line height at the current zoom.
pub fn line_px(cx: &App) -> Pixels {
    px(LINE_HEIGHT * zoom(cx))
}

/// Uses the organization pack's families for interface, heading and code text from now on. Only the
/// first call counts: the families are kept for the life of the process.
pub fn set_families(families: Families) {
    let leak = |name: String| -> &'static str { Box::leak(name.into_boxed_str()) };
    FAMILIES.get_or_init(|| (leak(families.sans), leak(families.serif), leak(families.mono)));
}

/// The family for interface and block text.
pub fn sans_family() -> &'static str {
    FAMILIES.get().map_or(SANS, |families| families.0)
}

/// The family for headings and names, such as the app's and the graph's.
pub fn serif_family() -> &'static str {
    FAMILIES.get().map_or(SLAB, |families| families.1)
}

/// The family for code, source and technical labels.
pub fn mono_family() -> &'static str {
    FAMILIES.get().map_or(MONO, |families| families.2)
}

/// Registers the bundled Roboto faces with the text system.
pub fn load_fonts(cx: &mut App) {
    let fonts: Vec<Cow<'static, [u8]>> = vec![
        Cow::Borrowed(include_bytes!("../../../assets/fonts/roboto.ttf")),
        // Italic Text, Such as `_emphasis_`, Needs Roboto's Own Italic Where the System Does Not Slant It.
        Cow::Borrowed(include_bytes!("../../../assets/fonts/roboto-italic.ttf")),
        Cow::Borrowed(include_bytes!("../../../assets/fonts/roboto-slab.ttf")),
        Cow::Borrowed(include_bytes!("../../../assets/fonts/roboto-mono.ttf")),
        // On Linux GPUI Does Not Set the Weight of a Variable Font, So Bold Text Needs Fonts of Its Own.
        #[cfg(target_os = "linux")]
        Cow::Borrowed(include_bytes!("../../../assets/fonts/roboto-bold.ttf")),
        #[cfg(target_os = "linux")]
        Cow::Borrowed(include_bytes!("../../../assets/fonts/roboto-bold-italic.ttf")),
        #[cfg(target_os = "linux")]
        Cow::Borrowed(include_bytes!("../../../assets/fonts/roboto-slab-bold.ttf")),
    ];
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        tracing::warn!(%error, "cannot load bundled fonts");
    }
}

/// Paints the component library in `palette`, so inputs, buttons and scrollbars match the app.
pub fn install(palette: &Palette, cx: &mut App) {
    let size = text_px(cx);
    let mode = if palette.dark { ThemeMode::Dark } else { ThemeMode::Light };
    if Theme::global(cx).mode != mode {
        Theme::change(mode, None, cx);
    }
    let palette = *palette;
    let radii = Pack::get(cx).radii();
    cx.set_global(palette);
    Theme::update(cx, move |theme| {
        theme.font_family = sans_family().into();
        theme.mono_font_family = mono_family().into();
        // The Component Library Sets the Window's Rem to This, So It Carries the Zoom.
        theme.font_size = size;
        theme.radius = px(radii.base);
        theme.radius_lg = px(radii.lg);
        theme.shadow = false;
        theme.highlight_theme = crate::syntax::theme(&palette);
        let colors = &mut theme.colors;
        colors.background = palette.ground;
        colors.foreground = palette.ink;
        colors.border = palette.rule;
        colors.input = palette.rule;
        colors.ring = palette.accent;
        colors.caret = palette.accent;
        colors.selection = palette.accent.opacity(0.28);
        colors.muted = palette.plate;
        colors.muted_foreground = palette.muted;
        colors.accent = palette.plate;
        colors.accent_foreground = palette.ink;
        // Dialogs Dim What Is Behind Them, Enough to Stand Clear of It in Both Themes.
        colors.overlay = if palette.dark { gpui_kit::black() } else { rgb(0x161616).into() }.opacity(0.65);
        colors.popover = palette.sidebar;
        colors.popover_foreground = palette.ink;
        colors.primary = palette.ink;
        colors.primary_foreground = palette.ground;
        colors.primary_hover = palette.ink.opacity(0.88);
        colors.primary_active = palette.ink.opacity(0.8);
        colors.secondary = palette.plate;
        colors.secondary_foreground = palette.ink;
        colors.secondary_hover = palette.plate.opacity(0.8);
        colors.secondary_active = palette.plate;
        colors.list_active = palette.plate;
        colors.list_hover = palette.plate.opacity(0.6);
        colors.link = palette.link;
        colors.link_hover = palette.accent;
        colors.link_active = palette.accent;
        colors.sidebar = palette.sidebar;
        colors.sidebar_foreground = palette.ink;
        colors.sidebar_border = palette.rule;
        colors.sidebar_accent = palette.plate;
        colors.sidebar_accent_foreground = palette.ink;
        colors.danger = palette.danger;
        colors.scrollbar = palette.ground.opacity(0.);
        colors.scrollbar_thumb = palette.faint.opacity(0.5);
        colors.scrollbar_thumb_hover = palette.faint;
    });
}

/// The pack's themes followed by every valid theme file in `directory`, writing an example file into
/// a missing directory. A file named like one of the pack's themes replaces it; files that fail to
/// parse are skipped and reported.
pub fn discover(directory: &Path, pack: &Pack) -> (Vec<Named>, Vec<String>) {
    let mut themes = pack.themes().to_vec();
    if !directory.exists() {
        let written = std::fs::create_dir_all(directory).and_then(|()| std::fs::write(directory.join("example.toml.sample"), EXAMPLE));
        let problems = written.err().map(|error| format!("cannot create {}: {error}", directory.display())).into_iter().collect();
        return (themes, problems);
    }
    let (found, problems) = read_folder(directory, pack.palette(false), pack.palette(true), &[]);
    merge(&mut themes, found);
    (themes, problems)
}

/// Every valid theme file in `directory` but those in `skip`, by file name, on the `light` and
/// `dark` bases, with the problems of those that fail to parse.
pub fn read_folder(directory: &Path, light: Palette, dark: Palette, skip: &[std::path::PathBuf]) -> (Vec<Named>, Vec<String>) {
    let mut themes = Vec::new();
    let mut problems = Vec::new();
    let Ok(entries) = std::fs::read_dir(directory) else { return (themes, problems) };
    let mut paths: Vec<_> = entries.filter_map(Result::ok).map(|entry| entry.path()).collect();
    paths.sort();
    let skip: Vec<_> = skip.iter().filter_map(|path| path.canonicalize().ok()).collect();
    for path in paths {
        let extension = path.extension().and_then(|extension| extension.to_str()).unwrap_or_default();
        if !matches!(extension, "toml" | "json") || path.canonicalize().is_ok_and(|path| skip.contains(&path)) {
            continue;
        }
        let read = std::fs::read_to_string(&path).map_err(|error| error.to_string());
        match read.and_then(|text| parse(&text, extension, light, dark)) {
            Ok(theme) => themes.push(theme),
            Err(error) => problems.push(format!("{}: {error}", path.display())),
        }
    }
    (themes, problems)
}

/// Adds `more` to `themes`, each replacing a theme of the same name in place.
pub fn merge(themes: &mut Vec<Named>, more: Vec<Named>) {
    for theme in more {
        match themes.iter_mut().find(|existing| existing.name == theme.name) {
            Some(existing) => *existing = theme,
            None => themes.push(theme),
        }
    }
}

/// Reads a theme file's text, JSON when `extension` is `json` and TOML otherwise, over the `light`
/// or `dark` palette its `base` names.
pub fn parse(text: &str, extension: &str, light: Palette, dark: Palette) -> Result<Named, String> {
    let file: File = match extension {
        "json" => serde_json::from_str(text).map_err(|error| error.to_string())?,
        _ => toml::from_str(text).map_err(|error| error.to_string())?,
    };
    let base = match file.base {
        Base::Light => light,
        Base::Dark => dark,
    };
    Ok(Named {
        name: file.name,
        palette: base.apply(&file.colors, &file.syntax, &file.callouts)?,
    })
}

/* === Private Functions === */

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

/// Parses `#rrggbb` or `#rrggbbaa`.
fn parse_color(text: &str) -> Option<Hsla> {
    let digits = text.trim().strip_prefix('#')?;
    let value = u32::from_str_radix(digits, 16).ok()?;
    match digits.len() {
        6 => Some(rgb(value).into()),
        8 => Some(rgba(value).into()),
        _ => None,
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn theme_files_override_their_base() {
        let night = parse("name = \"Night\"\nbase = \"dark\"\n[colors]\naccent = \"#ff0000\"\n", "toml", Palette::light(), Palette::dark())
            .unwrap();
        assert_eq!(night.name, "Night");
        assert!(night.palette.dark);
        assert_eq!(night.palette.accent, Hsla::from(rgb(0xFF0000)));
        let day = parse(r##"{"name": "Day", "colors": {"ink": "#000000"}}"##, "json", Palette::light(), Palette::dark()).unwrap();
        assert!(!day.palette.dark, "light is the default base");
        assert_eq!(day.palette.ink, Hsla::from(rgb(0x000000)));
        assert!(parse("name = ", "toml", Palette::light(), Palette::dark()).is_err());
        assert!(parse("name = \"Bad\"\n[colors]\nink = \"red\"\n", "toml", Palette::light(), Palette::dark()).is_err(), "colors are hex");
        let code =
            parse("name = \"Code\"\n[syntax]\nkeyword = \"#00ff00\"\ntype = \"#0000ff\"\n", "toml", Palette::light(), Palette::dark())
                .unwrap();
        assert_eq!(code.palette.syntax.keyword, Hsla::from(rgb(0x00FF00)));
        assert_eq!(code.palette.syntax.kind, Hsla::from(rgb(0x0000FF)));
        assert_eq!(code.palette.syntax.string, Palette::light().syntax.string, "unnamed code colours come from the base");
    }

    #[::core::prelude::v1::test]
    fn user_themes_follow_the_pack_and_replace_its_namesakes() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("dark.toml"), "name = \"Dark\"\nbase = \"dark\"\n[colors]\naccent = \"#00ff00\"\n").unwrap();
        std::fs::write(directory.path().join("night.json"), r##"{"name": "Night", "base": "dark"}"##).unwrap();
        let (themes, problems) = discover(directory.path(), &Pack::embedded());
        assert!(problems.is_empty(), "{problems:?}");
        let names: Vec<_> = themes.iter().map(|theme| theme.name.as_str()).collect();
        assert_eq!(names, ["Light", "Dark", "Night"]);
        assert_eq!(themes[1].palette.accent, Hsla::from(rgb(0x00FF00)));
        assert_eq!(themes[2].palette.accent, Palette::dark().accent);
    }
}
