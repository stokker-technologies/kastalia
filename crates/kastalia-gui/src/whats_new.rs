/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// What's New: release notes written as Kastalia pages, with drawings, diagrams and pictures. They are
// an outline folder in `assets/whats-new`, one page per version, which installers put beside the app
// as `whats-new/`, next to the theme pack, so nothing of them lands in the person's data.
//
// On the first start after an update, a window opens with one page that holds every version since
// the one last seen, newest first under a heading each. Settings remember only the version last seen;
// a fresh install starts with the welcome guide instead and counts the current version as seen.
// Help > What's New opens the notes of the latest versions again.
//
// The window is an outliner of its own, read-only and without the sidebar, over a graph built afresh
// from the folder in the cache directory, so pictures load from files like in any graph.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};

// Third Party Imports
use gpui_kit::*;
use kastalia_import::markdown::{self, Dialect};
use kastalia_import::outline::{Block, Outline, Page};
use kastalia_runtime::Workspace;
use semver::Version;

// Local Imports
use crate::app::{Outliner, Route};
use crate::settings::Settings;
use crate::theme::{self, Named};

/* === Constants === */

/// The folder name of the installed notes, beside the app or in its resources.
const FOLDER: &str = "whats-new";

/// The page the window shows.
pub const TITLE: &str = "What's New";

/// How many versions Help > What's New shows, and the most the first start after an update does.
pub const KEPT: usize = 10;

/// The version of this build.
const CURRENT: &str = env!("CARGO_PKG_VERSION");

/* === Macros === */

gpui_kit::actions!(kastalia, [ShowWhatsNew]);

/* === Type Aliases === */

/* === Structs === */

/// The notes of one version: its page in the folder.
#[derive(Clone, Debug)]
pub struct Release {
    pub version: Version,
    pub page: Page,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    /// On the start after an update, opens the notes of every version since the one last seen.
    /// `first_launch` is a fresh install, which counts this version as seen without showing it.
    pub(crate) fn whats_new_once(&mut self, first_launch: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.config_dir.is_none() || self.reader {
            return;
        }
        let Some(current) = Version::parse(CURRENT).ok() else { return };
        let seen = self.settings.whats_new.as_deref().and_then(|seen| Version::parse(seen).ok());
        if seen.as_ref() == Some(&current) {
            return;
        }
        self.settings.whats_new = Some(current.to_string());
        self.save_settings();
        if first_launch {
            return;
        }
        let releases = locate().map(|folder| read(&folder)).unwrap_or_default();
        let shown = since(releases, seen.as_ref(), &current);
        if shown.is_empty() {
            return;
        }
        cx.defer_in(window, move |this, _, cx| this.open_whats_new(shown, cx));
    }

    /// Help > What's New: the notes of the latest versions up to this one.
    pub(crate) fn show_whats_new(&mut self, cx: &mut Context<Self>) {
        let Some(current) = Version::parse(CURRENT).ok() else { return };
        let releases = locate().map(|folder| read(&folder)).unwrap_or_default();
        let mut shown: Vec<Release> = releases.into_iter().filter(|release| release.version <= current).collect();
        shown.truncate(KEPT);
        if shown.is_empty() {
            self.notice = Some("This build has no What's New pages.".into());
            return cx.notify();
        }
        self.open_whats_new(shown, cx);
    }

    /// Opens `releases` in the What's New window, replacing the one already open.
    fn open_whats_new(&mut self, releases: Vec<Release>, cx: &mut Context<Self>) {
        self.close_whats_new(cx);
        // An Outliner Without a Config Directory, Such as a Test's, Leaves Nothing in the Cache.
        let cache = if self.config_dir.is_some() { crate::settings::cache_dir() } else { std::env::temp_dir().join("kastalia") };
        let folder = cache.join(FOLDER).join(std::process::id().to_string());
        let built = build(&folder, &releases);
        let (workspace, page) = match built {
            Ok(built) => built,
            Err(error) => {
                tracing::warn!(%error, "cannot build the What's New page");
                self.status = Some(format!("What's New could not be shown: {error}").into());
                return cx.notify();
            }
        };
        let (settings, themes) = (self.settings.clone(), self.themes.clone());
        let options = crate::window_options(size(px(860.), px(820.)), concat!("What's New in ", crate::product!()), cx);
        let opened = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| Outliner::reader(workspace, page, settings, themes, window, cx))
        });
        cx.spawn(async move |this, cx| {
            let Ok((handle, reader)) = opened.await else { return };
            let _ = this.update(cx, |this, _| this.whats_new_window = Some((handle, reader.downgrade())));
        })
        .detach();
    }

    /// Closes the What's New window, as the main window closes.
    pub(crate) fn close_whats_new(&mut self, cx: &mut App) {
        if let Some((open, _)) = self.whats_new_window.take() {
            let _ = open.update(cx, |_, window, _| window.remove_window());
        }
    }

    /// The reader window: the page alone, scrolling, with full-screen diagrams and link cards.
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
            .font_family(theme::SANS)
            .child(div().id("main").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.main_scroll).child(body))
            .children(self.render_diagram_board(cx))
            .children(self.render_link_preview(cx))
            .into_any_element()
    }
}

impl Outliner {
    /// The What's New window's outliner over `workspace`, showing `page`, in the main window's theme and
    /// text size from `settings` and `themes`; it never saves settings.
    pub(crate) fn reader(
        workspace: Workspace, page: kastalia_domain::NodeId, settings: Settings, themes: Vec<Named>, window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::construct(workspace, TITLE.to_owned(), None, Some(settings), window, cx);
        this.themes = themes;
        this.apply_theme(window, cx);
        this.route = Route::Page(page);
        window.focus(&this.focus, cx);
        this
    }
}

/* === Public Functions === */

/// The installed notes' folder: `KASTALIA_WHATS_NEW`, else the first of `whats-new` beside the
/// executable, in the bundle's `Resources` or in `lib/kastalia`, as the theme pack. Debug builds then
/// try the repository's.
pub fn locate() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("KASTALIA_WHATS_NEW") {
        return Some(PathBuf::from(path));
    }
    let exe = std::env::current_exe().ok()?;
    let candidates = exe.parent().map(candidates).unwrap_or_default();
    let development = cfg!(debug_assertions).then(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/whats-new"));
    candidates.into_iter().chain(development).find(|path| path.join("pages").is_dir())
}

/// The notes in `folder`, newest first: every page titled by a version, such as `0.1.8`.
pub fn read(folder: &Path) -> Vec<Release> {
    let outline = match markdown::read_as(folder, Dialect::Kastalia) {
        Ok(outline) => outline,
        Err(error) => {
            tracing::warn!(%error, folder = %folder.display(), "cannot read the What's New pages");
            return Vec::new();
        }
    };
    let mut releases: Vec<Release> = outline
        .pages
        .into_iter()
        .filter_map(|page| {
            Some(Release {
                version: Version::parse(page.title.trim()).ok()?,
                page,
            })
        })
        .collect();
    releases.sort_by(|left, right| right.version.cmp(&left.version));
    releases
}

/// The releases to show after updating to `current` from `seen`: those newer than `seen` and no newer
/// than `current`, newest first and at most [`KEPT`]. With no version seen, from a build before What's
/// New, only the latest notes up to `current`.
pub fn since(releases: Vec<Release>, seen: Option<&Version>, current: &Version) -> Vec<Release> {
    let mut shown: Vec<Release> =
        releases.into_iter().filter(|release| &release.version <= current && seen.is_none_or(|seen| &release.version > seen)).collect();
    shown.truncate(if seen.is_some() { KEPT } else { 1 });
    shown
}

/// One outline with the What's New page: a heading per release, newest first, over its page's blocks.
pub fn compose(releases: &[Release]) -> Outline {
    let blocks = releases
        .iter()
        .map(|release| Block {
            source: format!("whats-new/{}", release.version),
            content: format!("== {} {}", crate::product!(), release.version),
            children: release.page.blocks.iter().map(|block| resourced(block, &release.version)).collect(),
            ..Block::default()
        })
        .collect();
    Outline {
        pages: vec![Page {
            source: "whats-new".to_owned(),
            title: TITLE.to_owned(),
            blocks,
            ..Page::default()
        }],
        ..Outline::default()
    }
}

/* === Private Functions === */

/// Where installers put the notes, relative to the folder that holds the executable.
fn candidates(bin: &Path) -> Vec<PathBuf> {
    vec![bin.join(FOLDER), bin.join("../Resources").join(FOLDER), bin.join("../lib/kastalia").join(FOLDER)]
}

/// `block` with its sources under its release, so two releases' pages never share a block id.
fn resourced(block: &Block, version: &Version) -> Block {
    Block {
        source: format!("whats-new/{version}/{}", block.source),
        children: block.children.iter().map(|child| resourced(child, version)).collect(),
        ..block.clone()
    }
}

/// A fresh graph in `folder` with the What's New page of `releases`, and the page.
fn build(folder: &Path, releases: &[Release]) -> Result<(Workspace, kastalia_domain::NodeId), String> {
    // The Folder Is This Process's Own; What an Earlier Run Left There Goes First, and Other Runs'
    // Folders Once They Are a Day Old, Since No Window Has Them Open Any More.
    if let Some(entries) = folder.parent().and_then(|parent| std::fs::read_dir(parent).ok()) {
        for entry in entries.flatten() {
            let stale = entry.metadata().and_then(|metadata| metadata.modified()).ok().and_then(|modified| modified.elapsed().ok());
            if entry.path() != folder && stale.is_some_and(|age| age > std::time::Duration::from_secs(24 * 60 * 60)) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    if folder.exists() {
        std::fs::remove_dir_all(folder).map_err(|error| error.to_string())?;
    }
    std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    let mut workspace = Workspace::open(folder.join("graph.db")).map_err(|error| error.to_string())?;
    kastalia_import::apply(&mut workspace, "whats-new", &compose(releases)).map_err(|error| error.to_string())?;
    let page = workspace.index().find_page(TITLE).ok_or_else(|| "the page was not written".to_owned())?;
    Ok((workspace, page))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    // Explicit Imports: GPUI's Glob Would Shadow the Built-In Test Attribute the Harness Expands To.
    use super::{Block, CURRENT, KEPT, Page, Release, Route, ShowWhatsNew, TITLE, Version, build, candidates, compose, read, since};
    use std::path::Path;

    fn release(version: &str) -> Release {
        Release {
            version: Version::parse(version).unwrap(),
            page: Page {
                source: format!("pages/{version}.md"),
                title: version.to_owned(),
                blocks: vec![Block {
                    source: "0".into(),
                    content: format!("In {version}"),
                    children: vec![Block {
                        source: "0.0".into(),
                        content: "Detail".into(),
                        ..Block::default()
                    }],
                    ..Block::default()
                }],
                ..Page::default()
            },
        }
    }

    fn versions(releases: &[Release]) -> Vec<String> {
        releases.iter().map(|release| release.version.to_string()).collect()
    }

    fn all() -> Vec<Release> {
        ["0.1.9", "0.1.8", "0.1.7", "0.1.6"].into_iter().map(release).collect()
    }

    #[::core::prelude::v1::test]
    fn an_update_shows_every_version_since_the_one_seen_newest_first() {
        let shown = since(all(), Some(&Version::new(0, 1, 6)), &Version::new(0, 1, 8));
        assert_eq!(versions(&shown), ["0.1.8", "0.1.7"], "newer than seen, none newer than this build");
    }

    #[::core::prelude::v1::test]
    fn a_build_from_before_whats_new_shows_only_the_latest_notes() {
        let shown = since(all(), None, &Version::new(0, 1, 9));
        assert_eq!(versions(&shown), ["0.1.9"]);
        let shown = since(all(), None, &Version::new(0, 1, 10));
        assert_eq!(versions(&shown), ["0.1.9"], "a release without notes falls back to the latest");
    }

    #[::core::prelude::v1::test]
    fn at_most_ten_versions_are_shown() {
        let many: Vec<Release> = (0..15).rev().map(|patch| release(&format!("1.0.{patch}"))).collect();
        let shown = since(many, Some(&Version::new(0, 9, 0)), &Version::new(1, 0, 14));
        assert_eq!(shown.len(), KEPT);
        assert_eq!(shown[0].version, Version::new(1, 0, 14));
    }

    #[::core::prelude::v1::test]
    fn one_page_holds_a_heading_per_release_over_its_blocks() {
        let shown = since(all(), Some(&Version::new(0, 1, 7)), &Version::new(0, 1, 9));
        let outline = compose(&shown);
        assert_eq!(outline.pages.len(), 1);
        let page = &outline.pages[0];
        assert_eq!(page.title, TITLE);
        let headings: Vec<&str> = page.blocks.iter().map(|block| block.content.as_str()).collect();
        assert_eq!(headings, ["== Kastalia 0.1.9", "== Kastalia 0.1.8"]);
        assert_eq!(page.blocks[0].children[0].content, "In 0.1.9");
        assert_ne!(page.blocks[0].children[0].source, page.blocks[1].children[0].source, "each release's blocks are its own");
    }

    #[::core::prelude::v1::test]
    fn the_shipped_notes_read_and_cover_this_version_or_an_earlier_one() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/whats-new");
        let releases = read(&folder);
        assert!(releases.len() >= 2, "the folder holds the notes of earlier releases");
        assert!(releases.iter().all(|release| !release.page.blocks.is_empty()), "no version's page is empty");
        let current = Version::parse(CURRENT).unwrap();
        assert!(!since(releases.clone(), None, &current).is_empty());
        // Every Picture a Page Shows Is in the Folder, So Installers Carry It.
        fn files(block: &Block) -> usize {
            block.files.len() + block.children.iter().map(files).sum::<usize>()
        }
        let pictures: usize = releases.iter().flat_map(|release| &release.page.blocks).map(files).sum();
        assert!(pictures >= 1, "the notes show pictures");
    }

    #[::core::prelude::v1::test]
    fn the_page_builds_into_a_graph_with_its_pictures() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/whats-new");
        let releases = read(&folder);
        let target = tempfile::tempdir().unwrap();
        let (workspace, page) = build(&target.path().join("whats-new"), &releases).unwrap();
        let headings = workspace.read(|graph| graph.node(page).map(|node| node.children.len()).unwrap_or_default());
        assert_eq!(headings, releases.len());
    }

    #[gpui_kit::test]
    fn help_whats_new_opens_a_read_only_window_with_the_notes(cx: &mut gpui_kit::TestAppContext) {
        let (window, outliner) = crate::app::tests::open(cx);
        let before = cx.windows().len();
        crate::app::tests::act(window, cx, |window, cx| window.dispatch_action(Box::new(ShowWhatsNew), cx));
        assert_eq!(cx.windows().len(), before + 1, "Help > What's New opens a window of its own");
        let (handle, reader) =
            outliner.read_with(cx, |this, _| this.whats_new_window.clone()).expect("the main window keeps the What's New window");
        let reader = reader.upgrade().unwrap();
        let (page, first) = reader.read_with(cx, |this, _| {
            assert!(this.reader && this.read_only());
            let Route::Page(page) = this.route else { panic!("the window shows the page") };
            let first = this.workspace.read(|graph| graph.node(page).unwrap().children[0]);
            (page, first)
        });
        reader.read_with(cx, |this, _| {
            assert_eq!(this.workspace.index().find_page(TITLE), Some(page));
        });
        gpui_kit::AppContext::update_window(cx, handle, |_, window, cx| {
            reader.update(cx, |this, cx| this.edit(first, crate::app::Caret::End, window, cx))
        })
        .unwrap();
        reader.read_with(cx, |this, _| assert_eq!(this.editing, None, "the notes cannot be edited"));
        outliner.read_with(cx, |this, _| assert!(!this.reader));
    }

    #[::core::prelude::v1::test]
    fn installers_put_the_notes_where_they_are_looked_for() {
        let bin = Path::new("/opt/app/bin");
        let found = candidates(bin);
        assert_eq!(found[0], bin.join("whats-new"));
        assert_eq!(found[1], bin.join("../Resources/whats-new"));
        assert_eq!(found[2], bin.join("../lib/kastalia/whats-new"));
    }
}
