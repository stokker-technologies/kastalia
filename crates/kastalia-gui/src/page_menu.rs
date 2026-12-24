/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The page menu: one menu for every place that lists a page (the sidebar's Favorites and Recent,
// All Pages, journal day titles, and the More button beside a page title), and the confirmed delete
// it offers. A deleted page is tombstoned through an edit, so Edit > Undo brings it back.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::component::Icon;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, Route};
use kastalia_domain::graph::FAVORITE;
use kastalia_domain::{DeletePage, NodeId};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/// Builds a page's menu each time it opens, so it always shows the page as it is then.
pub(crate) type MenuBuilder = dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu;

/* === Structs === */

/// What the delete confirmation tells the user about a page before it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DeletionImpact {
    pub title: String,
    pub blocks: usize,
    pub references: usize,
    pub referencing_pages: usize,
    pub today: bool,
    /// Pages filed directly under it, which stay and move to the top level.
    pub child_pages: usize,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl DeletionImpact {
    /// The paragraphs of the confirmation: what goes, what stays, and how to take it back.
    pub(crate) fn paragraphs(&self) -> Vec<SharedString> {
        let blocks = match self.blocks {
            0 => String::new(),
            1 => " and its 1 block".to_owned(),
            count => format!(" and its {count} blocks"),
        };
        let mut lines = vec![SharedString::from(format!("Delete {}{blocks}?", self.title))];
        if self.references > 0 {
            let (references, pages) = (plural(self.references, "reference"), plural(self.referencing_pages, "other page"));
            lines.push(format!("{references} on {pages} keep their text. Following one creates a new, empty page with this title.").into());
        }
        match self.child_pages {
            0 => {}
            1 => lines.push("Its 1 child page stays and moves to the top level of All Pages.".into()),
            count => lines.push(format!("Its {count} child pages stay and move to the top level of All Pages.").into()),
        }
        if self.today {
            lines.push("This is today's journal. It starts again, empty, the next time you open Journals.".into());
        }
        lines.push("Edit > Undo brings the page back.".into());
        lines
    }
}

impl Outliner {
    /// The page menu for `page`, for `context_menu` or a dropdown button.
    pub(crate) fn page_menu(
        &self, page: NodeId, cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let outliner = cx.entity().downgrade();
        move |menu, _, cx| page_items(menu, page, &outliner, cx)
    }

    /// What deleting `page` would take and leave, or `None` when it is not a live page.
    pub(crate) fn deletion_impact(&self, page: NodeId) -> Option<DeletionImpact> {
        let today = kastalia_runtime::journal::key(kastalia_runtime::journal::today());
        self.workspace.read(|graph| {
            let node = graph.node(page).filter(|node| node.kind == kastalia_domain::Kind::Page)?;
            let backlinks = graph.backlinks(page);
            Some(DeletionImpact {
                title: graph.display_title(page),
                blocks: graph.block_count(page),
                references: backlinks.iter().map(|(_, blocks)| blocks.len()).sum(),
                referencing_pages: backlinks.len(),
                today: node.journal == Some(today),
                child_pages: graph.page_children(page).len(),
            })
        })
    }

    /// Asks before deleting `page`. Every page delete goes through this confirmation.
    pub(crate) fn confirm_delete_page(&mut self, page: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(impact) = self.deletion_impact(page) else { return };
        let outliner = cx.entity().downgrade();
        crate::dialog::confirm(window, cx, "Delete Page", impact.paragraphs(), "Delete Page", move |window, cx| {
            outliner.update(cx, |this, cx| this.delete_page(page, window, cx)).ok();
        });
    }

    /// Deletes `page` and its outline as one undoable edit, and leaves any view that showed it.
    pub(crate) fn delete_page(&mut self, page: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        let result = self.workspace.apply(DeletePage { page });
        if self.report(result).is_none() {
            cx.notify();
            return;
        }
        self.right.retain(|open| *open != page);
        if self.editing.is_some_and(|block| self.workspace.read(|graph| graph.node(block).is_none())) {
            self.stop_editing();
        }
        self.reload_sketch();
        // Back to the Journals Stream, Without Creating Today's Journal Again If That Was the Page.
        if self.route == Route::Page(page) {
            self.navigate(Route::Journals, window, cx);
        }
        cx.notify();
    }
}

/* === Public Functions === */

/// Adds the page menu's items for `page` to `menu`.
pub(crate) fn page_items(menu: PopupMenu, page: NodeId, outliner: &WeakEntity<Outliner>, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let favorite = outliner.upgrade().is_some_and(|entity| {
        entity
            .read(cx)
            .workspace
            .read(|graph| graph.node(page).and_then(|node| node.properties.get(FAVORITE)).is_some_and(|property| property.value == "true"))
    });
    let (open, aside, star, export, delete, rename) =
        (outliner.clone(), outliner.clone(), outliner.clone(), outliner.clone(), outliner.clone(), outliner.clone());
    let markdown = outliner.clone();
    let merge = outliner.clone();
    let layout = outliner.clone();
    let settings = outliner.clone();
    let document = outliner.upgrade().is_some_and(|entity| entity.read(cx).is_document(page));
    let journal = outliner
        .upgrade()
        .is_none_or(|entity| entity.read(cx).workspace.read(|graph| graph.node(page).is_none_or(|node| node.journal.is_some())));
    let is_public = outliner.upgrade().is_some_and(|entity| entity.read(cx).is_public(page));
    let public = outliner.clone();
    let commands = outliner.upgrade().map(|entity| entity.read(cx).plugins.page_commands()).unwrap_or_default();
    let plugins = outliner.clone();
    let menu = menu
        .item(PopupMenuItem::new("Open").on_click(move |_, window, cx| {
            open.update(cx, |this, cx| this.open(page, window, cx)).ok();
        }))
        .item(PopupMenuItem::new("Open in Right Sidebar").on_click(move |_, _, cx| {
            aside.update(cx, |this, cx| this.open_aside(page, cx)).ok();
        }))
        .item(PopupMenuItem::new(if favorite { "Remove From Favorites" } else { "Add to Favorites" }).on_click(move |_, _, cx| {
            star.update(cx, |this, cx| this.toggle_favorite(page, cx)).ok();
        }))
        .item(PopupMenuItem::new("Rename Page").disabled(journal).on_click(move |_, window, cx| {
            rename
                .update(cx, |this, cx| {
                    this.open(page, window, cx);
                    this.start_rename(page, window, cx);
                })
                .ok();
        }))
        .item(PopupMenuItem::new("Merge Into Page…").disabled(journal).on_click(move |_, window, cx| {
            merge.update(cx, |this, cx| this.open_merge_page(page, window, cx)).ok();
        }))
        .item(PopupMenuItem::new("Document Layout").checked(document).on_click(move |_, _, cx| {
            layout.update(cx, |this, cx| this.toggle_document(page, cx)).ok();
        }))
        .item(PopupMenuItem::new("Public on Website").checked(is_public).on_click(move |_, _, cx| {
            public.update(cx, |this, cx| this.set_public(page, !is_public, cx)).ok();
        }))
        .item(PopupMenuItem::new("Page Settings…").on_click(move |_, window, cx| {
            settings.update(cx, |this, cx| this.open_page_settings(page, crate::page_settings::Section::General, None, window, cx)).ok();
        }))
        .separator()
        .item(PopupMenuItem::new("Export as PDF…").on_click(move |_, window, cx| {
            export.update(cx, |this, cx| this.open_export(Some(page), crate::export::Format::Pdf, window, cx)).ok();
        }))
        .item(PopupMenuItem::new("Export as Markdown…").on_click(move |_, window, cx| {
            markdown.update(cx, |this, cx| this.open_export(Some(page), crate::export::Format::Markdown, window, cx)).ok();
        }));
    let menu = crate::plugins::page_items(menu, commands, page, plugins);
    menu.separator().item(PopupMenuItem::new("Delete Page…").icon(Icon::empty().path("icons/trash.svg")).on_click(move |_, window, cx| {
        delete.update(cx, |this, cx| this.confirm_delete_page(page, window, cx)).ok();
    }))
}

/* === Private Functions === */

pub(crate) fn plural(count: usize, noun: &str) -> String {
    if count == 1 { format!("1 {noun}") } else { format!("{count} {noun}s") }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::{DeletionImpact, plural};

    #[test]
    fn one_of_a_thing_is_not_plural() {
        assert_eq!(
            [0, 1, 2].map(|count| plural(count, "Linked Reference")),
            ["0 Linked References", "1 Linked Reference", "2 Linked References"]
        );
    }

    #[test]
    fn the_confirmation_names_what_goes_and_what_stays() {
        let impact = DeletionImpact {
            title: "Dec 13th, 2026".into(),
            blocks: 3,
            references: 1,
            referencing_pages: 1,
            today: true,
            child_pages: 2,
        };
        let lines = impact.paragraphs();
        assert_eq!(lines[0].as_ref(), "Delete Dec 13th, 2026 and its 3 blocks?");
        assert!(lines[1].starts_with("1 reference on 1 other page keep"));
        assert_eq!(lines[2].as_ref(), "Its 2 child pages stay and move to the top level of All Pages.");
        assert!(lines[3].contains("today's journal"));
        assert_eq!(lines.last().unwrap().as_ref(), "Edit > Undo brings the page back.");

        let quiet = DeletionImpact {
            blocks: 0,
            references: 0,
            today: false,
            child_pages: 0,
            ..impact
        };
        assert_eq!(quiet.paragraphs().len(), 2);
    }
}
