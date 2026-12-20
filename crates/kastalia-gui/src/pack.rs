/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The theme pack: a folder with a `theme.toml` manifest that names the app, its logos and the light
// and dark themes, plus any further colour themes in `themes/`. Installers put `assets/theme` beside
// the app as `theme/`, which is the source of truth users edit; the same pack is also compiled in, so
// a missing or broken file falls back to the default one by one and the app always starts.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

// Third Party Imports
use gpui_kit::*;
use serde::Deserialize;

// Local Imports
use crate::theme::{self, Named, Palette};

/* === Constants === */

/// The folder name of an installed pack, beside the app or in its resources.
const FOLDER: &str = "theme";

/// The manifest's file name in a pack.
const MANIFEST: &str = "theme.toml";

/// The default pack, compiled in: the manifest, the light and dark themes and the declared logos.
const EMBEDDED: &[(&str, &[u8])] = &[
    ("theme.toml", include_bytes!("../../../assets/theme/theme.toml")),
    ("themes/light.toml", include_bytes!("../../../assets/theme/themes/light.toml")),
    ("themes/dark.toml", include_bytes!("../../../assets/theme/themes/dark.toml")),
    ("logos/transparent-on-light.svg", include_bytes!("../../../assets/theme/logos/transparent-on-light.svg")),
    ("logos/transparent-on-dark.svg", include_bytes!("../../../assets/theme/logos/transparent-on-dark.svg")),
    ("logos/contained-on-light.svg", include_bytes!("../../../assets/theme/logos/contained-on-light.svg")),
    ("logos/contained-on-dark.svg", include_bytes!("../../../assets/theme/logos/contained-on-dark.svg")),
];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A loaded theme pack. Cheap to clone; [`Pack::get`] reads the one [`install`] set.
#[derive(Clone)]
pub struct Pack(Arc<Inner>);

struct Inner {
    // The folder it was read from; `None` when only the compiled-in pack was used.
    root: Option<PathBuf>,
    name: SharedString,
    light: Palette,
    dark: Palette,
    // The pack's themes in menu order: light, dark, then the others by file name.
    themes: Vec<Named>,
    // Logos by treatment, then surface: light, then dark.
    logos: [[Option<Arc<Image>>; 2]; 2],
    // SVG logos drawn at exact device pixels, by treatment row, surface and size.
    rasters: Mutex<HashMap<(usize, bool, u32), Arc<RenderImage>>>,
    problems: Vec<String>,
}

/// The manifest, `theme.toml`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    name: Option<String>,

    #[serde(default)]
    themes: Themes,

    #[serde(default)]
    logos: Logos,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Themes {
    light: Option<String>,
    dark: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Logos {
    #[serde(default)]
    transparent: Surfaces,

    #[serde(default)]
    contained: Surfaces,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Surfaces {
    on_light: Option<String>,
    on_dark: Option<String>,
}

/* === Enums === */

/// How a logo is drawn: on its own plate, or straight on the surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Treatment {
    /// No background of its own.
    Transparent,

    /// Sits on its own plate.
    #[allow(dead_code, reason = "part of the pack format; no view draws a plated logo yet")]
    Contained,
}

/* === Traits === */

/* === Implementations === */

impl Global for Pack {}

impl Pack {
    /// The installed pack, or the compiled-in one when none was installed, as in tests.
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_else(Self::embedded)
    }

    /// The compiled-in default pack.
    pub fn embedded() -> Self {
        Self::load(None)
    }

    /// Reads the pack in `root`, taking each file it lacks or cannot read from the compiled-in pack.
    pub fn load(root: Option<&Path>) -> Self {
        let mut problems = Vec::new();
        let source = Source { root };
        let manifest = match source.text(MANIFEST, &mut problems) {
            Some(text) => toml::from_str::<Manifest>(&text).unwrap_or_else(|error| {
                problems.push(format!("{}: {error}", source.show(MANIFEST)));
                embedded_manifest()
            }),
            None => embedded_manifest(),
        };
        let fallback = embedded_manifest();
        let light_path = manifest.themes.light.or(fallback.themes.light).unwrap_or_default();
        let dark_path = manifest.themes.dark.or(fallback.themes.dark).unwrap_or_default();
        let light = source.theme(&light_path, "themes/light.toml", Palette::light(), Palette::dark(), &mut problems);
        let dark = source.theme(&dark_path, "themes/dark.toml", Palette::light(), Palette::dark(), &mut problems);
        let mut themes = vec![light.clone(), dark.clone()];
        if let Some(root) = root {
            let skip = [root.join(&light_path), root.join(&dark_path)];
            let (others, more) = theme::read_folder(&root.join("themes"), light.palette, dark.palette, &skip);
            problems.extend(more);
            theme::merge(&mut themes, others);
        }
        let mut logo = |declared: Option<String>, default: Option<String>| -> Option<Arc<Image>> {
            source.image(declared.as_deref(), default.as_deref(), &mut problems)
        };
        let logos = [
            [
                logo(manifest.logos.transparent.on_light, fallback.logos.transparent.on_light),
                logo(manifest.logos.transparent.on_dark, fallback.logos.transparent.on_dark),
            ],
            [
                logo(manifest.logos.contained.on_light, fallback.logos.contained.on_light),
                logo(manifest.logos.contained.on_dark, fallback.logos.contained.on_dark),
            ],
        ];
        let name = manifest.name.or(fallback.name).unwrap_or_else(|| crate::product!().to_owned());
        Self(Arc::new(Inner {
            root: root.map(Path::to_path_buf),
            name: name.into(),
            light: light.palette,
            dark: dark.palette,
            themes,
            logos,
            rasters: Mutex::default(),
            problems,
        }))
    }

    /// The folder the pack was read from, if it was not only the compiled-in one.
    pub fn root(&self) -> Option<&Path> {
        self.0.root.as_deref()
    }

    /// The app's name as the pack gives it.
    pub fn name(&self) -> SharedString {
        self.0.name.clone()
    }

    /// The palette the System choice uses in light or dark appearance.
    pub fn palette(&self, dark: bool) -> Palette {
        if dark { self.0.dark } else { self.0.light }
    }

    /// The pack's themes: light, dark, then any others.
    pub fn themes(&self) -> &[Named] {
        &self.0.themes
    }

    /// The logo of `treatment` for a light or `dark` surface, as the pack holds it.
    pub fn logo(&self, treatment: Treatment, dark: bool) -> Option<Arc<Image>> {
        self.0.logos[row(treatment)][usize::from(dark)].clone()
    }

    /// The logo for `img` at `length`, kept sharp: an SVG logo is drawn at exactly the window's device
    /// pixels, since GPUI would otherwise draw it at its own size and shrink that on the GPU.
    pub fn crisp_logo(&self, treatment: Treatment, dark: bool, length: impl Into<AbsoluteLength>) -> Option<ImageSource> {
        let logo = self.logo(treatment, dark)?;
        if logo.format != ImageFormat::Svg {
            return Some(logo.into());
        }
        let pack = self.clone();
        let length = length.into();
        Some(ImageSource::Custom(Arc::new(move |window, cx| {
            let side = (f32::from(length.to_pixels(window.rem_size())) * window.scale_factor()).round().max(1.) as u32;
            let key = (row(treatment), dark, side);
            if let Some(raster) = pack.0.rasters.lock().ok()?.get(&key) {
                return Some(Ok(raster.clone()));
            }
            let renderer = cx.svg_renderer();
            let device = DevicePixels(side as i32);
            let raster =
                renderer.parse_svg(logo.bytes()).and_then(|svg| renderer.render_parsed(&svg, SvgSize::ExactSize(size(device, device))));
            match raster {
                Ok(raster) => {
                    pack.0.rasters.lock().ok()?.insert(key, raster.clone());
                    Some(Ok(raster))
                }
                Err(error) => Some(Err(ImageCacheError::Usvg(Arc::new(error)))),
            }
        })))
    }

    /// What could not be read, each already replaced by the compiled-in default.
    pub fn problems(&self) -> &[String] {
        &self.0.problems
    }
}

/// A logo treatment's row in the pack's logo table.
fn row(treatment: Treatment) -> usize {
    match treatment {
        Treatment::Transparent => 0,
        Treatment::Contained => 1,
    }
}

/// Where pack files come from: the installed folder first, then the compiled-in pack.
struct Source<'a> {
    root: Option<&'a Path>,
}

impl Source<'_> {
    fn show(&self, relative: &str) -> String {
        self.root.map_or_else(|| relative.to_owned(), |root| root.join(relative).display().to_string())
    }

    /// The installed file's bytes, reporting a declared file that cannot be read.
    fn installed(&self, relative: &str, problems: &mut Vec<String>) -> Option<Vec<u8>> {
        let root = self.root?;
        match std::fs::read(root.join(relative)) {
            Ok(bytes) => Some(bytes),
            Err(error) => {
                problems.push(format!("{}: {error}", self.show(relative)));
                None
            }
        }
    }

    fn text(&self, relative: &str, problems: &mut Vec<String>) -> Option<String> {
        let bytes = self.installed(relative, problems)?;
        String::from_utf8(bytes).map_err(|_| problems.push(format!("{}: not UTF-8", self.show(relative)))).ok()
    }

    /// The theme at `relative`, or the compiled-in one at `default`.
    fn theme(&self, relative: &str, default: &str, light: Palette, dark: Palette, problems: &mut Vec<String>) -> Named {
        if let Some(text) = self.text(relative, problems) {
            match theme::parse(&text, extension(relative), light, dark) {
                Ok(named) => return named,
                Err(error) => problems.push(format!("{}: {error}", self.show(relative))),
            }
        }
        let text = std::str::from_utf8(embedded(default).unwrap_or_default()).unwrap_or_default();
        theme::parse(text, "toml", light, dark).expect("the compiled-in themes parse")
    }

    /// The image at `declared`, or the compiled-in one at `default`.
    fn image(&self, declared: Option<&str>, default: Option<&str>, problems: &mut Vec<String>) -> Option<Arc<Image>> {
        if let Some(relative) = declared {
            match image_format(relative) {
                Some(format) => {
                    if let Some(bytes) = self.installed(relative, problems) {
                        return Some(Arc::new(Image::from_bytes(format, bytes)));
                    }
                }
                None => problems.push(format!("{}: not an SVG, PNG, JPEG, WebP, GIF or BMP image", self.show(relative))),
            }
        }
        let default = default?;
        Some(Arc::new(Image::from_bytes(image_format(default)?, embedded(default)?.to_vec())))
    }
}

/* === Public Functions === */

/// Finds the installed pack and makes it the app's. Returns the problems found while reading it.
pub fn install(cx: &mut App) -> Vec<String> {
    let root = locate();
    let pack = Pack::load(root.as_deref());
    match pack.root() {
        Some(root) => tracing::info!(root = %root.display(), "theme pack"),
        None => tracing::info!("theme pack: compiled in"),
    }
    let problems = pack.problems().to_vec();
    for problem in &problems {
        tracing::warn!(%problem, "theme pack");
    }
    cx.set_global(pack);
    problems
}

/// The installed pack's folder: `KASTALIA_THEME`, else the first of `theme` beside the executable
/// (Windows and portable archives), in the bundle's `Resources` (macOS) or in `lib/kastalia` beside
/// its `bin` (deb, rpm and AppImage) that holds a manifest. Debug builds then try the repository's.
pub fn locate() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("KASTALIA_THEME") {
        return Some(PathBuf::from(path));
    }
    let exe = std::env::current_exe().ok()?;
    let candidates = exe.parent().map(candidates).unwrap_or_default();
    let development = cfg!(debug_assertions).then(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/theme"));
    candidates.into_iter().chain(development).find(|path| path.join(MANIFEST).is_file())
}

/* === Private Functions === */

/// Where installers put the pack, relative to the folder that holds the executable.
fn candidates(bin: &Path) -> Vec<PathBuf> {
    vec![bin.join(FOLDER), bin.join("../Resources").join(FOLDER), bin.join("../lib/kastalia").join(FOLDER)]
}

fn embedded_manifest() -> Manifest {
    let text = std::str::from_utf8(embedded(MANIFEST).unwrap_or_default()).unwrap_or_default();
    toml::from_str(text).expect("the compiled-in manifest parses")
}

fn embedded(relative: &str) -> Option<&'static [u8]> {
    EMBEDDED.iter().find(|(path, _)| *path == relative).map(|(_, bytes)| *bytes)
}

fn extension(path: &str) -> &str {
    Path::new(path).extension().and_then(|extension| extension.to_str()).unwrap_or_default()
}

fn image_format(path: &str) -> Option<ImageFormat> {
    match extension(path).to_ascii_lowercase().as_str() {
        "svg" => Some(ImageFormat::Svg),
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "webp" => Some(ImageFormat::Webp),
        "gif" => Some(ImageFormat::Gif),
        "bmp" => Some(ImageFormat::Bmp),
        _ => None,
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_compiled_in_pack_matches_the_built_in_palettes() {
        let pack = Pack::embedded();
        assert!(pack.problems().is_empty(), "{:?}", pack.problems());
        assert_eq!(pack.name(), "Kastalia");
        let names: Vec<_> = pack.themes().iter().map(|theme| theme.name.as_str()).collect();
        assert_eq!(names, ["Light", "Dark"]);
        assert!(!pack.palette(false).dark);
        assert!(pack.palette(true).dark);
        assert_eq!(pack.palette(false).accent, Palette::light().accent);
        assert_eq!(pack.palette(true).ink, Palette::dark().ink);
        for treatment in [Treatment::Transparent, Treatment::Contained] {
            for dark in [false, true] {
                assert_eq!(pack.logo(treatment, dark).map(|logo| logo.format), Some(ImageFormat::Svg));
            }
        }
    }

    #[::core::prelude::v1::test]
    fn an_installed_pack_overrides_the_compiled_in_one_file_by_file() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        std::fs::create_dir_all(path.join("themes")).unwrap();
        std::fs::create_dir_all(path.join("logos")).unwrap();
        std::fs::write(
            path.join(MANIFEST),
            "name = \"Notes\"\n[themes]\nlight = \"themes/day.toml\"\ndark = \"themes/missing.toml\"\n\
             [logos.transparent]\non_light = \"logos/mark.png\"\non_dark = \"logos/gone.svg\"\n",
        )
        .unwrap();
        std::fs::write(path.join("themes/day.toml"), "name = \"Day\"\n[colors]\naccent = \"#ff0000\"\n").unwrap();
        std::fs::write(path.join("themes/sepia.toml"), "name = \"Sepia\"\nbase = \"light\"\n").unwrap();
        std::fs::write(path.join("themes/broken.toml"), "name = ").unwrap();
        std::fs::write(path.join("logos/mark.png"), b"not really a png").unwrap();
        let pack = Pack::load(Some(path));
        assert_eq!(pack.name(), "Notes");
        let names: Vec<_> = pack.themes().iter().map(|theme| theme.name.as_str()).collect();
        assert_eq!(names, ["Day", "Dark", "Sepia"], "the missing dark theme falls back, the broken one is skipped");
        assert_eq!(pack.palette(false).accent, Hsla::from(rgb(0xFF0000)));
        let sepia = &pack.themes()[2];
        assert_eq!(sepia.palette.accent, Hsla::from(rgb(0xFF0000)), "`base` names the pack's light theme");
        assert_eq!(pack.logo(Treatment::Transparent, false).map(|logo| logo.format), Some(ImageFormat::Png));
        assert_eq!(pack.logo(Treatment::Transparent, true).map(|logo| logo.format), Some(ImageFormat::Svg), "a missing logo falls back");
        assert_eq!(pack.problems().len(), 3, "{:?}", pack.problems());
    }

    #[::core::prelude::v1::test]
    fn a_broken_manifest_falls_back_to_the_compiled_in_one() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(MANIFEST), "colour = \"red\"\n").unwrap();
        let pack = Pack::load(Some(root.path()));
        assert_eq!(pack.name(), "Kastalia");
        assert!(pack.logo(Treatment::Contained, true).is_some());
        assert!(!pack.problems().is_empty());
    }

    #[::core::prelude::v1::test]
    fn installers_put_the_pack_where_it_is_looked_for() {
        let bin = Path::new("/opt/app/bin");
        let found = candidates(bin);
        assert_eq!(found[0], bin.join("theme"));
        assert_eq!(found[1], bin.join("../Resources/theme"));
        assert_eq!(found[2], bin.join("../lib/kastalia/theme"));
    }
}

#[cfg(test)]
mod drawing_tests {
    // Explicit Imports: GPUI's Glob Would Shadow the Built-In Test Attribute the Harness Expands To.
    use super::{Pack, Treatment};
    use gpui_kit::{DevicePixels, ImageSource, TestAppContext, px, size};
    use std::sync::Arc;

    #[gpui_kit::test]
    fn an_svg_logo_is_drawn_at_the_window_s_own_device_pixels(cx: &mut TestAppContext) {
        let window = cx.add_empty_window();
        window.update(|window, cx| {
            let Some(ImageSource::Custom(load)) = Pack::embedded().crisp_logo(Treatment::Transparent, false, px(28.)) else {
                panic!("the default logo is an SVG, drawn on demand");
            };
            let side = DevicePixels((28. * window.scale_factor()).round() as i32);
            let raster = load(window, cx).expect("drawn").expect("parsed");
            assert_eq!(raster.size(0), size(side, side));
            let again = load(window, cx).expect("drawn").expect("parsed");
            assert!(Arc::ptr_eq(&raster, &again), "the second frame reuses the first drawing");
        });
    }
}
