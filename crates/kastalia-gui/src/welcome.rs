/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Welcome to Kastalia: a tour of every kind of block, written as a Kastalia page in
// `assets/welcome`. It is a built-in page (see `builtin`): it ships with the app, opens read-only in
// the main window and is in none of the person's graphs. The first start opens it, and Help >
// Welcome to Kastalia opens it again whatever the settings say.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::Path;

// Third Party Imports
use gpui_kit::*;
use kastalia_import::markdown::{self, Dialect};
use kastalia_import::outline::Outline;

// Local Imports
use crate::app::Outliner;
use crate::builtin::Builtin;

/* === Constants === */

/// The tour's title, which is also its page's file name in `assets/welcome/pages`.
pub const TITLE: &str = concat!("Welcome to ", crate::product!());

/* === Macros === */

gpui_kit::actions!(kastalia, [ShowWelcome]);

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    /// On the first start, opens the tour behind the first screen, which asks where graphs should live,
    /// and remembers that both were shown.
    pub(crate) fn welcome_once(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.config_dir.is_none() || self.reader || self.settings.welcomed {
            return;
        }
        self.settings.welcomed = true;
        self.save_settings();
        cx.defer_in(window, |this, window, cx| {
            this.show_welcome(window, cx);
            if this.registry.servers.is_empty() {
                this.open_first_screen(window, cx);
            }
        });
    }

    /// Help > Welcome to Kastalia: opens the tour.
    pub(crate) fn show_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The Tour Never Changes While the App Runs, So Its Page Is Built Once.
        if self.builtin_reader(Builtin::Welcome).is_some() {
            return self.navigate(crate::app::Route::Builtin(Builtin::Welcome), window, cx);
        }
        match Builtin::Welcome.locate().map(|folder| read(&folder)) {
            Some(Ok(outline)) => self.open_builtin(Builtin::Welcome, &outline, window, cx),
            Some(Err(error)) => {
                self.status = Some(format!("{TITLE} could not be shown: {error}").into());
                cx.notify();
            }
            None => {
                self.notice = Some(concat!("This build has no ", "Welcome to ", crate::product!(), " page.").into());
                cx.notify();
            }
        }
    }
}

/* === Public Functions === */

/// The tour in `folder`: its page alone, renamed to [`TITLE`] in case the product is called otherwise.
pub fn read(folder: &Path) -> Result<Outline, String> {
    let mut outline = markdown::read_as(folder, Dialect::Kastalia).map_err(|error| error.to_string())?;
    let page = outline.pages.iter().position(|page| page.title.starts_with("Welcome to ")).ok_or("the folder has no welcome page")?;
    let mut page = outline.pages.swap_remove(page);
    page.title = TITLE.to_owned();
    outline.pages = vec![page];
    Ok(outline)
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    // Explicit Imports: GPUI's Glob Would Shadow the Built-In Test Attribute the Harness Expands To.
    use super::{Builtin, ShowWelcome, TITLE, read};
    use crate::app::Route;
    use gpui_kit::AppContext as _;
    use gpui_kit::component::WindowExt as _;
    use kastalia_import::outline::Block;
    use std::path::Path;

    fn shipped() -> kastalia_import::outline::Outline {
        read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/welcome")).unwrap()
    }

    #[::core::prelude::v1::test]
    fn the_tour_shows_every_kind_of_block() {
        let outline = shipped();
        let page = &outline.pages[0];
        assert_eq!(page.title, TITLE);
        fn all(blocks: &[Block]) -> Vec<&Block> {
            blocks.iter().flat_map(|block| std::iter::once(block).chain(all(&block.children))).collect()
        }
        let blocks = all(&page.blocks);
        let has = |needle: &str| blocks.iter().any(|block| block.content.contains(needle));
        for fence in ["```d2", "```drawing", "```query", "```rust"] {
            assert!(has(fence), "the tour has a {fence} block");
        }
        for markup in ["= ", "+ ", "$ ", "((", "{{embed", "#quote[", "#highlight["] {
            assert!(has(markup), "the tour shows {markup}");
        }
        let statuses: Vec<String> = blocks
            .iter()
            .flat_map(|block| &block.properties)
            .filter(|entry| entry.key == "status")
            .map(|entry| format!("{:?}", entry.value).to_lowercase())
            .collect();
        for status in ["todo", "doing", "done", "canceled"] {
            assert!(statuses.iter().any(|value| value.contains(status)), "the tour has a task that is {status}");
        }
        assert!(blocks.iter().map(|block| block.files.len()).sum::<usize>() >= 2, "a picture and a file card");
    }

    #[::core::prelude::v1::test]
    fn the_tour_builds_into_a_graph_of_its_own() {
        let target = tempfile::tempdir().unwrap();
        let (workspace, page) = crate::builtin::build(&target.path().join("welcome"), TITLE, &shipped()).unwrap();
        assert!(workspace.read(|graph| graph.node(page).unwrap().children.len()) >= 8);
    }

    #[gpui_kit::test]
    fn the_first_start_and_help_open_the_tour_without_writing_it_into_the_graph(cx: &mut gpui_kit::TestAppContext) {
        let (window, outliner) = crate::app::tests::open(cx);
        let config = tempfile::tempdir().unwrap();
        crate::app::tests::act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                this.config_dir = Some(config.path().to_owned());
                this.welcome_once(window, cx);
            })
        });
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| assert!(window.has_active_dialog(cx), "and asks where graphs should live"))
            .unwrap();
        crate::app::tests::act(window, cx, |window, cx| window.close_dialog(cx));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.route, Route::Builtin(Builtin::Welcome), "the first start opens the tour");
            assert!(this.settings.welcomed);
            assert_eq!(this.workspace.index().find_page(TITLE), None, "the tour is in no graph");
        });
        crate::app::tests::act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.navigate(Route::Journals, window, cx)));
        crate::app::tests::act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| this.welcome_once(window, cx));
        });
        cx.run_until_parked();
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Journals, "the first start opens it only once"));
        crate::app::tests::act(window, cx, |window, cx| window.dispatch_action(Box::new(ShowWelcome), cx));
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.route, Route::Builtin(Builtin::Welcome), "Help opens it whatever the settings say");
            assert!(this.builtin_reader(Builtin::Welcome).unwrap().read(cx).read_only());
        });
    }
}
