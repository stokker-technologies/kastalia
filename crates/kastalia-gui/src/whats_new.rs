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
// as `whats-new/`, next to the organization pack, so nothing of them lands in the person's data.
//
// On the first start after an update, the main window opens one page that holds every version since
// the one last seen, newest first under a heading each. Settings remember only the version last seen;
// a fresh install starts with the welcome guide instead and counts the current version as seen.
// Help > What's New opens the notes of the latest versions again.
//
// It is a built-in page (see `builtin`), shown in the main window's content area like All Pages.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::Path;

// Third Party Imports
use gpui_kit::*;
use kastalia_import::markdown::{self, Dialect};
use kastalia_import::outline::{Block, Outline, Page};
use semver::Version;

// Local Imports
use crate::app::Outliner;
use crate::builtin::Builtin;

/* === Constants === */

/// The page What's New shows.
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
        let releases = Builtin::WhatsNew.locate().map(|folder| read(&folder)).unwrap_or_default();
        let shown = since(releases, seen.as_ref(), &current);
        if shown.is_empty() {
            return;
        }
        cx.defer_in(window, move |this, window, cx| this.open_whats_new(shown, window, cx));
    }

    /// Help > What's New: the notes of the latest versions up to this one.
    pub(crate) fn show_whats_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(current) = Version::parse(CURRENT).ok() else { return };
        let releases = Builtin::WhatsNew.locate().map(|folder| read(&folder)).unwrap_or_default();
        let mut shown: Vec<Release> = releases.into_iter().filter(|release| release.version <= current).collect();
        shown.truncate(KEPT);
        if shown.is_empty() {
            self.notice = Some("This build has no What's New pages.".into());
            return cx.notify();
        }
        self.open_whats_new(shown, window, cx);
    }

    /// Shows `releases` on the What's New page in the main area, replacing the notes shown before.
    fn open_whats_new(&mut self, releases: Vec<Release>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_builtin(Builtin::WhatsNew, &compose(&releases), window, cx);
    }
}

/* === Public Functions === */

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

/// One outline with the What's New page: a heading per release, newest first, over its page's blocks,
/// with an empty block between two releases, which the page draws as a blank line.
pub fn compose(releases: &[Release]) -> Outline {
    let mut blocks = Vec::new();
    for release in releases {
        if !blocks.is_empty() {
            blocks.push(Block {
                source: format!("whats-new/{}/above", release.version),
                ..Block::default()
            });
        }
        blocks.push(Block {
            source: format!("whats-new/{}", release.version),
            content: format!("== {} {}", crate::pack::label(), release.version),
            children: release.page.blocks.iter().map(|block| resourced(block, &release.version)).collect(),
            ..Block::default()
        });
    }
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

/// `block` with its sources under its release, so two releases' pages never share a block id.
fn resourced(block: &Block, version: &Version) -> Block {
    Block {
        source: format!("whats-new/{version}/{}", block.source),
        children: block.children.iter().map(|child| resourced(child, version)).collect(),
        ..block.clone()
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    // Explicit Imports: GPUI's Glob Would Shadow the Built-In Test Attribute the Harness Expands To.
    use super::{Block, Builtin, CURRENT, KEPT, Page, Release, ShowWhatsNew, TITLE, Version, compose, read, since};
    use crate::app::Route;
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
        assert_eq!(headings, ["== Kastalia 0.1.9", "", "== Kastalia 0.1.8"], "a blank line parts two releases");
        assert_eq!(page.blocks[0].children[0].content, "In 0.1.9");
        assert_ne!(page.blocks[0].children[0].source, page.blocks[2].children[0].source, "each release's blocks are its own");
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
        let (workspace, page) = crate::builtin::build(&target.path().join("whats-new"), TITLE, &compose(&releases)).unwrap();
        let blocks = workspace.read(|graph| graph.node(page).map(|node| node.children.len()).unwrap_or_default());
        assert_eq!(blocks, releases.len() * 2 - 1, "a heading per release and a blank line between two");
    }

    #[gpui_kit::test]
    fn help_whats_new_opens_a_read_only_page_in_the_main_window_and_back_returns(cx: &mut gpui_kit::TestAppContext) {
        let (window, outliner) = crate::app::tests::open(cx);
        let before = cx.windows().len();
        let start = outliner.read_with(cx, |this, _| this.route);
        crate::app::tests::act(window, cx, |window, cx| window.dispatch_action(Box::new(ShowWhatsNew), cx));
        assert_eq!(cx.windows().len(), before, "What's New opens no window of its own");
        let reader = outliner.read_with(cx, |this, _| {
            assert_eq!(this.route, Route::Builtin(Builtin::WhatsNew), "the main area shows the page");
            this.builtin_reader(Builtin::WhatsNew).cloned().expect("the main window keeps the page's outliner")
        });
        let (page, first) = reader.read_with(cx, |this, _| {
            assert!(this.reader && this.read_only());
            let Route::Page(page) = this.route else { panic!("the outliner shows the page") };
            let first = this.workspace.read(|graph| graph.node(page).unwrap().children[0]);
            (page, first)
        });
        reader.read_with(cx, |this, _| {
            assert_eq!(this.workspace.index().find_page(TITLE), Some(page));
        });
        crate::app::tests::act(window, cx, |window, cx| reader.update(cx, |this, cx| this.edit(first, crate::app::Caret::End, window, cx)));
        reader.read_with(cx, |this, _| assert_eq!(this.editing, None, "the notes cannot be edited"));
        outliner.read_with(cx, |this, _| assert!(!this.reader));
        crate::app::tests::act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.go_back(window, cx)));
        outliner.read_with(cx, |this, _| assert_eq!(this.route, start, "Back returns to the view before What's New"));
        crate::app::tests::act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.go_forward(window, cx)));
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Builtin(Builtin::WhatsNew), "Forward shows the notes again"));
        // Opening Again Builds Afresh While the Page Shown Before Still Holds Its Graph Open.
        crate::app::tests::act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.navigate(Route::Journals, window, cx)));
        crate::app::tests::act(window, cx, |window, cx| window.dispatch_action(Box::new(ShowWhatsNew), cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Builtin(Builtin::WhatsNew), "What's New opens again"));
    }
}
