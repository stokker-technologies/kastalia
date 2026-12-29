/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The organization pack: a folder with an `organization.toml` manifest that gives the app its display
// identity (name, window title, the organization that provides it), its logos and app icon, the light
// and dark themes plus any further colour themes in `themes/`, its fonts and corner radii, and how it
// updates. Installers put `assets/organization` (or the pack an organization builds with) beside the
// app as `organization/`, which is the source of truth users edit; the default pack is also compiled
// in, so a missing or broken file falls back to the default one by one and the app always starts.
// The executable's identity (identifier, data folders, link scheme, update key) stays compiled in.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

// Third Party Imports
use gpui_kit::*;
use serde::Deserialize;

// Local Imports
use crate::theme::{self, Named, Palette};

/* === Constants === */

/// The folder name of an installed pack, beside the app or in its resources.
const FOLDER: &str = "organization";

/// The manifest's file name in a pack.
const MANIFEST: &str = "organization.toml";

/// The variable that names another pack folder, as for trying a pack before building with it.
const VARIABLE: &str = "KASTALIA_ORGANIZATION";

/// The default pack, compiled in: the manifest, the light and dark themes and the declared logos.
const EMBEDDED: &[(&str, &[u8])] = &[
    ("organization.toml", include_bytes!("../../../assets/organization/organization.toml")),
    ("themes/light.toml", include_bytes!("../../../assets/organization/themes/light.toml")),
    ("themes/dark.toml", include_bytes!("../../../assets/organization/themes/dark.toml")),
    ("logos/detailed-free-light-plain.svg", include_bytes!("../../../assets/organization/logos/detailed-free-light-plain.svg")),
    ("logos/detailed-free-dark-plain.svg", include_bytes!("../../../assets/organization/logos/detailed-free-dark-plain.svg")),
    ("logos/simplified-free-light-plain.svg", include_bytes!("../../../assets/organization/logos/simplified-free-light-plain.svg")),
    ("logos/simplified-free-dark-plain.svg", include_bytes!("../../../assets/organization/logos/simplified-free-dark-plain.svg")),
];

/// The `feed` of a build that has no update feed of its own, such as one an organization branded
/// without running a feed: it never checks, because the project's releases would replace it.
pub const NO_FEED: &str = "none";

/// The largest font file a pack may bring, so a wrong path cannot load a huge file into the text system.
const FONT_LIMIT: u64 = 32 * 1024 * 1024;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A loaded organization pack. Cheap to clone; [`Pack::get`] reads the one [`install`] set.
#[derive(Clone)]
pub struct Pack(Arc<Inner>);

struct Inner {
    // The folder it was read from; `None` when only the compiled-in pack was used.
    root: Option<PathBuf>,
    name: SharedString,
    title: SharedString,
    organization: Option<Organization>,
    light: Palette,
    dark: Palette,
    // The pack's themes in menu order: light, dark, then the others by file name.
    themes: Vec<Named>,
    // Logos by treatment, then surface: light, then dark.
    logos: [[Option<Arc<Image>>; 2]; 2],
    // SVG logos drawn at exact device pixels, by treatment row, surface and size.
    rasters: Mutex<HashMap<(usize, bool, u32), Arc<RenderImage>>>,
    // The installed app icon's PNG master, when the installed pack declares one that reads.
    icon: Option<Vec<u8>>,
    families: Families,
    // Font files the pack brings, registered with the text system by `install`.
    fonts: Vec<Vec<u8>>,
    radii: Radii,
    // The policy the pack read; the running app reads the installed one through `policy`.
    #[cfg_attr(not(test), allow(dead_code))]
    updates: UpdatePolicy,
    servers: Vec<ServerPreset>,
    bundled: Vec<PathBuf>,
    problems: Vec<String>,
}

/// Who provides this build, as the About dialog names it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Organization {
    pub name: String,

    #[serde(default)]
    pub unit: Option<String>,

    #[serde(default)]
    pub website: Option<String>,
}

/// A server the pack suggests in Add Server, such as the organization's own. A preset only fills in
/// the address; signing in works as for any server.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ServerPreset {
    /// The name Add Server shows.
    pub name: String,

    /// The server's address, as typed in Add Server.
    pub url: String,

    /// One sentence under the name.
    #[serde(default)]
    pub description: Option<String>,

    /// Whether Add Server opens with this address filled in; the first such preset wins.
    #[serde(default)]
    pub default: bool,

    /// Whether the first screen offers it as a choice of its own, for people without a server: a
    /// hosted service with a login. The first such preset wins.
    #[serde(default)]
    pub hosted: bool,
}

/// The font families interface, heading and code text use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Families {
    pub sans: String,
    pub serif: String,
    pub mono: String,
}

/// Corner radii of controls, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Radii {
    /// Buttons, inputs and other small controls.
    pub base: f32,

    /// Cards, popovers and dialogs.
    pub lg: f32,
}

/// Where this build's updates come from and how they start, as the pack sets it. The pack sets
/// defaults only; forbidding updates or locking the choice is the organization policy's job.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UpdatePolicy {
    #[serde(default)]
    pub mode: UpdateMode,

    /// The release feed, when not the project's own; [`NO_FEED`] for a build that has none.
    #[serde(default)]
    pub feed: Option<String>,
}

/// The manifest, `organization.toml`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    #[serde(default)]
    app: AppSection,

    #[serde(default)]
    theme: ThemeSection,

    #[serde(default)]
    updates: Option<UpdatePolicy>,

    #[serde(default)]
    servers: Vec<ServerPreset>,

    // Read by the packaging script only; declared so the app accepts it.
    #[serde(default)]
    #[allow(dead_code, reason = "installer artwork is read by tools/scripts/package.py")]
    installer: Option<Installer>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct AppSection {
    label: Option<String>,
    title_template: Option<String>,
    organization: Option<Organization>,

    #[serde(default)]
    artwork: Artwork,

    #[serde(default)]
    logos: Logos,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Artwork {
    application: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeSection {
    light: Option<String>,
    dark: Option<String>,

    #[serde(default)]
    fonts: Fonts,

    #[serde(default)]
    corner_radii: CornerRadii,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fonts {
    sans: Option<String>,
    serif: Option<String>,
    mono: Option<String>,

    #[serde(default)]
    files: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CornerRadii {
    base: Option<f32>,
    lg: Option<f32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code, reason = "installer artwork is read by tools/scripts/package.py")]
struct Installer {
    header_image: Option<String>,
    sidebar_image: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Logos {
    #[serde(default)]
    transparent: Surfaces,

    #[serde(default)]
    small: Surfaces,

    // Packs written before the small mark may still declare it; no view draws a plated logo.
    #[serde(default)]
    #[allow(dead_code, reason = "accepted so that older packs still read")]
    contained: Surfaces,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Surfaces {
    on_light: Option<String>,
    on_dark: Option<String>,
}

/* === Enums === */

/// Which drawing of the logo: the full one, or its simpler small mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Treatment {
    /// The full logo, with no background of its own.
    Transparent,

    /// The same logo with less detail, for small sizes.
    Small,
}

/// When the app looks for updates.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpdateMode {
    /// Checks at launch and every hour, and stages new releases in the background.
    #[default]
    Automatic,

    /// Checks only when asked.
    Manual,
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
        let (app, theme, fallback_app, fallback_theme) = (manifest.app, manifest.theme, fallback.app, fallback.theme);
        let light_path = theme.light.clone().or(fallback_theme.light).unwrap_or_default();
        let dark_path = theme.dark.clone().or(fallback_theme.dark).unwrap_or_default();
        let light = source.theme(theme.light.as_deref(), "themes/light.toml", Palette::light(), Palette::dark(), &mut problems);
        let dark = source.theme(theme.dark.as_deref(), "themes/dark.toml", Palette::light(), Palette::dark(), &mut problems);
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
        // A pack with a logo but no small mark uses its logo at small sizes too, never the default mark.
        let mut surface = |full: Option<String>, small: Option<String>, default: Option<String>, default_small: Option<String>| {
            let own = full.is_some() && small.is_none();
            let full = logo(full, default);
            let small = if own { full.clone() } else { logo(small, default_small) };
            [full, small]
        };
        let (full, small) = (app.logos.transparent, app.logos.small);
        let (default, default_small) = (fallback_app.logos.transparent, fallback_app.logos.small);
        let [light_full, light_small] = surface(full.on_light, small.on_light, default.on_light, default_small.on_light);
        let [dark_full, dark_small] = surface(full.on_dark, small.on_dark, default.on_dark, default_small.on_dark);
        let logos = [[light_full, dark_full], [light_small, dark_small]];
        let icon = app.artwork.application.as_deref().and_then(|relative| {
            let bytes = source.installed(relative, &mut problems)?;
            let png = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).is_ok();
            png.then_some(bytes).or_else(|| {
                problems.push(format!("{}: the application artwork must be a PNG", source.show(relative)));
                None
            })
        });
        let name = nonempty(app.label).or(fallback_app.label).unwrap_or_else(|| crate::product!().to_owned());
        let title = nonempty(app.title_template).unwrap_or_else(|| "{app}".to_owned()).replace("{app}", &name);
        let families = Families {
            sans: nonempty(theme.fonts.sans).or(fallback_theme.fonts.sans).unwrap_or_else(|| theme::SANS.to_owned()),
            serif: nonempty(theme.fonts.serif).or(fallback_theme.fonts.serif).unwrap_or_else(|| theme::SLAB.to_owned()),
            mono: nonempty(theme.fonts.mono).or(fallback_theme.fonts.mono).unwrap_or_else(|| theme::MONO.to_owned()),
        };
        let fonts = theme.fonts.files.iter().filter_map(|relative| source.font(relative, &mut problems)).collect();
        let radius = |value: Option<f32>, default: Option<f32>| {
            value.filter(|value| value.is_finite() && (0. ..=24.).contains(value)).or(default).unwrap_or(2.)
        };
        let radii = Radii {
            base: radius(theme.corner_radii.base, fallback_theme.corner_radii.base),
            lg: radius(theme.corner_radii.lg, fallback_theme.corner_radii.lg),
        };
        let servers = manifest
            .servers
            .into_iter()
            .filter(|server| {
                let named = !server.name.trim().is_empty() && !server.url.trim().is_empty();
                if !named {
                    problems.push(format!("{}: a server preset needs a name and a url", source.show(MANIFEST)));
                }
                named && crate::policy::get().server(&kastalia_engine::sync::server_url(&server.url)).is_ok()
            })
            .collect();
        Self(Arc::new(Inner {
            root: root.map(Path::to_path_buf),
            name: name.into(),
            title: title.into(),
            organization: app.organization.filter(|organization| !organization.name.trim().is_empty()),
            light: light.palette,
            dark: dark.palette,
            themes,
            logos,
            rasters: Mutex::default(),
            icon,
            families,
            fonts,
            radii,
            updates: manifest.updates.unwrap_or_default(),
            servers,
            bundled: root.map(bundled).unwrap_or_default(),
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

    /// The window title: the pack's template with the app's name filled in.
    pub fn title(&self) -> SharedString {
        self.0.title.clone()
    }

    /// The organization that provides this build, if the pack names one.
    pub fn organization(&self) -> Option<&Organization> {
        self.0.organization.as_ref()
    }

    /// The installed pack's app icon as PNG bytes, when it declares one; the compiled-in icon
    /// otherwise stands, since installers bake it into the executable.
    pub fn icon(&self) -> Option<&[u8]> {
        self.0.icon.as_deref()
    }

    /// The app icon as a PNG: the pack's, else the compiled-in one.
    pub fn app_icon(&self) -> &[u8] {
        self.icon().unwrap_or(include_bytes!("../../../assets/icons/128x128@2x.png"))
    }

    /// The font families interface, heading and code text use.
    pub fn families(&self) -> &Families {
        &self.0.families
    }

    /// Corner radii of controls.
    pub fn radii(&self) -> Radii {
        self.0.radii
    }

    /// Candidate bundles for the plugin manager to inspect, in file name order.
    pub fn bundled(&self) -> &[PathBuf] {
        &self.0.bundled
    }

    /// The servers Add Server suggests, in the pack's order.
    pub fn servers(&self) -> &[ServerPreset] {
        &self.0.servers
    }

    /// The hosted service the first screen offers, if the pack names one.
    pub fn hosted_server(&self) -> Option<&ServerPreset> {
        self.0.servers.iter().find(|server| server.hosted)
    }

    /// The preset Add Server opens with, if one is marked `default`.
    pub fn default_server(&self) -> Option<&ServerPreset> {
        self.0.servers.iter().find(|server| server.default)
    }

    /// How this build updates.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn updates(&self) -> &UpdatePolicy {
        &self.0.updates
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
        Treatment::Small => 1,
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

    /// The installed file's bytes, reporting a declared file that cannot be read or that lies outside
    /// the pack.
    fn installed(&self, relative: &str, problems: &mut Vec<String>) -> Option<Vec<u8>> {
        let root = self.root?;
        let path = match inside(root, relative) {
            Ok(path) => path,
            Err(error) => {
                problems.push(format!("{}: {error}", self.show(relative)));
                return None;
            }
        };
        match std::fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(error) => {
                problems.push(format!("{}: {error}", self.show(relative)));
                None
            }
        }
    }

    /// A font file the pack brings; there is no compiled-in one to fall back to.
    fn font(&self, relative: &str, problems: &mut Vec<String>) -> Option<Vec<u8>> {
        if !matches!(extension(relative).to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc") {
            problems.push(format!("{}: fonts must be TTF, OTF or TTC files", self.show(relative)));
            return None;
        }
        if let Some(root) = self.root
            && let Ok(path) = inside(root, relative)
            && std::fs::metadata(&path).is_ok_and(|metadata| metadata.len() > FONT_LIMIT)
        {
            problems.push(format!("{}: larger than {} MiB", self.show(relative), FONT_LIMIT / 1024 / 1024));
            return None;
        }
        self.installed(relative, problems)
    }

    fn text(&self, relative: &str, problems: &mut Vec<String>) -> Option<String> {
        let bytes = self.installed(relative, problems)?;
        String::from_utf8(bytes).map_err(|_| problems.push(format!("{}: not UTF-8", self.show(relative)))).ok()
    }

    /// The theme the pack declares at `declared`, or the compiled-in one at `default`.
    fn theme(&self, declared: Option<&str>, default: &str, light: Palette, dark: Palette, problems: &mut Vec<String>) -> Named {
        if let Some(relative) = declared
            && let Some(text) = self.text(relative, problems)
        {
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
        Some(root) => tracing::info!(root = %root.display(), "organization pack"),
        None => tracing::info!("organization pack: compiled in"),
    }
    let mut problems = pack.problems().to_vec();
    if !pack.0.fonts.is_empty() {
        let fonts = pack.0.fonts.iter().map(|bytes| Cow::Owned(bytes.clone())).collect();
        if let Err(error) = cx.text_system().add_fonts(fonts) {
            problems.push(format!("cannot load the pack's fonts: {error}"));
        }
    }
    theme::set_families(pack.families().clone());
    for problem in &problems {
        tracing::warn!(%problem, "organization pack");
    }
    cx.set_global(pack);
    problems
}

/// The app's name from the installed pack, for text built where no `App` is at hand, such as menus,
/// and before any window exists, as when a staged update names its uninstall entry at launch.
pub fn label() -> &'static str {
    static LABEL: OnceLock<&'static str> = OnceLock::new();
    LABEL.get_or_init(|| {
        let label = nonempty(installed_manifest().app.label).unwrap_or_else(|| crate::product!().to_owned());
        Box::leak(label.into_boxed_str())
    })
}

/// The update policy of the installed pack, read before any window or `App` exists, as when a
/// staged update is installed at launch.
pub fn update_policy() -> &'static UpdatePolicy {
    static POLICY: OnceLock<UpdatePolicy> = OnceLock::new();
    POLICY.get_or_init(|| installed_manifest().updates.unwrap_or_default())
}

/// The installed pack's manifest, or the compiled-in one when there is none or it does not parse.
fn installed_manifest() -> Manifest {
    let text = locate().and_then(|root| inside(&root, MANIFEST).ok()).and_then(|path| std::fs::read_to_string(path).ok());
    text.and_then(|text| toml::from_str::<Manifest>(&text).ok()).unwrap_or_else(embedded_manifest)
}

/// The installed pack's folder: `KASTALIA_ORGANIZATION`, else the first of `organization` beside the executable
/// (Windows and portable archives), in the bundle's `Resources` (macOS) or in `lib/kastalia` beside
/// its `bin` (deb, rpm and AppImage) that holds a manifest. Debug builds then try the repository's.
pub fn locate() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(VARIABLE) {
        return Some(PathBuf::from(path));
    }
    let exe = kastalia_cli::executable().ok()?;
    let candidates = exe.parent().map(candidates).unwrap_or_default();
    let development = cfg!(debug_assertions).then(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets").join(FOLDER));
    candidates.into_iter().chain(development).find(|path| path.join(MANIFEST).is_file())
}

/* === Private Functions === */

/// Where installers put the pack, relative to the folder that holds the executable.
fn candidates(bin: &Path) -> Vec<PathBuf> {
    vec![bin.join(FOLDER), bin.join("../Resources").join(FOLDER), bin.join("../lib/kastalia").join(FOLDER)]
}

/// `relative` under `root`, refused when it is absolute, climbs out with `..` or, through a link,
/// resolves outside the pack.
fn inside(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let path = Path::new(relative);
    let plain = path.components().all(|component| matches!(component, Component::Normal(_)));
    if relative.is_empty() || !plain || relative.contains(':') {
        return Err("not a path inside the pack".to_owned());
    }
    let joined = root.join(path);
    if let (Ok(base), Ok(resolved)) = (root.canonicalize(), joined.canonicalize())
        && !resolved.starts_with(&base)
    {
        return Err("leads outside the pack".to_owned());
    }
    Ok(joined)
}

/// Only direct children of the pack's plugins folder. The manager checks the package itself.
fn bundled(root: &Path) -> Vec<PathBuf> {
    let Ok(folder) = inside(root, "plugins") else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(&folder) else { return Vec::new() };
    let mut paths: Vec<_> = entries
        .flatten()
        .filter_map(|entry| inside(&folder, entry.file_name().to_str()?).ok())
        .filter(|path| path.extension().is_some_and(|ext| ext == "kastalia-plugin") || path.join("plugin.toml").is_file())
        .collect();
    paths.sort();
    paths
}

/// A string that is not blank.
fn nonempty(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.trim().is_empty())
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
        assert_eq!(pack.title(), "Kastalia");
        assert_eq!(pack.organization().map(|organization| organization.name.as_str()), Some("Stokker Technologies"));
        let names: Vec<_> = pack.themes().iter().map(|theme| theme.name.as_str()).collect();
        assert_eq!(names, ["Light", "Dark"]);
        assert!(!pack.palette(false).dark);
        assert!(pack.palette(true).dark);
        assert_eq!(pack.palette(false).accent, Palette::light().accent);
        assert_eq!(pack.palette(true).ink, Palette::dark().ink);
        for treatment in [Treatment::Transparent, Treatment::Small] {
            for dark in [false, true] {
                assert_eq!(pack.logo(treatment, dark).map(|logo| logo.format), Some(ImageFormat::Svg));
            }
        }
        assert_eq!(
            pack.families(),
            &Families {
                sans: theme::SANS.into(),
                serif: theme::SLAB.into(),
                mono: theme::MONO.into()
            }
        );
        assert_eq!(pack.radii(), Radii { base: 2., lg: 2. });
        assert_eq!(pack.updates(), &UpdatePolicy { mode: UpdateMode::Automatic, feed: None });
        assert!(pack.icon().is_none(), "the compiled-in icon is baked into the executable instead");
        assert!(pack.servers().is_empty(), "the default pack suggests no server");
    }

    #[::core::prelude::v1::test]
    fn the_repository_pack_reads_without_problems() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/organization");
        let pack = Pack::load(Some(&root));
        assert!(pack.problems().is_empty(), "{:?}", pack.problems());
        assert!(pack.icon().is_some(), "the installed pack's icon is the window icon's source");
    }

    #[::core::prelude::v1::test]
    fn an_installed_pack_overrides_the_compiled_in_one_file_by_file() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        std::fs::create_dir_all(path.join("themes")).unwrap();
        std::fs::create_dir_all(path.join("logos")).unwrap();
        std::fs::write(
            path.join(MANIFEST),
            "[app]\nlabel = \"Notes\"\ntitle_template = \"{app} for Example Lab\"\n\
             [app.organization]\nname = \"Example Lab\"\nwebsite = \"https://example.com\"\n\
             [app.logos.transparent]\non_light = \"logos/mark.png\"\non_dark = \"logos/gone.svg\"\n\
             [theme]\nlight = \"themes/day.toml\"\ndark = \"themes/missing.toml\"\n\
             [theme.fonts]\nmono = \"Iosevka\"\nfiles = [\"fonts/missing.ttf\", \"fonts/readme.txt\"]\n\
             [theme.corner_radii]\nbase = 6\nlg = 400\n\
             [updates]\nmode = \"manual\"\nfeed = \"https://example.com/latest.json\"\n\
             [[servers]]\nname = \"Lab Sync\"\nurl = \"sync.example.com\"\ndescription = \"The lab's graphs.\"\ndefault = true\n\
             [[servers]]\nname = \"\"\nurl = \"nameless.example.com\"\n",
        )
        .unwrap();
        std::fs::write(path.join("themes/day.toml"), "name = \"Day\"\n[colors]\naccent = \"#ff0000\"\n").unwrap();
        std::fs::write(path.join("themes/sepia.toml"), "name = \"Sepia\"\nbase = \"light\"\n").unwrap();
        std::fs::write(path.join("themes/broken.toml"), "name = ").unwrap();
        std::fs::write(path.join("logos/mark.png"), b"not really a png").unwrap();
        let pack = Pack::load(Some(path));
        assert_eq!(pack.name(), "Notes");
        assert_eq!(pack.title(), "Notes for Example Lab");
        let organization = pack.organization().unwrap();
        assert_eq!((organization.name.as_str(), organization.website.as_deref()), ("Example Lab", Some("https://example.com")));
        let names: Vec<_> = pack.themes().iter().map(|theme| theme.name.as_str()).collect();
        assert_eq!(names, ["Day", "Dark", "Sepia"], "the missing dark theme falls back, the broken one is skipped");
        assert_eq!(pack.palette(false).accent, Hsla::from(rgb(0xFF0000)));
        let sepia = &pack.themes()[2];
        assert_eq!(sepia.palette.accent, Hsla::from(rgb(0xFF0000)), "`base` names the pack's light theme");
        assert_eq!(pack.logo(Treatment::Transparent, false).map(|logo| logo.format), Some(ImageFormat::Png));
        assert_eq!(pack.logo(Treatment::Transparent, true).map(|logo| logo.format), Some(ImageFormat::Svg), "a missing logo falls back");
        assert_eq!(
            pack.logo(Treatment::Small, false).map(|logo| logo.format),
            Some(ImageFormat::Png),
            "a pack without a small mark uses its own logo"
        );
        assert_eq!(pack.families().mono, "Iosevka");
        assert_eq!(pack.families().sans, theme::SANS, "an unnamed family falls back");
        assert_eq!(pack.radii(), Radii { base: 6., lg: 2. }, "an absurd radius falls back");
        assert_eq!(pack.updates().mode, UpdateMode::Manual);
        assert_eq!(pack.updates().feed.as_deref(), Some("https://example.com/latest.json"));
        // The broken theme, the missing theme, the missing logo, the missing font and the font that is not one.
        assert_eq!(pack.servers().len(), 1, "a preset without a name is dropped");
        assert_eq!(pack.default_server().map(|server| server.url.as_str()), Some("sync.example.com"));
        assert_eq!(pack.hosted_server(), None);
        // ... and the nameless server preset.
        assert_eq!(pack.problems().len(), 6, "{:?}", pack.problems());
    }

    #[::core::prelude::v1::test]
    fn bundled_plugins_are_discovered_in_order() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("plugins");
        std::fs::create_dir_all(folder.join("dev")).unwrap();
        std::fs::write(folder.join("dev/plugin.toml"), "").unwrap();
        std::fs::write(folder.join("a.kastalia-plugin"), "").unwrap();
        std::fs::write(folder.join("readme.txt"), "").unwrap();
        assert_eq!(Pack::load(Some(root.path())).bundled(), [folder.join("a.kastalia-plugin"), folder.join("dev")]);
    }

    #[::core::prelude::v1::test]
    fn pack_paths_cannot_leave_the_pack() {
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("pack");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(outer.path().join("secret.svg"), "<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
        assert!(inside(&root, "../secret.svg").is_err());
        assert!(inside(&root, "logos/../../secret.svg").is_err());
        assert!(inside(&root, "/etc/passwd").is_err());
        assert!(inside(&root, "C:/secret.svg").is_err());
        assert!(inside(&root, "logos/mark.svg").is_ok());
        std::fs::write(root.join(MANIFEST), "[app.logos.transparent]\non_light = \"../secret.svg\"\n").unwrap();
        let pack = Pack::load(Some(&root));
        assert_eq!(
            pack.logo(Treatment::Transparent, false).map(|logo| logo.bytes().len()),
            Some(embedded("logos/detailed-free-light-plain.svg").unwrap().len())
        );
        assert_eq!(pack.problems().len(), 1, "{:?}", pack.problems());
    }

    #[::core::prelude::v1::test]
    fn a_broken_manifest_falls_back_to_the_compiled_in_one() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(MANIFEST), "colour = \"red\"\n").unwrap();
        let pack = Pack::load(Some(root.path()));
        assert_eq!(pack.name(), "Kastalia");
        assert!(pack.logo(Treatment::Small, true).is_some());
        assert!(!pack.problems().is_empty());
    }

    #[::core::prelude::v1::test]
    fn installers_put_the_pack_where_it_is_looked_for() {
        let bin = Path::new("/opt/app/bin");
        let found = candidates(bin);
        assert_eq!(found[0], bin.join("organization"));
        assert_eq!(found[1], bin.join("../Resources/organization"));
        assert_eq!(found[2], bin.join("../lib/kastalia/organization"));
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
