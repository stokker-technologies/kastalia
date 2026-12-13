/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Syllogos desktop outliner.

// A Windows GUI app, so no console window opens beside it; logs go to a file instead.
#![windows_subsystem = "windows"]

/* === Modules === */

mod app;
mod components;
mod derived;
mod error;
mod menu;
mod page;
mod settings;
mod sidebar;
mod system;
mod text;
mod theme;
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
use syllogos_runtime::Workspace;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn open(path: PathBuf) -> Result<Workspace, Error> {
    if let Some(directory) = path.parent().filter(|directory| !directory.as_os_str().is_empty()) {
        std::fs::create_dir_all(directory).map_err(|source| Error::Directory { path: directory.to_owned(), source })?;
    }
    let workspace = Workspace::open(&path).map_err(|source| Error::Workspace { path: path.clone(), source })?;
    tracing::info!(path = %path.display(), "opened graph");
    Ok(workspace)
}

fn main() -> ExitCode {
    logging();
    let path = database();
    let graph_name = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or("graph").to_owned();
    let workspace = match open(path) {
        Ok(workspace) => workspace,
        Err(error) => {
            tracing::error!(%error, "cannot open the graph");
            eprintln!("syllogos: {error}");
            return ExitCode::FAILURE;
        }
    };

    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        theme::load_fonts(cx);
        app::bind(cx);
        menu::bind(cx);
        let bounds = Bounds::centered(None, size(px(1320.), px(860.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Syllogos".into()),
                ..Default::default()
            }),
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

/// Logs to `syllogos.log` in the data directory, since the app has no console window, or to standard
/// error when the file cannot be created, and sends panics to the log too.
fn logging() {
    let directory = settings::data_dir();
    let file = std::fs::create_dir_all(&directory).and_then(|()| std::fs::File::create(directory.join("syllogos.log")));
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

/// The graph database: the first argument, `SYLLOGOS_DB`, the graph last opened, or `graph.db`, in the
/// platform data directory.
fn database() -> PathBuf {
    if let Some(path) = std::env::args_os().nth(1).or_else(|| std::env::var_os("SYLLOGOS_DB")) {
        return PathBuf::from(path);
    }
    let last = Settings::load(&settings::config_dir().join("settings.toml")).graph.unwrap_or_else(|| "graph".to_owned());
    settings::data_dir().join(format!("{last}.db"))
}

/* === Tests === */
