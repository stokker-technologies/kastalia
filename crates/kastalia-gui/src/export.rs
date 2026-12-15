/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// File > Export: writes the open page, or today's journal from the journals stream, as a PDF or a
// PDF/A-2b file through `kastalia-export`, to a path chosen in a save dialog, in the template chosen
// in Settings. Templates are `.typ` files or folders in the config directory's `templates` folder.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, Route};
use crate::system;
use kastalia_domain::NodeId;
use kastalia_export::{Exporter, Standard, Template};

/* === Constants === */

/// The template written next to the user's templates as a starting point. Its `.sample` extension
/// keeps it out of the list until it is copied to a `.typ` file.
const EXAMPLE: &str = include_str!("../../../docs/templates/example.typ");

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
        let template = self.export_template()?;
        let exporter = Exporter::new();
        let blobs = self.workspace.blobs();
        let pdf = self
            .workspace
            .read(|graph| exporter.export_with(graph, page, blobs, standard, &template))
            .map_err(|error| error.to_string())?;
        std::fs::write(path, pdf).map_err(|error| error.to_string())
    }

    /// The template chosen in Settings, read from disk at each export so edits apply at once.
    fn export_template(&self) -> Result<Template, String> {
        let Some(name) = &self.settings.export_template else { return Ok(Template::default()) };
        let found =
            self.templates_dir().and_then(|dir| kastalia_export::template::discover(&dir).into_iter().find(|(found, _)| found == name));
        let Some((_, path)) = found else {
            return Err(format!("the export template {name} is no longer in the templates folder; choose another in Settings"));
        };
        Template::load(&path).map_err(|error| error.to_string())
    }

    /// Where export templates live: the config directory's `templates` folder.
    pub(crate) fn templates_dir(&self) -> Option<PathBuf> {
        self.config_dir.as_ref().map(|dir| dir.join("templates"))
    }

    /// The names of the templates in the templates folder, sorted.
    pub(crate) fn export_templates(&self) -> Vec<String> {
        self.templates_dir()
            .map(|dir| kastalia_export::template::discover(&dir).into_iter().map(|(name, _)| name).collect())
            .unwrap_or_default()
    }

    /// Chooses the export template; `None` is the built-in one.
    pub(crate) fn set_export_template(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        self.settings.export_template = name;
        self.save_settings();
        cx.notify();
    }

    /// Opens the templates folder in the system's file manager, creating it with the example first.
    pub(crate) fn open_templates_folder(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.templates_dir() else { return };
        if let Err(error) = prepare_templates(&dir) {
            self.status = Some(format!("Cannot create {}: {error}", dir.display()).into());
            cx.notify();
            return;
        }
        cx.open_with_system(&dir);
    }
}

/* === Public Functions === */

/// Creates the templates folder with the example template, when it does not exist yet.
pub(crate) fn prepare_templates(dir: &Path) -> std::io::Result<()> {
    if dir.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("example.typ.sample"), EXAMPLE)
}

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
