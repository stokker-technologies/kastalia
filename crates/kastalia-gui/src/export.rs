/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Exporting pages to PDF, PDF/A-2b or Markdown through `kastalia-export`. Markdown writes one
// page as a file, or several as a folder Logseq and Obsidian open (see `kastalia_export::markdown`). A graph has no single document
// to print, so File > Export > Page as PDF… and the page menu's Export as PDF… open the Export PDF
// dialog. It lists the pages as their tree, then the journals, with the open page and the pages
// filed under it ticked; ticking a page ticks its branch. The ticked pages export as one PDF in
// tree order, each page's children after it. The dialog also picks the format, then asks where
// to save; the template is the one chosen in Settings. D2 diagrams are drawn by the diagram workers first, in the light theme with their labels
// outlined, because D2 must never run in the app's process. Templates are `.typ` files or folders
// in the config directory's `templates` folder.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashSet;
use std::path::{Path, PathBuf};

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Selectable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, Route};
use crate::components::{h_stack, icon, label, v_stack};
use crate::derived::PageRow;
use crate::system;
use crate::theme::{Palette, ui};
use kastalia_domain::NodeId;
use kastalia_domain::namespace::Hierarchy;
use kastalia_export::{Diagram, Diagrams, Exporter, Prepared, Standard, Template};

/* === Constants === */

/// The template written next to the user's templates as a starting point. Its `.sample` extension
/// keeps it out of the list until it is copied to a `.typ` file.
const EXAMPLE: &str = include_str!("../../../docs/templates/example.typ");

/// Pages listed at once; typing narrows the list.
const LISTED: usize = 200;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// One row of the dialog's page list: the page, how deep it sits in the tree, and the title shown.
#[derive(Clone, Copy, Debug)]
struct Listed<'a> {
    row: &'a PageRow,
    depth: usize,
    shown: &'a str,
}

/// The Export PDF dialog's fields, kept by the outliner between frames.
pub struct ExportForm {
    pub search: Entity<InputState>,

    /// The ticked pages, and the page the dialog opened on, which titles the file.
    pub pages: HashSet<NodeId>,
    pub focus: Option<NodeId>,
    pub scroll: ScrollHandle,
    pub format: Format,
    pub busy: bool,
    pub error: Option<String>,
}

/* === Enums === */

/// What the Export dialog writes: a PDF, a PDF/A-2b or Markdown files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Pdf,
    PdfA,
    Markdown,
}

/* === Traits === */

/* === Implementations === */

impl ExportForm {
    pub fn new(window: &mut Window, cx: &mut Context<Outliner>) -> Self {
        Self {
            search: cx.new(|cx| InputState::new(window, cx).placeholder("Search pages")),
            pages: HashSet::new(),
            focus: None,
            scroll: ScrollHandle::new(),
            format: Format::Pdf,
            busy: false,
            error: None,
        }
    }
}

impl Outliner {
    /// Opens the Export dialog on `page`, or on the shown page when `None`, as `format`, with that
    /// page and the pages filed under it ticked.
    pub(crate) fn open_export(&mut self, page: Option<NodeId>, format: Format, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        let focus = page.or_else(|| self.exported_page());
        let hierarchy = self.derived.hierarchy(&self.workspace);
        self.export.pages = focus.map(|page| branch(&hierarchy, page).into_iter().collect()).unwrap_or_default();
        self.export.focus = focus;
        self.export.format = format;
        self.export.busy = false;
        self.export.error = None;
        self.export.search.update(cx, |input, cx| input.set_value("", window, cx));
        let outliner = cx.entity().downgrade();
        let (body, confirm) = (outliner.clone(), outliner.clone());
        crate::dialog::Form::new("Export Pages", move |window, cx| {
            outliner.update(cx, |this, cx| this.choose_export_path(window, cx)).ok();
        })
        .body(move |_, cx| {
            let Some(entity) = body.upgrade() else { return div().into_any_element() };
            entity.update(cx, |this, cx| this.render_export(cx)).into_any_element()
        })
        .confirm(move |cx| {
            let this = confirm.upgrade()?;
            let export = &this.read(cx).export;
            let label = if export.busy { "Exporting…" } else { "Export…" };
            Some(crate::dialog::Confirm::primary(label).enabled(!export.pages.is_empty() && !export.busy))
        })
        .keep_open()
        .open(window, cx);
        self.export.search.update(cx, |input, cx| input.focus(window, cx));
        // The Open Page May Sit Far Down a Long Tree, So the List Starts at It.
        let pages = self.derived.pages(&self.workspace);
        if let Some(index) = focus.and_then(|page| listed(&pages, &hierarchy, "").iter().position(|listed| listed.row.id == page)) {
            self.export.scroll.scroll_to_item(index.saturating_sub(2));
        }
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
        let hierarchy = self.derived.hierarchy(&self.workspace);
        let rows = listed(&pages, &hierarchy, &query);
        let more = rows.len() > LISTED;
        let ticked: Vec<&PageRow> = pages.iter().filter(|row| self.export.pages.contains(&row.id)).collect();
        let chosen_format = self.export.format;
        let section = |title: &'static str| div().pt_1().child(label(title, &palette));
        let list = v_stack()
            .id("export-pages")
            .track_scroll(&self.export.scroll)
            .h(px(260.))
            .overflow_y_scroll()
            .p_1()
            .border_1()
            .border_color(palette.rule)
            .rounded(px(3.))
            .when(rows.is_empty(), |list| list.child(div().p_2().text_size(ui(13.)).text_color(palette.faint).child("No page matches.")))
            .children(rows.into_iter().take(LISTED).map(|listed| {
                let chosen = self.export.pages.contains(&listed.row.id);
                let outliner = outliner.clone();
                let id = listed.row.id;
                let children = !hierarchy.children_of(id).is_empty();
                h_stack()
                    .id(SharedString::from(format!("export-page-{id}")))
                    .gap_2()
                    .pl(px(8. + listed.depth as f32 * 18.))
                    .pr_2()
                    .h(px(30.))
                    .flex_shrink_0()
                    .rounded(px(2.))
                    .cursor_pointer()
                    .text_size(ui(13.5))
                    .when(chosen, |row| row.font_weight(FontWeight::MEDIUM))
                    .when(Some(id) == self.export.focus, |row| row.bg(palette.plate))
                    .hover(move |row| row.bg(palette.plate))
                    .child(
                        div()
                            .size(ui(15.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(3.))
                            .border_1()
                            .border_color(if chosen { palette.accent } else { palette.faint })
                            .when(chosen, |tick| tick.bg(palette.accent).child(icon("check", palette.ground, 11.))),
                    )
                    .child(icon(
                        if listed.row.journal {
                            "calendar-days"
                        } else if children {
                            "folder"
                        } else {
                            "file-text"
                        },
                        if chosen { palette.accent } else { palette.muted },
                        15.,
                    ))
                    .child(div().flex_1().min_w_0().truncate().child(kastalia_domain::namespace::display(listed.shown)))
                    .child(div().text_size(ui(12.)).text_color(palette.faint).child(blocks(listed.row.blocks)))
                    .on_click(move |_, _, cx| {
                        outliner
                            .update(cx, |this, cx| {
                                let hierarchy = this.derived.hierarchy(&this.workspace);
                                toggle(&mut this.export.pages, &hierarchy, id);
                                this.export.error = None;
                                cx.notify();
                            })
                            .ok();
                    })
            }))
            .when(more, |list| list.child(div().p_2().text_size(ui(12.)).text_color(palette.faint).child("Type to find more pages.")));
        let bulk = |id: &'static str, text: &'static str, all: bool| {
            let outliner = outliner.clone();
            Button::new(id).label(text).xsmall().ghost().on_click(move |_, _, cx| {
                outliner
                    .update(cx, |this, cx| {
                        this.export.pages = match all {
                            true => this.derived.pages(&this.workspace).iter().map(|row| row.id).collect(),
                            false => HashSet::new(),
                        };
                        cx.notify();
                    })
                    .ok();
            })
        };
        let format = |id: &'static str, text: &'static str, target: Format| {
            let outliner = outliner.clone();
            Button::new(id).label(text).small().outline().selected(chosen_format == target).on_click(move |_, _, cx| {
                outliner
                    .update(cx, |this, cx| {
                        this.export.format = target;
                        cx.notify();
                    })
                    .ok();
            })
        };
        let summary = match ticked.as_slice() {
            [] if chosen_format == Format::Markdown => {
                "Tick the pages to export. Ticking a page ticks the pages filed under it.".to_owned()
            }
            [row] if chosen_format == Format::Markdown => {
                format!(
                    "Exports {} as one Markdown file, its attached files in an assets folder beside it.",
                    kastalia_domain::namespace::display(&row.title)
                )
            }
            rows if chosen_format == Format::Markdown => format!(
                "Exports {} pages as a folder of Markdown files: pages, journals and assets, as Logseq lays out a graph.",
                rows.len()
            ),
            [] => "Tick the pages to export. Ticking a page ticks the pages filed under it.".to_owned(),
            [row] => format!(
                "Exports {} with its {} as paragraphs, nested blocks indented, with its formulas, drawings, diagrams and attachments.",
                kastalia_domain::namespace::display(&row.title),
                blocks(row.blocks)
            ),
            rows => format!(
                "Exports {} pages with {} into one PDF, each page followed by the pages filed under it.",
                rows.len(),
                blocks(rows.iter().map(|row| row.blocks).sum())
            ),
        };
        v_stack()
            .gap_2()
            .text_size(ui(14.))
            .child(h_stack().child(div().flex_1().child(section("Pages"))).child(bulk("export-all", "Select All", true)).child(bulk(
                "export-none",
                "Clear",
                false,
            )))
            .child(Input::new(&self.export.search).small())
            .child(list)
            .child(div().text_size(ui(12.)).text_color(palette.muted).child(summary))
            .child(section("Format"))
            .child(
                h_stack()
                    .gap_2()
                    .child(format("export-pdf", "PDF", Format::Pdf))
                    .child(format("export-pdf-a", "PDF/A-2b", Format::PdfA))
                    .child(format("export-markdown", "Markdown", Format::Markdown))
                    .child(div().text_size(ui(12.)).text_color(palette.faint).child(match chosen_format {
                        Format::Pdf => "For reading and printing.",
                        Format::PdfA => "For archiving: fonts embedded, colours fixed.",
                        Format::Markdown => "For Logseq, Obsidian and other Markdown apps, with attached files.",
                    })),
            )
            .when_some(self.export.error.clone(), |form, error| {
                form.child(div().text_size(ui(13.)).text_color(palette.danger).child(error))
            })
            .into_any_element()
    }

    /// The ticked pages in tree order, then the ticked journals, each with its depth below the
    /// other ticked pages.
    fn exported_pages(&self) -> Vec<(NodeId, usize)> {
        let hierarchy = self.derived.hierarchy(&self.workspace);
        let journals: Vec<NodeId> = self.derived.pages(&self.workspace).iter().filter(|row| row.journal).map(|row| row.id).collect();
        ordered(&hierarchy, &journals, &self.export.pages)
    }

    /// Asks where to save the ticked pages, then exports them there. The file is named after the
    /// page the dialog opened on when it is ticked, otherwise after the first page.
    fn choose_export_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pages = self.exported_pages();
        let Some(&(first, _)) = pages.first() else { return };
        let named = self.export.focus.filter(|focus| self.export.pages.contains(focus)).unwrap_or(first);
        let format = self.export.format;
        let title = self.workspace.read(|graph| graph.short_title(named));
        let name = match (format, pages.len()) {
            (Format::Markdown, 1) => file_name(&title, format),
            (Format::Markdown, _) => format!("{} (Markdown)", file_stem(&self.graph_name)),
            _ => file_name(&title, format),
        };
        // A Driven App Has No One to Answer the Save Dialog, So `KASTALIA_DRIVER_SAVE` Names the File.
        #[cfg(feature = "driver")]
        if let Some(path) = std::env::var_os("KASTALIA_DRIVER_SAVE").map(PathBuf::from) {
            match format {
                Format::Pdf => self.export_to(pages, Standard::Pdf, path, window, cx),
                Format::PdfA => self.export_to(pages, Standard::PdfA, path, window, cx),
                Format::Markdown => self.export_markdown(pages, path, window, cx),
            }
            return;
        }
        let chosen = cx.prompt_for_new_path(&system::downloads(), Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else { return };
            this.update_in(cx, |this, window, cx| match format {
                Format::Pdf => this.export_to(pages, Standard::Pdf, path, window, cx),
                Format::PdfA => this.export_to(pages, Standard::PdfA, path, window, cx),
                Format::Markdown => this.export_markdown(pages, path, window, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Writes `pages` as Markdown to `path`: one page as that file with an `assets` folder beside it,
    /// several as a folder at `path` holding `pages`, `journals` and `assets`. Reading the graph runs
    /// here, writing the files in the background.
    fn export_markdown(&mut self, pages: Vec<(NodeId, usize)>, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<NodeId> = pages.iter().map(|(page, _)| *page).collect();
        let (bundle, root) = match ids.as_slice() {
            [page] => {
                let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "Page.md".to_owned());
                let root = path.parent().map(Path::to_path_buf).unwrap_or_default();
                (self.workspace.read(|graph| kastalia_export::markdown::page(graph, *page, &name)), root)
            }
            _ => (self.workspace.read(|graph| kastalia_export::markdown::folder(graph, &ids)), path.clone()),
        };
        let blobs = self.workspace.blob_store();
        self.export.busy = true;
        self.export.error = None;
        cx.notify();
        let written = cx.background_spawn(async move { bundle.and_then(|bundle| bundle.write(&root, blobs.as_ref())) });
        cx.spawn_in(window, async move |this, cx| {
            let written = written.await;
            this.update_in(cx, |this, window, cx| {
                this.export.busy = false;
                match written {
                    Ok(count) => {
                        window.close_dialog(cx);
                        let what = if count == 1 { "1 page".to_owned() } else { format!("{count} pages") };
                        this.inform(format!("Exported {what} as Markdown to {}.", path.display()));
                    }
                    Err(error) => this.export.error = Some(format!("Export failed: {error}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Draws the diagrams of `pages` in the workers, then typesets the PDF in the background,
    /// writes it to `path` and closes the dialog. Only reading the graph and its files runs here.
    fn export_to(&mut self, pages: Vec<(NodeId, usize)>, standard: Standard, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<NodeId> = pages.iter().map(|(page, _)| *page).collect();
        let (sources, snippet_sources) = self.workspace.read(|graph| {
            (kastalia_export::document::diagram_sources_of(graph, &ids), kastalia_export::document::snippet_sources_of(graph, &ids))
        });
        let service = self.diagrams.service();
        let typst = self.snippets.service();
        let theme = crate::diagram::theme(&paper());
        self.export.busy = true;
        self.export.error = None;
        cx.notify();
        let template = self.export_template_path(ids.first().copied());
        let drawing =
            cx.background_spawn(async move { (draw_diagrams(&service, &sources, &theme), check_snippets(&typst, snippet_sources)) });
        cx.spawn_in(window, async move |this, cx| {
            let ((diagrams, undrawn), snippets) = drawing.await;
            let Ok((prepared, title)) = this.update(cx, |this, _| {
                let title = match pages.as_slice() {
                    [(page, _)] => this.workspace.read(|graph| graph.display_title(*page)),
                    pages => format!("{} pages", pages.len()),
                };
                // Only the Document Is Written Here; Its Images Are Read in the Background.
                let prepared = this.workspace.read(|graph| Prepared::without_images(graph, &pages, &diagrams, &snippets));
                (prepared.map(|prepared| (prepared, this.workspace.blob_store())), title)
            }) else {
                return;
            };
            let target = path.clone();
            let written = cx
                .background_spawn(async move {
                    let template = match template? {
                        Some(path) => Template::load(&path).map_err(|error| error.to_string())?,
                        None => Template::default(),
                    };
                    let (prepared, blobs) = prepared.map_err(|error| error.to_string())?;
                    let pdf = Exporter::new().export(&prepared.read_images(blobs.as_ref()), &template, standard);
                    std::fs::write(&target, pdf.map_err(|error| error.to_string())?).map_err(|error| error.to_string())
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.export.busy = false;
                match written {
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
            Route::Page(_) | Route::Block(_) => self.shown_page(),
            Route::Journals => self.derived.journals(&self.workspace).first().copied(),
            _ => None,
        }
    }

    /// Where the template for exporting `page` is: the page's own choice in Page Settings, else the
    /// one chosen in Settings, or `None` for the built-in one. The template is read from disk at
    /// each export, so edits apply at once.
    fn export_template_path(&self, page: Option<NodeId>) -> Result<Option<PathBuf>, String> {
        let own = page.and_then(|page| self.page_export_template(page));
        let name = match own.as_deref() {
            Some(kastalia_domain::layout::BUILT_IN_TEMPLATE) => return Ok(None),
            Some(name) => name,
            None => match &self.settings.export_template {
                Some(name) => name.as_str(),
                None => return Ok(None),
            },
        };
        let found =
            self.templates_dir().and_then(|dir| kastalia_export::template::discover(&dir).into_iter().find(|(found, _)| found == name));
        let Some((_, path)) = found else {
            return Err(format!("the export template {name} is no longer in the templates folder; choose another in Settings"));
        };
        Ok(Some(path))
    }

    /// The export template `page` chose for itself, if any.
    pub(crate) fn page_export_template(&self, page: NodeId) -> Option<String> {
        self.workspace.read(|graph| {
            let property = graph.node(page)?.properties.get(kastalia_domain::layout::EXPORT_TEMPLATE)?;
            Some(property.value.trim().to_owned()).filter(|name| !name.is_empty())
        })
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

/// The dialog's page list. Without a query: the named pages as their tree, every branch open, then
/// the journals. With one: every page whose full title holds it, ignoring case, flat.
fn listed<'a>(pages: &'a [PageRow], hierarchy: &Hierarchy, query: &str) -> Vec<Listed<'a>> {
    let query = query.trim().to_lowercase();
    if !query.is_empty() {
        return pages
            .iter()
            .filter(|row| row.title.to_lowercase().contains(&query))
            .map(|row| Listed { row, depth: 0, shown: &row.title })
            .collect();
    }
    let by_id: std::collections::HashMap<NodeId, &PageRow> = pages.iter().map(|row| (row.id, row)).collect();
    let tree = hierarchy.rows(|_| true).into_iter().filter_map(|(page, depth)| {
        let row = *by_id.get(&page)?;
        let shown = if depth == 0 { &row.title } else { &row.short };
        Some(Listed { row, depth, shown })
    });
    let journals = pages.iter().filter(|row| row.journal).map(|row| Listed { row, depth: 0, shown: &row.title });
    tree.chain(journals).collect()
}

/// `page` and every page filed under it, `page` first.
fn branch(hierarchy: &Hierarchy, page: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack = vec![page];
    while let Some(next) = stack.pop() {
        if out.contains(&next) {
            continue;
        }
        out.push(next);
        stack.extend(hierarchy.children_of(next).iter().rev());
    }
    out
}

/// Ticks `page` and its branch, or unticks them when `page` is ticked.
fn toggle(pages: &mut HashSet<NodeId>, hierarchy: &Hierarchy, page: NodeId) {
    let ticked = pages.contains(&page);
    for page in branch(hierarchy, page) {
        if ticked {
            pages.remove(&page);
        } else {
            pages.insert(page);
        }
    }
}

/// The ticked pages in tree order, then the ticked `journals`, each with the number of ticked
/// pages above it in the tree: 0 for a page whose parent is not exported.
fn ordered(hierarchy: &Hierarchy, journals: &[NodeId], ticked: &HashSet<NodeId>) -> Vec<(NodeId, usize)> {
    let mut out = Vec::new();
    // Each Entry Carries How Many Ticked Pages Sit Above It.
    let mut stack: Vec<(NodeId, usize)> = hierarchy.roots.iter().rev().map(|root| (*root, 0)).collect();
    let mut seen = HashSet::new();
    while let Some((page, above)) = stack.pop() {
        if !seen.insert(page) {
            continue;
        }
        let chosen = ticked.contains(&page);
        if chosen {
            out.push((page, above));
        }
        let below = above + usize::from(chosen);
        stack.extend(hierarchy.children_of(page).iter().rev().map(|child| (*child, below)));
    }
    out.extend(journals.iter().filter(|journal| ticked.contains(journal)).map(|journal| (*journal, 0)));
    out
}

fn blocks(count: usize) -> String {
    if count == 1 { "1 block".to_owned() } else { format!("{count} blocks") }
}

/// Draws each D2 source through the workers for print, with labels outlined, one worker per core;
/// a source that does not draw is left out, to be printed as code, and counted.
/// The Typst snippets among `sources` that typeset in the sandbox within its limits, so the export
/// may run them; the rest print as their source.
fn check_snippets(service: &kastalia_math::snippet::Snippets, sources: Vec<String>) -> kastalia_export::Snippets {
    sources
        .into_iter()
        .filter(|source| {
            let request = kastalia_math::snippet::Request {
                source: source.clone(),
                size: crate::theme::TEXT_SIZE,
                scale: 1.,
                ink: [0, 0, 0, 255],
            };
            let typeset = service.get(&request).is_ok();
            if !typeset {
                tracing::warn!(%source, "a Typst snippet does not typeset, so the export prints its source");
            }
            typeset
        })
        .collect()
}

fn draw_diagrams(service: &kastalia_diagram::Diagrams, sources: &[String], theme: &kastalia_diagram::Theme) -> (Diagrams, usize) {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let drawn: Vec<_> = std::thread::scope(|scope| {
        let lanes: Vec<_> = (0..cores.min(sources.len()))
            .map(|lane| {
                scope.spawn(move || {
                    sources
                        .iter()
                        .skip(lane)
                        .step_by(cores)
                        .map(|source| (source, service.svg(source, theme).and_then(|svg| kastalia_diagram::outlined(&svg))))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        lanes.into_iter().flat_map(|lane| lane.join().unwrap_or_default()).collect()
    });
    let mut diagrams = Diagrams::new();
    for (source, result) in drawn {
        match result {
            Ok((svg, width)) => {
                diagrams.insert(source.clone(), Diagram { svg, width });
            }
            Err(error) => tracing::warn!(%error, "cannot draw a diagram for export"),
        }
    }
    // The Sources Are Distinct, So Any Not Drawn Failed, Including Those of a Lane That Panicked.
    let undrawn = sources.len() - diagrams.len();
    (diagrams, undrawn)
}

/// A file name for `title`: its characters that file systems refuse replaced, then the format's
/// extension.
fn file_name(title: &str, format: Format) -> String {
    let stem = file_stem(title);
    match format {
        Format::Pdf => format!("{stem}.pdf"),
        Format::PdfA => format!("{stem} (PDF-A).pdf"),
        Format::Markdown => format!("{stem}.md"),
    }
}

/// `title` with the characters that file systems refuse replaced, never empty.
pub(crate) fn file_stem(title: &str) -> String {
    let safe: String = title
        .chars()
        .map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '-' } else { c })
        .collect();
    match safe.trim().trim_matches('.') {
        "" => "Page".to_owned(),
        stem => stem.to_owned(),
    }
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

    /// Projects > Acme > Q1, Projects > Beta, a flat page Rust and one journal.
    fn tree() -> (kastalia_domain::Graph, Vec<PageRow>, [NodeId; 5]) {
        use kastalia_domain::{Graph, Node, namespace};
        let mut graph = Graph::default();
        let ids = [(); 5].map(|_| NodeId::generate());
        let titles = ["Projects", "Acme", "Q1", "Beta", "Rust"];
        let parents = [None, Some(0), Some(1), Some(0), None];
        let mut rows = Vec::new();
        for (index, title) in titles.iter().enumerate() {
            let mut node = Node::page(*title, None);
            if let Some(parent) = parents[index] {
                node.properties.insert(namespace::PARENT.into(), namespace::parent_property(ids[parent]));
            }
            graph.nodes.insert(ids[index], node);
            rows.push(PageRow { id: ids[index], ..row(title, false) });
        }
        for row in &mut rows {
            row.title = graph.page_title(row.id);
            row.short = graph.short_title(row.id);
        }
        rows.push(row("Dec 13th, 2026", true));
        (graph, rows, ids)
    }

    #[::core::prelude::v1::test]
    fn the_page_list_is_the_tree_then_journals_and_a_query_lists_flat() {
        let (graph, rows, _) = tree();
        let hierarchy = graph.hierarchy();
        let all = listed(&rows, &hierarchy, "");
        let shown: Vec<(&str, usize)> = all.iter().map(|listed| (listed.shown, listed.depth)).collect();
        assert_eq!(shown, [("Projects", 0), ("Acme", 1), ("Q1", 2), ("Beta", 1), ("Rust", 0), ("Dec 13th, 2026", 0)]);
        let found = listed(&rows, &hierarchy, " acme ");
        assert_eq!(found.iter().map(|listed| listed.shown).collect::<Vec<_>>(), ["Projects/Acme", "Projects/Acme/Q1"]);
        assert!(listed(&rows, &hierarchy, "nothing").is_empty());
    }

    #[::core::prelude::v1::test]
    fn ticking_a_page_ticks_its_branch_and_exports_follow_the_tree() {
        let (graph, rows, [projects, acme, q1, beta, rust]) = tree();
        let hierarchy = graph.hierarchy();
        let journal = rows.last().unwrap().id;
        let mut ticked: HashSet<NodeId> = branch(&hierarchy, acme).into_iter().collect();
        assert_eq!(ticked, HashSet::from([acme, q1]));
        assert_eq!(ordered(&hierarchy, &[journal], &ticked), [(acme, 0), (q1, 1)]);
        toggle(&mut ticked, &hierarchy, projects);
        ticked.insert(rust);
        ticked.insert(journal);
        assert_eq!(ordered(&hierarchy, &[journal], &ticked), [(projects, 0), (acme, 1), (q1, 2), (beta, 1), (rust, 0), (journal, 0)]);
        toggle(&mut ticked, &hierarchy, acme);
        assert_eq!(ordered(&hierarchy, &[journal], &ticked), [(projects, 0), (beta, 1), (rust, 0), (journal, 0)]);
    }

    #[::core::prelude::v1::test]
    fn file_names_are_safe_on_every_platform() {
        assert_eq!(file_name("Dec 13th, 2026", Format::Pdf), "Dec 13th, 2026.pdf");
        assert_eq!(file_name("a/b: c?", Format::PdfA), "a-b- c- (PDF-A).pdf");
        assert_eq!(file_name(" .. ", Format::Pdf), "Page.pdf");
        assert_eq!(file_name("Plans", Format::Markdown), "Plans.md");
    }
}
