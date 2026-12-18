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
mod app;
mod clipboard;
mod code;
mod components;
mod connect;
mod derived;
mod diagram;
mod dialog;
mod drawing;
mod error;
mod export;
mod fenced;
mod graphs;
mod keymap;
mod math;
mod menu;
mod pack;
mod page;
mod page_list;
mod page_menu;
mod panels;
mod peers;
mod registry;
mod server_settings;
mod service;
mod settings;
mod settings_dialog;
mod share;
mod sidebar;
mod slash;
mod syntax;
mod system;
mod tasks;
mod templates;
mod text;
mod theme;
mod updates;
mod views;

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

/// Frees the space of files deleted in an earlier session: with no undo history yet, nothing can
/// bring their blobs back.
pub(crate) fn collect(workspace: &Workspace) {
    match workspace.collect_blobs() {
        Ok(0) => {}
        Ok(removed) => tracing::info!(removed, "deleted blobs no file uses"),
        Err(error) => tracing::warn!(%error, "cannot collect unused blobs"),
    }
}

/// Files pages with namespaced titles from before namespaces under their parent pages.
pub(crate) fn arrange(workspace: &mut Workspace) {
    match workspace.arrange_namespaces() {
        Ok(0) => {}
        Ok(filed) => tracing::info!(filed, "filed namespaced pages under their parents"),
        Err(error) => tracing::warn!(%error, "cannot file namespaced pages under their parents"),
    }
}

fn open(path: PathBuf) -> Result<Workspace, Error> {
    if let Some(directory) = path.parent().filter(|directory| !directory.as_os_str().is_empty()) {
        std::fs::create_dir_all(directory).map_err(|source| Error::Directory { path: directory.to_owned(), source })?;
    }
    let mut workspace = Workspace::open(&path).map_err(|source| Error::Workspace { path: path.clone(), source })?;
    collect(&workspace);
    arrange(&mut workspace);
    tracing::info!(path = %path.display(), "opened graph");
    Ok(workspace)
}

fn main() -> ExitCode {
    // The App's Own Executable Is Its Diagram Worker, So D2 Ships Inside the One Binary.
    if std::env::args_os().nth(1).is_some_and(|argument| argument == kastalia_diagram::WORKER_FLAG) {
        return kastalia_diagram::serve();
    }
    // Before Logging, Which Would Create the New Data Folder and Hide the Old One.
    let migrated = settings::migrate_legacy();
    logging();
    for line in migrated {
        tracing::info!(%line, "moved from Syllogos");
    }
    let (path, graph_name) = database();
    let workspace = match open(path) {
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
        pack::install(cx);
        keymap::bind(Some(&settings::config_dir().join("keybindings")), cx);
        let bounds = Bounds::centered(None, size(px(1320.), px(860.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(pack::Pack::get(cx).name()),
                ..Default::default()
            }),
            app_id: Some(APP_ID.to_owned()),
            icon: window_icon(),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| Outliner::new(workspace, graph_name, Some(settings::config_dir()), window, cx))
        })
        .detach();
        cx.on_window_closed(|cx, _| cx.quit()).detach();
    });
    ExitCode::SUCCESS
}

/// The desktop entry's name on Linux, so Wayland compositors and X11 docks match the window to
/// `kastalia.desktop` and show its icon; it is also the X11 window class.
const APP_ID: &str = "kastalia";

/// The window icon X11 shows in title bars, docks and the window switcher. Wayland takes the icon
/// from the desktop entry, Windows from the executable (see `build.rs`) and macOS from the bundle.
fn window_icon() -> Option<std::sync::Arc<image::RgbaImage>> {
    if !cfg!(any(target_os = "linux", target_os = "freebsd")) {
        return None;
    }
    let png = include_bytes!("../../../assets/icons/128x128@2x.png");
    match image::load_from_memory_with_format(png, image::ImageFormat::Png) {
        Ok(icon) => Some(std::sync::Arc::new(icon.into_rgba8())),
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

/// The graph to open and its name: the first argument or `KASTALIA_DB`, opened without registering
/// it, else the registered graph last opened, the first registered one, or a new one.
fn database() -> (PathBuf, String) {
    if let Some(path) = std::env::args_os().nth(1).or_else(|| std::env::var_os("KASTALIA_DB")) {
        let path = PathBuf::from(path);
        let name = kastalia_registry::name_for(&path);
        return (path, name);
    }
    let config = settings::config_dir();
    let data = settings::data_dir();
    let mut registry = registry::prepare(&config, &data);
    let saved = Settings::load(&config.join("settings.toml"));
    let library = saved.library.clone().unwrap_or_else(|| data.join("graphs"));
    // No Graph Is Open Yet, So Loose Graphs Can Move Into Folders of Their Own.
    registry::migrate(&mut registry, &config, &data, &library, saved.graph.as_deref());
    let last = saved.graph;
    let chosen = registry
        .default
        .clone()
        .and_then(|name| registry.get(&name).cloned())
        .or_else(|| last.as_deref().and_then(|name| registry.get(name)).cloned())
        .or_else(|| registry.graphs.first().cloned());
    if let Some(graph) = chosen {
        return (graph.path, graph.name);
    }
    match registry.create_in("default", &library) {
        Ok(graph) => {
            let graph = graph.clone();
            registry.default = Some(graph.name.clone());
            registry::save(&registry, &config);
            (graph.path, graph.name)
        }
        Err(error) => {
            tracing::warn!(%error, "cannot register a first graph");
            (settings::data_dir().join("graph.db"), "graph".to_owned())
        }
    }
}

/* === Tests === */
