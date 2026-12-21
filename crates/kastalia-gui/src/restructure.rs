/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Turning a block into a page (the bullet menu and the command palette's Turn Block Into Page) and merging a page
// into another (the page menu's Merge Into Page…). Both are one edit, so Edit > Undo takes them back.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Third Party Imports
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, Route};
use crate::components::v_stack;
use crate::dialog::Confirm;
use crate::theme::ui;
use kastalia_domain::NodeId;

/* === Macros === */

gpui_kit::actions!(kastalia, [TurnIntoPage]);

/* === Implementations === */

impl Outliner {
    /// Turns `block` into the page its text names, which takes its children; the block becomes a
    /// link to the page.
    pub(crate) fn turn_into_page(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing == Some(block) && !self.commit_text(window, cx) {
            return;
        }
        if self.editing == Some(block) {
            self.stop_editing();
        }
        let result = self.workspace.block_to_page(block);
        if let Some(page) = self.report(result) {
            let title = self.workspace.read(|graph| graph.display_title(page));
            self.inform(format!("Turned the block into {title}"));
        }
        cx.notify();
    }

    /// Turns the edited block, or the first selected one, into a page.
    pub(crate) fn turn_current_into_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let block = self.editing.or_else(|| self.selected_roots().first().copied());
        match block {
            Some(block) => self.turn_into_page(block, window, cx),
            None => {
                self.status = Some("Click into a block or select one to turn it into a page".into());
                cx.notify();
            }
        }
    }

    /// Asks which page to merge `page` into, then merges it.
    pub(crate) fn open_merge_page(&mut self, page: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.workspace.read(|graph| graph.display_title(page));
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Title of the page to merge into"));
        let outliner = cx.entity().downgrade();
        let (target, body_input, confirm_input) = (input.clone(), input.clone(), input.clone());
        crate::dialog::Form::new(format!("Merge {title}"), move |window, cx| {
            let into = target.read(cx).value().to_string();
            outliner.update(cx, |this, cx| this.merge_page(page, &into, window, cx)).ok();
        })
        .body(move |_, _| {
            v_stack()
                .gap_2()
                .child(div().text_size(ui(13.)).child(
                    "Its blocks move to the end of the page you name, and its title becomes an alias there, so links to it keep working.",
                ))
                .child(Input::new(&body_input))
                .into_any_element()
        })
        .confirm(move |cx| Some(Confirm::primary("Merge Pages").enabled(!confirm_input.read(cx).value().trim().is_empty())))
        .open(window, cx);
        input.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Merges `page` into the page titled `into`, then shows that page.
    pub(crate) fn merge_page(&mut self, page: NodeId, into: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.workspace.read(|graph| graph.find_page(into.trim())) else {
            self.status = Some(format!("No page is titled {}", into.trim()).into());
            cx.notify();
            return;
        };
        let result = self.workspace.merge_pages(page, target);
        if self.report(result).is_some() {
            self.right.retain(|open| *open != page);
            if self.route == Route::Page(page) {
                self.open(target, window, cx);
            }
        }
        cx.notify();
    }
}
