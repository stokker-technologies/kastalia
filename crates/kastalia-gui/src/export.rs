/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// File > Export: writes the open page, or today's journal from the journals stream, as a PDF or a
// PDF/A-2b file through `kastalia-export`, to a path chosen in a save dialog.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::Path;

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, Route};
use crate::system;
use kastalia_domain::NodeId;
use kastalia_export::{Exporter, Standard};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    /// Asks where to save the shown page as `standard`, then writes it there.
    pub(crate) fn export_page(&mut self, standard: Standard, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        let Some(page) = self.exported_page() else {
            self.status = Some("Open a page to export it.".into());
            cx.notify();
            return;
        };
        let title = self.workspace.read(|graph| graph.node(page).map(|node| node.title.clone()).unwrap_or_default());
        let chosen = cx.prompt_for_new_path(&system::downloads(), Some(&file_name(&title, standard)));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else { return };
            this.update(cx, |this, cx| {
                match this.write_pdf(page, standard, &path) {
                    Ok(()) => this.inform(format!("Exported {title} to {}.", path.display())),
                    Err(error) => this.status = Some(format!("Export failed: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The page export writes: the open page, or today's journal on the journals stream.
    fn exported_page(&self) -> Option<NodeId> {
        match self.route {
            Route::Page(page) => Some(page),
            Route::Journals => self.derived.journals(&self.workspace).first().copied(),
            _ => None,
        }
    }

    fn write_pdf(&self, page: NodeId, standard: Standard, path: &Path) -> Result<(), String> {
        let exporter = Exporter::new();
        let blobs = self.workspace.blobs();
        let pdf = self.workspace.read(|graph| exporter.export(graph, page, blobs, standard)).map_err(|error| error.to_string())?;
        std::fs::write(path, pdf).map_err(|error| error.to_string())
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// A file name for `title`: its characters that file systems refuse replaced, then `.pdf`.
fn file_name(title: &str, standard: Standard) -> String {
    let safe: String = title
        .chars()
        .map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '-' } else { c })
        .collect();
    let stem = match safe.trim().trim_matches('.') {
        "" => "Page",
        stem => stem,
    };
    let suffix = match standard {
        Standard::Pdf => "",
        Standard::PdfA => " (PDF-A)",
    };
    format!("{stem}{suffix}.pdf")
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn file_names_are_safe_on_every_platform() {
        assert_eq!(file_name("Dec 13th, 2026", Standard::Pdf), "Dec 13th, 2026.pdf");
        assert_eq!(file_name("a/b: c?", Standard::PdfA), "a-b- c- (PDF-A).pdf");
        assert_eq!(file_name(" .. ", Standard::Pdf), "Page.pdf");
    }
}
