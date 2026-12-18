/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Renaming a page in place: a click on a named page's title, or Rename Page in its menu, turns the
// title into a field. Enter or leaving the field renames the page and rewrites every reference to it
// as one undoable edit; Escape keeps the old title. Journal titles are their dates and stay fixed.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use kastalia_domain::NodeId;

/* === Constants === */

/// Bindings that override the title field's own, such as Escape keeping the old title.
pub const TITLE_INPUT: &str = "TitleEditor > Input";

/* === Macros === */

gpui_kit::actions!(kastalia, [CancelRename]);

/* === Implementations === */

impl Outliner {
    /// Turns `page`'s title into a field holding its whole title; journals cannot be renamed.
    pub(crate) fn start_rename(&mut self, page: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(title) =
            self.workspace.read(|graph| graph.node(page).filter(|node| node.journal.is_none()).map(|node| node.title.clone()))
        else {
            return;
        };
        if self.peers.read_only() {
            self.notice = Some("You can view this graph but not change it.".into());
            return cx.notify();
        }
        self.commit_text(window, cx);
        self.stop_editing();
        self.renaming = Some(page);
        let end = title.len();
        self.title_input.update(cx, |input, cx| {
            input.set_value(title, window, cx);
            input.set_selected_range(0..end, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(crate) fn on_title_input(&mut self, _: &Entity<InputState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::PressEnter { .. } => {
                self.finish_rename(window, cx);
                window.focus(&self.focus, cx);
            }
            InputEvent::Blur => self.finish_rename(window, cx),
            _ => {}
        }
    }

    /// Escape: leaves the title as it was.
    pub(crate) fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// Renames the page to the field's title, when it changed. A refused title, such as one another
    /// page has, keeps the old one and says why.
    pub(crate) fn finish_rename(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.renaming.take() else { return };
        let title = self.title_input.read(cx).value().trim().to_owned();
        let unchanged = self.workspace.read(|graph| graph.node(page).is_none_or(|node| node.title == title));
        if !unchanged {
            self.rename_page(page, &title);
        }
        cx.notify();
    }

    /// Renames `page` to `title` and rewrites what references it, as one edit.
    pub(crate) fn rename_page(&mut self, page: NodeId, title: &str) {
        let taken = |error: &kastalia_domain::Error| matches!(error, kastalia_domain::Error::TitleTaken(_));
        let edit = self.workspace.read(|graph| kastalia_domain::rename::rename(graph, page, title));
        let result = match edit {
            Ok(edit) => {
                let (pages, blocks) = (edit.titles.len(), edit.blocks.len());
                self.workspace.apply(edit).map(|()| (pages, blocks))
            }
            Err(error) => Err(error.into()),
        };
        if let Err(kastalia_runtime::Error::Refused(error)) = &result
            && taken(error)
        {
            self.status = Some(format!("A page named “{title}” already exists.").into());
            return;
        }
        if let Some((pages, blocks)) = self.report(result) {
            let under = match pages {
                1 => String::new(),
                2 => " and 1 page under it".to_owned(),
                count => format!(" and {} pages under it", count - 1),
            };
            let updated = match blocks {
                0 => String::new(),
                1 => ", updating 1 reference".to_owned(),
                count => format!(", updating {count} blocks that referenced it"),
            };
            self.inform(format!("Renamed to {title}{under}{updated}."));
        }
    }
}
