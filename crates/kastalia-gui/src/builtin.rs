/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Built-in pages: Kastalia pages that ship with the app instead of living in a graph, such as Welcome
// to Kastalia and What's New. Each is an outline folder in `assets/`, which installers put beside the
// app next to the organization pack, so nothing of them lands in the person's data.
//
// A built-in page opens in the main window's content area, like All Pages, so Back returns to where
// the person was. It is an outliner of its own, read-only, over a graph built afresh from its folder
// in the cache directory, so pictures load from files like in any graph.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};

// Third Party Imports
use gpui_kit::*;
use kastalia_import::outline::Outline;
use kastalia_runtime::Workspace;

// Local Imports
use crate::app::{Outliner, Route};
use crate::settings::Settings;
use crate::theme::{self, Named};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/// A page that ships with the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    /// Welcome to Kastalia: a tour of every kind of block.
    Welcome,
    /// The notes of the latest versions.
    WhatsNew,
}

/* === Traits === */

/* === Implementations === */

impl Builtin {
    /// The page's title, shown in the toolbar and as the page's own title.
    pub fn title(self) -> &'static str {
        match self {
            Self::Welcome => crate::welcome::TITLE,
            Self::WhatsNew => crate::whats_new::TITLE,
        }
    }

    /// The folder the installers put the page's notes in, beside the app.
    fn folder(self) -> &'static str {
        match self {
            Self::Welcome => "welcome",
            Self::WhatsNew => "whats-new",
        }
    }

    /// The environment variable that points the page at another folder, to preview one in progress.
    fn variable(self) -> &'static str {
        match self {
            Self::Welcome => "KASTALIA_WELCOME",
            Self::WhatsNew => "KASTALIA_WHATS_NEW",
        }
    }

    /// The installed folder: the page's variable, else the first of its folder beside the executable,
    /// in the bundle's `Resources` or in `lib/kastalia`, as the organization pack. Debug builds then try the
    /// repository's.
    pub fn locate(self) -> Option<PathBuf> {
        if let Some(path) = std::env::var_os(self.variable()) {
            return Some(PathBuf::from(path));
        }
        let exe = kastalia_cli::executable().ok()?;
        let candidates = exe.parent().map(|bin| candidates(bin, self.folder())).unwrap_or_default();
        let development = cfg!(debug_assertions).then(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets").join(self.folder()));
        candidates.into_iter().chain(development).find(|path| path.join("pages").is_dir())
    }
}

impl Outliner {
    /// The outliner of the built-in `page`, once it was opened.
    pub(crate) fn builtin_reader(&self, page: Builtin) -> Option<&Entity<Outliner>> {
        self.builtin.iter().find_map(|(open, reader)| (*open == page).then_some(reader))
    }

    /// Shows `outline`, which holds a page titled as `page`, in the main area, replacing what `page`
    /// showed before.
    pub(crate) fn open_builtin(&mut self, page: Builtin, outline: &Outline, window: &mut Window, cx: &mut Context<Self>) {
        // An Outliner Without a Config Directory, Such as a Test's, Leaves Nothing in the Cache.
        let cache = if self.config_dir.is_some() { crate::settings::cache_dir() } else { std::env::temp_dir().join("kastalia") };
        // Each Opening Builds Its Own Folder: Windows Cannot Delete the One the Page Shown Before Still Holds Open.
        static OPENED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let opening = OPENED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let folder = cache.join(page.folder()).join(format!("{}-{opening}", std::process::id()));
        let (workspace, node) = match build(&folder, page.title(), outline) {
            Ok(built) => built,
            Err(error) => {
                tracing::warn!(%error, page = page.title(), "cannot build the built-in page");
                self.status = Some(format!("{} could not be shown: {error}", page.title()).into());
                return cx.notify();
            }
        };
        let (settings, themes) = (self.settings.clone(), self.themes.clone());
        let reader = cx.new(|cx| Outliner::reader(workspace, node, settings, themes, window, cx));
        self.builtin.retain(|(open, _)| *open != page);
        self.builtin.push((page, reader));
        self.navigate(Route::Builtin(page), window, cx);
    }

    /// Hands the main outliner's theme and text size on to the built-in pages.
    pub(crate) fn hand_on_look(&self, cx: &mut Context<Self>) {
        let (choice, zoom, palette) = (self.settings.theme.clone(), self.settings.zoom, self.palette);
        for (_, reader) in &self.builtin {
            let (choice, themes) = (choice.clone(), self.themes.clone());
            reader.update(cx, |this, cx| {
                this.settings.theme = choice;
                this.settings.zoom = zoom;
                this.themes = themes;
                this.palette = palette;
                this.diagrams.set_palette(&palette);
                this.highlights.set_palette(&palette);
                cx.notify();
            });
        }
    }

    /// A built-in page: the page alone, scrolling, with full-screen diagrams and link cards.
    pub(crate) fn render_reader(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let body = match self.route {
            Route::Block(block) => self.render_zoom(block, cx).into_any_element(),
            Route::Page(page) => self.render_page(page, cx).into_any_element(),
            _ => div().into_any_element(),
        };
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .track_focus(&self.focus)
            .bg(palette.ground)
            .text_color(palette.ink)
            .font_family(theme::sans_family())
            .child(div().id("main").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.main_scroll).child(body))
            .children(self.render_diagram_board(cx))
            .children(self.render_image_board(cx))
            .children(self.render_link_preview(cx))
            .into_any_element()
    }

    /// A built-in page's outliner over `workspace`, showing `page`, in the main window's theme and text
    /// size from `settings` and `themes`; it never saves settings.
    pub(crate) fn reader(
        workspace: Workspace, page: kastalia_domain::NodeId, settings: Settings, themes: Vec<Named>, window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = workspace.read(|graph| graph.page_title(page));
        let mut this = Self::construct(workspace, title, None, Some(settings), window, cx);
        this.themes = themes;
        this.apply_theme(window, cx);
        this.route = Route::Page(page);
        this
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// Where installers put the folder named `name`, relative to the folder that holds the executable.
fn candidates(bin: &Path, name: &str) -> Vec<PathBuf> {
    vec![bin.join(name), bin.join("../Resources").join(name), bin.join("../lib/kastalia").join(name)]
}

/// A fresh graph in `folder` with `outline`, and its page titled `title`.
pub(crate) fn build(folder: &Path, title: &str, outline: &Outline) -> Result<(Workspace, kastalia_domain::NodeId), String> {
    // The Folder Is This Opening's Own. This Process's Earlier Openings Go When Nothing Holds Them
    // Open Any More, and Other Runs' Folders Once They Are a Day Old.
    let process = format!("{}-", std::process::id());
    if let Some(entries) = folder.parent().and_then(|parent| std::fs::read_dir(parent).ok()) {
        for entry in entries.flatten() {
            let stale = entry.metadata().and_then(|metadata| metadata.modified()).ok().and_then(|modified| modified.elapsed().ok());
            let earlier = entry.file_name().to_string_lossy().starts_with(&process);
            if entry.path() != folder && (earlier || stale.is_some_and(|age| age > std::time::Duration::from_secs(24 * 60 * 60))) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    if folder.exists() {
        std::fs::remove_dir_all(folder).map_err(|error| error.to_string())?;
    }
    std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    let mut workspace = Workspace::open(folder.join("graph.db")).map_err(|error| error.to_string())?;
    kastalia_import::apply(&mut workspace, "builtin", outline).map_err(|error| error.to_string())?;
    let page = workspace.index().find_page(title).ok_or_else(|| "the page was not written".to_owned())?;
    Ok((workspace, page))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::{Builtin, candidates};
    use std::path::Path;

    #[::core::prelude::v1::test]
    fn installers_put_the_pages_where_they_are_looked_for() {
        let bin = Path::new("/opt/app/bin");
        let found = candidates(bin, "whats-new");
        assert_eq!(found[0], bin.join("whats-new"));
        assert_eq!(found[1], bin.join("../Resources/whats-new"));
        assert_eq!(found[2], bin.join("../lib/kastalia/whats-new"));
    }

    #[::core::prelude::v1::test]
    fn debug_builds_find_the_repository_pages() {
        assert!(Builtin::Welcome.locate().is_some_and(|folder| folder.join("pages").is_dir()));
        assert!(Builtin::WhatsNew.locate().is_some_and(|folder| folder.join("pages").is_dir()));
    }
}
