/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Syllogos desktop outliner.

/* === Modules === */

mod error;
mod outliner;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;
use std::process::ExitCode;

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::error::Error;
use crate::outliner::Outliner;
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
    tracing_subscriber::fmt().with_writer(std::io::stderr).init();
    let workspace = match open(database()) {
        Ok(workspace) => workspace,
        Err(error) => {
            eprintln!("syllogos: {error}");
            return ExitCode::FAILURE;
        }
    };

    gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        outliner::bind(cx);
        let bounds = Bounds::centered(None, size(px(1100.), px(760.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Syllogos".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, move |window, cx| cx.new(|cx| Outliner::new(workspace, window, cx))).detach();
        cx.on_window_closed(|cx, _| cx.quit()).detach();
    });
    ExitCode::SUCCESS
}

/// The graph database: the first argument, `SYLLOGOS_DB`, or `graph.db` in the platform data directory.
fn database() -> PathBuf {
    if let Some(path) = std::env::args_os().nth(1).or_else(|| std::env::var_os("SYLLOGOS_DB")) {
        return PathBuf::from(path);
    }
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_DATA_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Syllogos").join("graph.db")
}

/* === Tests === */
