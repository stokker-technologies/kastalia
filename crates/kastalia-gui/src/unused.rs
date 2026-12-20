/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Unused Files (File > Unused Files…): the files on deleted blocks and pages that nothing live uses,
// with their size and the page they were on. Restore undeletes what held one; Delete All Permanently
// frees their space at once instead of waiting for the blob trash.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::rc::Rc;

// Third Party Imports
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::components::{LIST_ROW, ListRow, LongList, v_stack};
use crate::dialog::Confirm;
use crate::files::size_text;
use crate::theme::ui;
use kastalia_domain::file_block::{self, Unused};

/* === Macros === */

gpui_kit::actions!(kastalia, [ShowUnusedFiles]);

/* === Implementations === */

impl Outliner {
    /// The files no live page uses, largest first.
    pub(crate) fn unused_files(&self) -> Vec<Unused> {
        self.workspace.read(file_block::unused)
    }

    /// Opens Unused Files.
    pub(crate) fn open_unused_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let outliner = cx.entity().downgrade();
        let (purge, body, confirm) = (outliner.clone(), outliner.clone(), outliner);
        crate::dialog::Form::new("Unused Files", move |_, cx| {
            purge.update(cx, |this, cx| this.purge_unused(cx)).ok();
        })
        .body(move |_, cx| {
            let Some(entity) = body.upgrade() else { return div().into_any_element() };
            let this = entity.read(cx);
            let palette = this.palette;
            let files = Rc::new(this.unused_files());
            let total: u64 = files.iter().map(|entry| entry.file.size).sum();
            let summary = match files.len() {
                0 => "Every file in this graph is on a live page.".to_owned(),
                1 => format!("1 file, {}, is only on deleted blocks or pages.", size_text(total)),
                count => format!("{count} files, {}, are only on deleted blocks or pages.", size_text(total)),
            };
            let weak = entity.downgrade();
            let rows = {
                let files = files.clone();
                move |range: std::ops::Range<usize>, _: &mut Window, _: &mut App| -> Vec<AnyElement> {
                    files[range.clone()]
                        .iter()
                        .zip(range)
                        .map(|(entry, row)| {
                            let place = entry.page.as_deref().map(|page| format!(" · was on {page}")).unwrap_or_default();
                            let (weak, entry) = (weak.clone(), entry.clone());
                            ListRow::new(row, entry.file.name.clone())
                                .detail(format!("{}{place}", size_text(entry.file.size)))
                                .trailing(Button::new(("restore-unused", row)).label("Restore").small().outline().on_click(move |_, _, cx| {
                                    weak.update(cx, |this, cx| this.restore_unused(&entry, cx)).ok();
                                }))
                                .into_any_element()
                        })
                        .collect()
                }
            };
            v_stack()
                .gap_3()
                .child(div().text_size(ui(13.)).text_color(palette.ink).child(summary))
                .child(div().text_size(ui(12.)).text_color(palette.faint).child(
                    "Kastalia frees their space on its own 30 days after it next opens this graph. Restore brings back what held a file; Delete All Permanently frees the space now and cannot be undone.",
                ))
                .child(LongList::new("unused-files", files.len(), LIST_ROW, rows).visible(6).empty("No unused files."))
                .into_any_element()
        })
        .confirm(move |cx| {
            let any = confirm.upgrade().is_some_and(|entity| !entity.read(cx).unused_files().is_empty());
            Some(Confirm::danger("Delete All Permanently").enabled(any))
        })
        .open(window, cx);
    }

    /// Undeletes what held unused file `entry`, as one undoable edit.
    pub(crate) fn restore_unused(&mut self, entry: &Unused, cx: &mut Context<Self>) {
        let result = self.workspace.apply(file_block::restore(entry));
        if self.report(result).is_some() {
            let place = entry.page.as_deref().map(|page| format!(" on {page}")).unwrap_or_default();
            self.status = Some(format!("Restored {}{place}", entry.file.name).into());
        }
        cx.notify();
    }

    /// Deletes the bytes of every unused file for good.
    pub(crate) fn purge_unused(&mut self, cx: &mut Context<Self>) {
        let result = self.workspace.purge_unused();
        if let Some(count) = self.report(result) {
            self.status = Some(match count {
                1 => "Deleted 1 unused file".into(),
                count => format!("Deleted {count} unused files").into(),
            });
        }
        cx.notify();
    }
}
