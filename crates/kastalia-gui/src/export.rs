/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Exporting a page to PDF or PDF/A-2b through `kastalia-export`. A graph has no single document
// to print, so File > Export > Page as PDF… and the page menu's Export as PDF… open the Export PDF
// dialog, which asks which page (the open one by default), the format and the template, then where
// to save. D2 diagrams are drawn by the diagram workers first, in the light theme with their labels
// outlined, because D2 must never run in the app's process. Templates are `.typ` files or folders
// in the config directory's `templates` folder.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, Route};
use crate::components::{h_stack, icon, label, v_stack};
use crate::derived::PageRow;
use crate::system;
use crate::theme::{Palette, ui};
use kastalia_domain::NodeId;
use kastalia_export::{Diagram, Diagrams, Exporter, Standard, Template};

/* === Constants === */

/// The template written next to the user's templates as a starting point. Its `.sample` extension
/// keeps it out of the list until it is copied to a `.typ` file.
const EXAMPLE: &str = include_str!("../../../docs/templates/example.typ");

/// Pages listed at once; typing narrows the list.
const LISTED: usize = 200;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The Export PDF dialog's fields, kept by the outliner between frames.
pub struct ExportForm {
    pub search: Entity<InputState>,
    pub page: Option<NodeId>,
    pub standard: Standard,
    pub busy: bool,
    pub error: Option<String>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl ExportForm {
    pub fn new(window: &mut Window, cx: &mut Context<Outliner>) -> Self {
        Self {
            search: cx.new(|cx| InputState::new(window, cx).placeholder("Search pages")),
            page: None,
            standard: Standard::Pdf,
            busy: false,
            error: None,
        }
    }
}

impl Outliner {
    /// Opens the Export PDF dialog on `page`, or on the shown page when `None`, as `standard`.
    pub(crate) fn open_export(&mut self, page: Option<NodeId>, standard: Standard, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        self.export.page = page.or_else(|| self.exported_page());
        self.export.standard = standard;
        self.export.busy = false;
        self.export.error = None;
        self.export.search.update(cx, |input, cx| input.set_value("", window, cx));
        let outliner = cx.entity().downgrade();
        crate::dialog::open(window, cx, "Export PDF", move |_, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            entity.update(cx, |this, cx| this.render_export(cx)).into_any_element()
        });
        self.export.search.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Redraws the dialog's page list as the search changes.
    pub(crate) fn on_export_search(&mut self, _: &Entity<InputState>, event: &InputEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let InputEvent::Change = event {
            cx.notify();
        }
    }

    fn render_export(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let outliner = cx.entity().downgrade();
        let query = self.export.search.read(cx).value().to_string();
        let pages = self.derived.pages(&self.workspace);
        let selected = self.export.page.and_then(|page| pages.iter().find(|row| row.id == page).cloned());
        let rows = listed(&pages, &query, selected.as_ref().map(|row| row.id));
        let more = rows.len() > LISTED;
        let template = self.settings.export_template.clone();
        let templates = self.export_templates();
        let (standard, busy) = (self.export.standard, self.export.busy);
        let section = |title: &'static str| div().pt_1().child(label(title, &palette));
        let list = v_stack()
            .id("export-pages")
            .h(px(232.))
            .overflow_y_scroll()
            .p_1()
            .border_1()
            .border_color(palette.rule)
            .rounded(px(3.))
            .when(rows.is_empty(), |list| list.child(div().p_2().text_size(ui(13.)).text_color(palette.faint).child("No page matches.")))
            .children(rows.into_iter().take(LISTED).map(|row| {
                let chosen = Some(row.id) == self.export.page;
                let outliner = outliner.clone();
                let id = row.id;
                h_stack()
                    .id(SharedString::from(format!("export-page-{id}")))
                    .gap_2()
                    .px_2()
                    .h(px(30.))
                    .flex_shrink_0()
                    .rounded(px(2.))
                    .cursor_pointer()
                    .text_size(ui(13.5))
                    .when(chosen, |row| row.bg(palette.plate).font_weight(FontWeight::MEDIUM))
                    .hover(move |row| row.bg(palette.plate))
                    .child(icon(
                        if row.journal { "calendar-days" } else { "file-text" },
                        if chosen { palette.accent } else { palette.muted },
                        15.,
                    ))
                    .child(div().flex_1().min_w_0().truncate().child(row.title.clone()))
                    .child(div().text_size(ui(12.)).text_color(palette.faint).child(blocks(row.blocks)))
                    .on_click(move |_, _, cx| {
                        outliner
                            .update(cx, |this, cx| {
                                this.export.page = Some(id);
                                this.export.error = None;
                                cx.notify();
                            })
                            .ok();
                    })
            }))
            .when(more, |list| list.child(div().p_2().text_size(ui(12.)).text_color(palette.faint).child("Type to find more pages.")));
        let format = |id: &'static str, text: &'static str, target: Standard| {
            let outliner = outliner.clone();
            Button::new(id).label(text).small().outline().selected(standard == target).on_click(move |_, _, cx| {
                outliner
                    .update(cx, |this, cx| {
                        this.export.standard = target;
                        cx.notify();
                    })
                    .ok();
            })
        };
        let summary = match &selected {
            Some(row) => format!(
                "Exports {} with its {} as paragraphs, nested blocks indented, with its formulas, drawings, diagrams and attachments. References from other pages are left out.",
                row.title,
                blocks(row.blocks)
            ),
            None => "Choose the page to export. A PDF holds one page and the blocks nested in it.".to_owned(),
        };
        v_stack()
            .gap_2()
            .text_size(ui(14.))
            .child(section("Page"))
            .child(Input::new(&self.export.search).small())
            .child(list)
            .child(div().text_size(ui(12.)).text_color(palette.muted).child(summary))
            .child(section("Format"))
            .child(
                h_stack()
                    .gap_2()
                    .child(format("export-pdf", "PDF", Standard::Pdf))
                    .child(format("export-pdf-a", "PDF/A-2b", Standard::PdfA))
                    .child(div().text_size(ui(12.)).text_color(palette.faint).child(match standard {
                        Standard::Pdf => "For reading and printing.",
                        Standard::PdfA => "For archiving: fonts embedded, colours fixed.",
                    })),
            )
            .child(section("Template"))
            .child(
                h_stack().flex_wrap().gap_2().children(
                    std::iter::once(("Default".to_owned(), None))
                        .chain(templates.iter().map(|name| (name.clone(), Some(name.clone()))))
                        .enumerate()
                        .map(|(index, (name, choice))| {
                            let (outliner, chosen) = (outliner.clone(), choice == template);
                            Button::new(("export-dialog-template", index)).label(name).small().outline().selected(chosen).on_click(
                                move |_, _, cx| {
                                    let choice = choice.clone();
                                    outliner.update(cx, |this, cx| this.set_export_template(choice, cx)).ok();
                                },
                            )
                        }),
                ),
            )
            .when_some(self.export.error.clone(), |form, error| {
                form.child(div().text_size(ui(13.)).text_color(palette.danger).child(error))
            })
            .child(
                h_stack().pt_2().justify_end().child(
                    Button::new("export-save")
                        .label(if busy { "Exporting…" } else { "Export…" })
                        .small()
                        .primary()
                        .disabled(selected.is_none() || busy)
                        .on_click(move |_, window, cx| {
                            outliner.update(cx, |this, cx| this.choose_export_path(window, cx)).ok();
                        }),
                ),
            )
            .into_any_element()
    }

    /// Asks where to save the chosen page, then exports it there.
    fn choose_export_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.export.page else { return };
        let standard = self.export.standard;
        let title = self.workspace.read(|graph| graph.node(page).map(|node| node.title.clone()).unwrap_or_default());
        let chosen = cx.prompt_for_new_path(&system::downloads(), Some(&file_name(&title, standard)));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else { return };
            this.update_in(cx, |this, window, cx| this.export_to(page, standard, path, window, cx)).ok();
        })
        .detach();
    }

    /// Draws `page`'s diagrams in the workers, then writes the PDF to `path` and closes the dialog.
    fn export_to(&mut self, page: NodeId, standard: Standard, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let sources = self.workspace.read(|graph| kastalia_export::document::diagram_sources(graph, page));
        let service = self.diagrams.service();
        let theme = crate::diagram::theme(&paper());
        self.export.busy = true;
        self.export.error = None;
        cx.notify();
        let drawing = cx.background_spawn(async move { draw_diagrams(&service, &sources, &theme) });
        cx.spawn_in(window, async move |this, cx| {
            let (diagrams, undrawn) = drawing.await;
            this.update_in(cx, |this, window, cx| {
                this.export.busy = false;
                let title = this.workspace.read(|graph| graph.node(page).map(|node| node.title.clone()).unwrap_or_default());
                match this.write_pdf(page, standard, &diagrams, &path) {
                    Ok(()) => {
                        window.close_dialog(cx);
                        let note = match undrawn {
                            0 => String::new(),
                            1 => " One diagram could not be drawn and is printed as its source.".to_owned(),
                            count => format!(" {count} diagrams could not be drawn and are printed as their source."),
                        };
                        this.inform(format!("Exported {title} to {}.{note}", path.display()));
                    }
                    Err(error) => this.export.error = Some(format!("Export failed: {error}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The page the dialog starts on: the open page, or today's journal on the journals stream.
    fn exported_page(&self) -> Option<NodeId> {
        match self.route {
            Route::Page(page) => Some(page),
            Route::Journals => self.derived.journals(&self.workspace).first().copied(),
            _ => None,
        }
    }

    fn write_pdf(&self, page: NodeId, standard: Standard, diagrams: &Diagrams, path: &Path) -> Result<(), String> {
        let template = self.export_template()?;
        let exporter = Exporter::new();
        let blobs = self.workspace.blobs();
        let pdf = self
            .workspace
            .read(|graph| exporter.export_page(graph, page, blobs, standard, &template, diagrams))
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

/// The light palette on white paper: diagrams print in the light theme's colours, with a white
/// background in place of the app's tinted one.
fn paper() -> Palette {
    Palette {
        ground: hsla(0., 0., 1., 1.),
        ..Palette::light()
    }
}

/// The pages whose title holds `query`, ignoring case, with `selected` first.
fn listed(pages: &[PageRow], query: &str, selected: Option<NodeId>) -> Vec<PageRow> {
    let query = query.trim().to_lowercase();
    let mut rows: Vec<PageRow> =
        pages.iter().filter(|row| query.is_empty() || row.title.to_lowercase().contains(&query)).cloned().collect();
    if let Some(index) = rows.iter().position(|row| Some(row.id) == selected) {
        let row = rows.remove(index);
        rows.insert(0, row);
    }
    rows
}

fn blocks(count: usize) -> String {
    if count == 1 { "1 block".to_owned() } else { format!("{count} blocks") }
}

/// Draws each D2 source through the workers for print, with labels outlined; a source that does
/// not draw is left out, to be printed as code, and counted.
fn draw_diagrams(service: &kastalia_diagram::Diagrams, sources: &[String], theme: &kastalia_diagram::Theme) -> (Diagrams, usize) {
    let mut diagrams = Diagrams::new();
    let mut undrawn = 0;
    for source in sources {
        match service.svg(source, theme).and_then(|svg| kastalia_diagram::outlined(&svg)) {
            Ok((svg, width)) => {
                diagrams.insert(source.clone(), Diagram { svg, width });
            }
            Err(error) => {
                tracing::warn!(%error, "cannot draw a diagram for export");
                undrawn += 1;
            }
        }
    }
    (diagrams, undrawn)
}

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

    fn row(title: &str, journal: bool) -> PageRow {
        PageRow {
            id: NodeId::generate(),
            title: title.into(),
            short: title.into(),
            journal,
            blocks: 1,
            references: 0,
            ..PageRow::default()
        }
    }

    #[::core::prelude::v1::test]
    fn the_page_list_filters_by_title_and_puts_the_chosen_page_first() {
        let pages = vec![row("Rust", false), row("Typst Notes", false), row("Dec 13th, 2026", true)];
        let chosen = pages[2].id;
        let all = listed(&pages, "", Some(chosen));
        assert_eq!(all.iter().map(|row| row.title.as_str()).collect::<Vec<_>>(), ["Dec 13th, 2026", "Rust", "Typst Notes"]);
        let found = listed(&pages, " TYPST ", Some(chosen));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "Typst Notes");
        assert!(listed(&pages, "nothing", None).is_empty());
    }

    #[::core::prelude::v1::test]
    fn file_names_are_safe_on_every_platform() {
        assert_eq!(file_name("Dec 13th, 2026", Standard::Pdf), "Dec 13th, 2026.pdf");
        assert_eq!(file_name("a/b: c?", Standard::PdfA), "a-b- c- (PDF-A).pdf");
        assert_eq!(file_name(" .. ", Standard::Pdf), "Page.pdf");
    }
}
