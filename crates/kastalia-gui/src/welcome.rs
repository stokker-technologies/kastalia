/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The welcome guide: on the first launch, when the graph has no pages of its own yet, the app writes
// a short "Welcome to Kastalia" page that shows the basics by example and opens it. Help > Welcome
// Guide opens it again, writing it anew when it was deleted. It is an ordinary page, made through one
// paste edit, so it can be edited, undone or deleted like any other.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, Route};
use kastalia_domain::NodeId;
use kastalia_domain::outline;

/* === Constants === */

/// The guide page's title.
pub const TITLE: &str = concat!("Welcome to ", crate::product!());

/// The guide, as an outline: one block per line, nested by indentation.
const GUIDE: &str = "\
- Kastalia is an outliner: every line is a block, and blocks nest. Press *Enter* for a new block, *Tab* and *Shift+Tab* to indent and outdent.
- Link pages with [[Double Brackets]] and tag blocks with #ideas. Typing [[ or # suggests pages and tags, and a link to a page that does not exist yet creates it.
- Each day has its own journal page: Go > Journals (Alt+1) shows today first.
- Find your way
\t- Ctrl+K (Cmd+K on macOS) searches pages and blocks.
\t- Ctrl+Shift+P opens the command palette with every command.
\t- Ctrl+F finds and replaces in the page.
\t- Click a bullet to zoom into a block, and Alt+, to step back out.
\t- Alt+Left and Alt+Right go back and forward.
- Write
\t- *Strong*, _emphasis_, `code` and math like $x^2$ are written as you see them here.
\t- Type / for commands: tasks, diagrams, drawings, code blocks and templates.
\t- Write TODO at the start of a block to make it a task, and Ctrl+Enter to move it along.
- Your notes live in one file on this computer, and every change can be undone. File > Import brings in Logseq and Obsidian notes; File > Export writes Markdown or PDF.
- Help > Keyboard Shortcuts (Ctrl+/) lists every shortcut. This page is yours: edit it or delete it.
";

/* === Macros === */

gpui_kit::actions!(kastalia, [ShowWelcome]);

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    /// On the first launch, writes and opens the guide when the graph has no pages of its own yet.
    pub(crate) fn welcome_once(&mut self, cx: &mut Context<Self>) {
        if self.config_dir.is_none() || self.settings.welcomed {
            return;
        }
        self.settings.welcomed = true;
        self.save_settings();
        let fresh =
            self.workspace.read(|graph| graph.pages().into_iter().all(|page| graph.node(page).is_none_or(|node| node.journal.is_some())));
        if fresh && let Some(page) = self.write_guide() {
            self.route = Route::Page(page);
            cx.notify();
        }
    }

    /// Opens the guide, writing it first when it is missing.
    pub(crate) fn show_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = self.workspace.index().find_page(TITLE).or_else(|| self.write_guide());
        if let Some(page) = page {
            self.open(page, window, cx);
        }
    }

    /// Writes the guide page and returns it.
    fn write_guide(&mut self) -> Option<NodeId> {
        let result = self.workspace.page(TITLE);
        let page = self.report(result)?;
        let first = self.workspace.read(|graph| graph.node(page)?.children.first().copied())?;
        let mut blocks = outline::parse(GUIDE);
        if cfg!(feature = "media")
            && let Some(write) = blocks.iter_mut().find(|block| block.content == "Write")
        {
            write.children.extend(outline::parse("- Play an audio file and press Ctrl+Shift+T (Cmd+Shift+T on macOS) to insert its time. Click a timestamp to play from there."));
        }
        let edit = self.workspace.read(|graph| outline::paste(graph, first, "", "", &blocks, NodeId::generate));
        let result = match edit {
            Ok(edit) => self.workspace.apply(edit),
            Err(error) => Err(error.into()),
        };
        self.report(result).map(|()| page)
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_guide_is_an_outline_with_nested_tips() {
        let blocks = outline::parse(GUIDE);
        assert!(blocks.len() >= 6);
        assert!(blocks.iter().any(|block| block.content == "Find your way" && block.children.len() >= 4));
        assert!(blocks.iter().all(|block| !block.content.starts_with('-')), "list markers are not part of the text");
    }
}
