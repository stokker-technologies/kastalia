/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Kastalia desktop outliner.

// A Windows GUI app, so no console window opens beside it; logs go to a file instead.
#![windows_subsystem = "windows"]

/* === Product === */

/// The product's name as people see it, in one place while it may still change. A macro, so
/// constant strings can `concat!` it. Folder names on disk do not follow it.
macro_rules! product {
    () => {
        "Kastalia"
    };
}
pub(crate) use product;

/* === Modules === */

mod add_graph;
mod agents;
mod annotate;
mod app;
mod backups;
mod blockref;
mod board;
mod builtin;
mod callouts;
mod calls;
mod clipboard;
mod code;
mod complete;
mod components;
mod connect;
mod d2_bar;
mod derived;
mod diagram;
mod dialog;
mod document;
mod dragdrop;
mod drawing;
mod epub_view;
mod error;
mod export;
mod fenced;
mod figure;
mod files;
mod find;
mod format;
mod graph_layout;
mod graph_view;
mod graphs;
mod image_board;
mod keymap;
mod layouts;
mod lock;
mod math;
#[cfg_attr(not(feature = "media"), path = "media_disabled.rs")]
mod media;
mod menu;
mod outline_options;
mod pack;
mod page;
mod page_list;
mod page_menu;
mod page_settings;
mod palette;
mod panels;
mod pdf_view;
mod peers;
mod plugins;
mod policy;
mod preview;
mod problem;
mod publish;
mod query;
mod registry;
mod reminders;
mod rename;
mod restructure;
mod search;
mod security;
mod selection;
mod server_settings;
mod service;
mod settings;
mod settings_dialog;
mod share;
mod shortcuts;
mod sidebar;
mod slash;
mod snippet;
mod sources;
mod spelling;
mod sync_status;
mod syntax;
mod system;
mod tasks;
mod templates;
mod text;
mod theme;
mod typst_folder;
mod unused;
mod updates;
mod views;
mod vim;
mod voice;
mod welcome;
mod whats_new;
mod zoom;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;
use std::process::ExitCode;

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::error::Error;
use crate::settings::Settings;
use kastalia_runtime::Workspace;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/// Collect unused blobs after matching the registered links.
fn collect(workspace: &Workspace) {
    match workspace.collect_blobs() {
        Ok(0) => {}
        Ok(removed) => tracing::info!(removed, "moved unused blobs to trash"),
        Err(error) => tracing::warn!(%error, "cannot collect unused blobs"),
    }
}

/// Files pages with namespaced titles from before namespaces under their parent pages.
fn arrange(workspace: &mut Workspace) {
    match workspace.arrange_namespaces() {
        Ok(0) => {}
        Ok(filed) => tracing::info!(filed, "filed namespaced pages under their parents"),
        Err(error) => tracing::warn!(%error, "cannot file namespaced pages under their parents"),
    }
}

pub(crate) fn open(path: PathBuf, remotes: Option<&[kastalia_registry::Remote]>) -> Result<Workspace, Error> {
    if let Some(directory) = path.parent().filter(|directory| !directory.as_os_str().is_empty()) {
        std::fs::create_dir_all(directory).map_err(|source| Error::Directory { path: directory.to_owned(), source })?;
    }
    // Explicit database paths and outline imports can also name a registered graph.
    let registry = remotes.is_none().then(|| registry::load(&settings::config_dir()));
    let remotes = remotes.or_else(|| registry.as_ref()?.find_path(&path).map(|graph| graph.remotes.as_slice()));
    // The Person's Own Sources Count Before the First Pass, So No New Block Label Takes Their Keys.
    let user = kastalia_typst::user_folder(&settings::config_dir().join("settings.toml"));
    let links =
        remotes.map(|remotes| remotes.iter().filter(|r| r.is_server()).map(|r| (r.url.as_str(), r.account.as_str())).collect::<Vec<_>>());
    let mut workspace =
        Workspace::open_with_project(&path, links.as_deref(), &user).map_err(|source| Error::Workspace { path: path.clone(), source })?;
    collect(&workspace);
    arrange(&mut workspace);
    tracing::info!(path = %path.display(), "opened graph");
    Ok(workspace)
}

/// The system allocator, counting what a Typst worker holds so a snippet cannot exhaust memory.
#[global_allocator]
static ALLOCATOR: kastalia_math::snippet::Limited = kastalia_math::snippet::Limited;

fn main() -> ExitCode {
    // The App's Own Executable Is Its Diagram and Typst Worker, So D2 and Typst Ship Inside the One Binary.
    if std::env::args_os().nth(1).is_some_and(|argument| argument == kastalia_diagram::WORKER_FLAG) {
        return kastalia_diagram::serve();
    }
    if std::env::args_os().nth(1).is_some_and(|argument| argument == kastalia_math::snippet::WORKER_FLAG) {
        return kastalia_math::snippet::serve();
    }
    #[cfg(feature = "translate-local")]
    if std::env::args_os().nth(1).is_some_and(|argument| argument == kastalia_voice::marian::WORKER_FLAG) {
        return kastalia_voice::marian::serve();
    }
    #[cfg(feature = "whisper")]
    if std::env::args_os().nth(1).is_some_and(|argument| argument == kastalia_voice::whisper::WORKER_FLAG) {
        return kastalia_voice::whisper::serve();
    }
    if let Some(code) = kastalia_export::worker::dispatch() {
        return code;
    }
    let target = match kastalia_cli::dispatch() {
        Ok(target) => target,
        Err(code) => return code,
    };
    logging();
    // An Update Staged Before an Unclean Exit Goes In First; the New Version Then Starts Instead.
    if updates::install_pending() {
        return ExitCode::SUCCESS;
    }
    let (path, graph_name, remotes) = database(target);
    let workspace = match open(path, remotes.as_deref()) {
        Ok(workspace) => workspace,
        Err(error) => {
            tracing::error!(%error, "cannot open the graph");
            eprintln!("kastalia: {error}");
            return ExitCode::FAILURE;
        }
    };

    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        theme::load_fonts(cx);
        policy::install(cx);
        pack::install(cx);
        keymap::bind(Some(&settings::config_dir().join("keybindings")), cx);
        let options = window_options(size(px(1320.), px(860.)), pack::Pack::get(cx).title(), cx);
        gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| Outliner::new(workspace, graph_name, Some(settings::config_dir()), window, cx))
        })
        .detach();
        // The Main Window Closes the What's New One With It, So the App Quits Once None Is Left.
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
    });
    ExitCode::SUCCESS
}

/// A maximized window titled `title`, with the app's id and icon; un-maximizing restores it to
/// `size`, centred in the primary display's work area and shrunk to fit it.
pub(crate) fn window_options(size: Size<Pixels>, title: impl Into<SharedString>, cx: &App) -> WindowOptions {
    let bounds = match cx.primary_display() {
        Some(display) => restore_bounds(size, display.visible_bounds()),
        None => Bounds::centered(None, size, cx),
    };
    WindowOptions {
        window_bounds: Some(WindowBounds::Maximized(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            ..Default::default()
        }),
        app_id: Some(APP_ID.to_owned()),
        icon: window_icon(cx),
        ..Default::default()
    }
}

/// Room left around the content for the title bar and borders the platform adds outside the
/// bounds a window is given, so the restored frame stays inside the work area.
const FRAME_ALLOWANCE: Size<Pixels> = Size { width: px(32.), height: px(64.) };

/// Content bounds of `size`, shrunk so the window and its frame fit `work_area`, and centred in it.
fn restore_bounds(size: Size<Pixels>, work_area: Bounds<Pixels>) -> Bounds<Pixels> {
    let room = Size {
        width: (work_area.size.width - FRAME_ALLOWANCE.width).max(px(320.)),
        height: (work_area.size.height - FRAME_ALLOWANCE.height).max(px(240.)),
    };
    Bounds::centered_at(work_area.center(), size.min(&room))
}

/// The desktop entry's name on Linux, so Wayland compositors and X11 docks match the window to
/// `kastalia.desktop` and show its icon; it is also the X11 window class.
const APP_ID: &str = "kastalia";

/// The window icon X11 shows in title bars, docks and the window switcher: the organization pack's
/// app icon, else the compiled-in one. Wayland takes the icon from the desktop entry, Windows from
/// the executable (see `build.rs`) and macOS from the bundle.
fn window_icon(cx: &App) -> Option<std::sync::Arc<image::RgbaImage>> {
    if !cfg!(any(target_os = "linux", target_os = "freebsd")) {
        return None;
    }
    let pack = pack::Pack::get(cx);
    let png = pack.icon().unwrap_or(include_bytes!("../../../assets/icons/128x128@2x.png"));
    match image::load_from_memory_with_format(png, image::ImageFormat::Png) {
        Ok(icon) => Some(std::sync::Arc::new(icon.resize(256, 256, image::imageops::FilterType::Lanczos3).into_rgba8())),
        Err(error) => {
            tracing::warn!(%error, "cannot decode the window icon");
            None
        }
    }
}

/// Logs to `kastalia.log` in the data directory, since the app has no console window, or to standard
/// error when the file cannot be created, and sends panics to the log too.
fn logging() {
    let directory = settings::data_dir();
    let file = std::fs::create_dir_all(&directory).and_then(|()| std::fs::File::create(directory.join("kastalia.log")));
    match file {
        Ok(file) => tracing_subscriber::fmt().with_ansi(false).with_writer(std::sync::Mutex::new(file)).init(),
        Err(_) => tracing_subscriber::fmt().with_writer(std::io::stderr).init(),
    }
    // With no console, a panic message would vanish; log it before the default hook runs.
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!(%info, "panic");
        default(info);
    }));
}

/// The graph to open and its name: `target`, the one named on the command line, or `KASTALIA_DB`, neither
/// of which is registered by opening it, else the one [`reopened`] picks, or a new one.
fn database(target: Option<kastalia_cli::Target>) -> (PathBuf, String, Option<Vec<kastalia_registry::Remote>>) {
    if let Some(target) = target {
        return (target.path, target.name, target.registered.map(|graph| graph.remotes));
    }
    if let Some(path) = std::env::var_os("KASTALIA_DB") {
        let path = PathBuf::from(path);
        let name = kastalia_registry::name_for(&path);
        return (path, name, None);
    }
    let config = settings::config_dir();
    let data = settings::data_dir();
    let mut registry = registry::load(&config);
    let saved = Settings::load(&config.join("settings.toml"));
    let library = saved.library.clone().unwrap_or_else(|| data.join("graphs"));
    if let Some(graph) = reopened(&registry, saved.graph.as_deref()).cloned() {
        return (graph.path, graph.name, Some(graph.remotes));
    }
    // A Lost Registry Leaves the Graph in Its Folder, Where It Is Taken Up Again.
    let existing = library.join("default").join("graph.db");
    let first = match existing.is_file() {
        true => registry.add("default", &existing),
        false => registry.free_name_in("default", &library).and_then(|name| registry.create_in(&name, &library)),
    };
    match first {
        Ok(graph) => {
            let graph = graph.clone();
            registry.default = Some(graph.name.clone());
            let _ = registry::save(&registry, &config);
            (graph.path, graph.name, Some(graph.remotes))
        }
        Err(error) => {
            tracing::warn!(%error, "cannot register a first graph");
            (settings::data_dir().join("graph.db"), "graph".to_owned(), None)
        }
    }
}

/// The registered graph to open on start: `last`, the one last opened, else the default graph, else the
/// first. One whose database is gone gives way to one that is there, rather than opening empty.
fn reopened<'a>(registry: &'a kastalia_registry::Registry, last: Option<&str>) -> Option<&'a kastalia_registry::Graph> {
    let named = [last, registry.default.as_deref()].into_iter().flatten().filter_map(|name| registry.get(name));
    let mut choices = named.chain(&registry.graphs);
    choices.clone().find(|graph| graph.path.is_file()).or_else(|| choices.next())
}

/* === Tests === */

#[cfg(test)]
mod start_tests {
    use super::reopened;
    use kastalia_registry::Registry;

    #[test]
    fn start_reopens_the_last_graph_before_the_default_one() {
        let folder = tempfile::tempdir().unwrap();
        let mut registry = Registry::default();
        assert!(reopened(&registry, Some("Work")).is_none());
        for name in ["Showcase", "Home", "Work"] {
            let path = registry.create_in(name, folder.path()).unwrap().path.clone();
            std::fs::write(path, "").unwrap();
        }
        let name = |registry: &Registry, last| reopened(registry, last).unwrap().name.clone();
        assert_eq!(name(&registry, None), "Showcase", "a new profile opens its first graph");
        registry.set_default("Home").unwrap();
        assert_eq!(name(&registry, Some("work")), "Work");
        assert_eq!(name(&registry, None), "Home");
        assert_eq!(name(&registry, Some("Removed")), "Home");
        std::fs::remove_file(&registry.get("Work").unwrap().path).unwrap();
        assert_eq!(name(&registry, Some("Work")), "Home", "a graph whose database is gone is not opened empty");
        std::fs::remove_file(&registry.get("Showcase").unwrap().path).unwrap();
        registry.default = None;
        assert_eq!(name(&registry, Some("Work")), "Home", "nor is the first one listed");
        std::fs::remove_file(&registry.get("Home").unwrap().path).unwrap();
        assert_eq!(name(&registry, Some("Work")), "Work", "with every database gone, the last one is still chosen");
    }
}

#[cfg(test)]
mod window_tests {
    use super::restore_bounds;
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn restored_window_and_frame_fit_a_short_work_area() {
        let work_area = Bounds::new(point(px(0.), px(0.)), size(px(1536.), px(816.)));
        let bounds = restore_bounds(size(px(1320.), px(860.)), work_area);
        assert_eq!(bounds.size, size(px(1320.), px(752.)));
        assert_eq!(bounds.origin, point(px(108.), px(32.)));
    }

    #[test]
    fn restored_window_keeps_its_size_on_a_large_work_area() {
        let work_area = Bounds::new(point(px(1920.), px(0.)), size(px(2560.), px(1400.)));
        let bounds = restore_bounds(size(px(1320.), px(860.)), work_area);
        assert_eq!(bounds.size, size(px(1320.), px(860.)));
        assert_eq!(bounds.center(), work_area.center());
    }
}

#[cfg(test)]
mod asset_tests {
    use gpui_kit::{AssetSource, assets::AllAssets};
    use std::borrow::Cow;

    /// Icons read from the build machine's cargo registry come back owned, and are missing on every other machine.
    #[test]
    fn icons_are_embedded_in_debug_builds() {
        let icon = AllAssets.load("icons/search.svg").unwrap();
        assert!(matches!(icon, Some(Cow::Borrowed(_))));
    }
}
