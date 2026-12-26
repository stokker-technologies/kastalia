/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Document pages for long-form writing: one page flag (`layout: document`) lays the page's blocks
// out as paragraphs, as PDF export prints them. View > Document Layout, the page menu and the
// command palette switch it, as one undoable edit.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, Route};
use kastalia_domain::NodeId;
use kastalia_domain::layout::{is_document, set_document};

/* === Macros === */

gpui_kit::actions!(kastalia, [ToggleDocumentLayout]);

/* === Implementations === */

impl Outliner {
    /// Whether `page` is laid out as a document.
    pub(crate) fn is_document(&self, page: NodeId) -> bool {
        self.workspace.read(|graph| graph.node(page).is_some_and(is_document))
    }

    /// Lays `page` out as a document, or as an outline again.
    pub(crate) fn toggle_document(&mut self, page: NodeId, cx: &mut Context<Self>) {
        let document = !self.is_document(page);
        let result = self.workspace.apply(set_document(page, document));
        if self.report(result).is_some() {
            self.inform(if document { "Document layout: blocks show as paragraphs" } else { "Outline layout: blocks show as bullets" });
        }
        cx.notify();
    }

    /// Switches the layout of the open page.
    pub(crate) fn toggle_current_document(&mut self, cx: &mut Context<Self>) {
        match self.route {
            Route::Page(page) => self.toggle_document(page, cx),
            _ => {
                self.status = Some("Open a page to lay it out as a document".into());
                cx.notify();
            }
        }
    }
}
