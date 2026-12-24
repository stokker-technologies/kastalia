/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Export dialog. A graph has no single document to print, so File > Export > Page as PDF… and the
// page menu's Export as PDF… open it on the pages as their tree, then the journals, with the open page
// and the pages filed under it ticked; ticking a page ticks its branch. As a website it lists the pages
// that are public, all ticked. It also picks the format, then asks where to save. The export itself is `kastalia_engine::export`, the same call the command line,
// the SDKs and agents make; the PDF's template is the Typst folder's `template.typ`.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashSet;
use std::path::PathBuf;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Selectable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, Route};
use crate::components::{h_stack, icon, label, page_name, v_stack};
use crate::derived::PageRow;
use crate::page_menu::plural;
use crate::system;
use crate::theme::ui;
use kastalia_domain::namespace::Hierarchy;
use kastalia_domain::{NodeId, website};
pub use kastalia_engine::export::Format;
use kastalia_engine::export::{Request, branch};
use kastalia_runtime::LOCAL;

/* === Constants === */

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

/// The Export dialog's fields, kept by the outliner between frames.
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
    /// page and the pages filed under it ticked, or every public page for a website.
    pub(crate) fn open_export(&mut self, page: Option<NodeId>, format: Format, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        let focus = page.or_else(|| self.exported_page());
        let hierarchy = self.derived.hierarchy(&self.workspace);
        self.export.focus = focus;
        self.export.format = format;
        self.tick_export_pages();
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
        if let Some(index) =
            focus.and_then(|page| listed(&pages, &hierarchy, "", format == Format::Website).iter().position(|listed| listed.row.id == page))
        {
            self.export.scroll.scroll_to_item(index.saturating_sub(2));
        }
    }

    /// Redraws the dialog's page list as the search changes.
    pub(crate) fn on_export_search(&mut self, _: &Entity<InputState>, event: &InputEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let InputEvent::Change = event {
            cx.notify();
        }
    }

    /// Ticks what an export in the chosen format starts from: a website's public pages, or the page the
    /// dialog opened on with the pages filed under it.
    fn tick_export_pages(&mut self) {
        self.export.pages = match (self.export.format, self.export.focus) {
            (Format::Website, _) => self.derived.pages(&self.workspace).iter().filter(|row| row.public).map(|row| row.id).collect(),
            (_, Some(page)) => branch(&self.derived.hierarchy(&self.workspace), page).into_iter().collect(),
            (_, None) => HashSet::new(),
        };
    }

    fn render_export(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let outliner = cx.entity().downgrade();
        let query = self.export.search.read(cx).value().to_string();
        let pages = self.derived.pages(&self.workspace);
        let hierarchy = self.derived.hierarchy(&self.workspace);
        let chosen_format = self.export.format;
        let website = chosen_format == Format::Website;
        let rows = listed(&pages, &hierarchy, &query, website);
        let empty = match website && !pages.iter().any(|row| row.public) {
            true => {
                "No page is public yet. Choose Public on Website in a page's menu, or make the whole graph public in Settings > Graphs."
            }
            false => "No page matches.",
        };
        let more = rows.len() > LISTED;
        let ticked: Vec<&PageRow> = pages.iter().filter(|row| self.export.pages.contains(&row.id)).collect();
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
            .when(rows.is_empty(), |list| list.child(div().p_2().text_size(ui(13.)).text_color(palette.faint).child(empty)))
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
                    .child(page_name(kastalia_domain::namespace::display(listed.shown)).flex_1())
                    .child(div().text_size(ui(12.)).text_color(palette.faint).child(blocks(listed.row.blocks)))
                    .on_click(move |_, _, cx| {
                        outliner
                            .update(cx, |this, cx| {
                                let hierarchy = this.derived.hierarchy(&this.workspace);
                                toggle(&mut this.export.pages, &hierarchy, id);
                                if website {
                                    let pages = this.derived.pages(&this.workspace);
                                    pages.iter().filter(|row| !row.public).for_each(|row| {
                                        this.export.pages.remove(&row.id);
                                    });
                                }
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
                            true => {
                                this.derived.pages(&this.workspace).iter().filter(|row| row.public || !website).map(|row| row.id).collect()
                            }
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
                        let was_website = std::mem::replace(&mut this.export.format, target) == Format::Website;
                        if was_website != (target == Format::Website) {
                            this.tick_export_pages();
                        }
                        cx.notify();
                    })
                    .ok();
            })
        };
        let summary = match ticked.as_slice() {
            rows if website => website_summary(rows.len(), pages.iter().filter(|row| row.public).count(), pages.len()),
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
                    .flex_wrap()
                    .gap_2()
                    .child(format("export-pdf", "PDF", Format::Pdf))
                    .child(format("export-pdf-a", "PDF/A-2b", Format::PdfA))
                    .child(format("export-markdown", "Markdown", Format::Markdown))
                    .child(format("export-website", "Website", Format::Website)),
            )
            .child(div().text_size(ui(12.)).text_color(palette.faint).child(match chosen_format {
                Format::Pdf => "For reading and printing.",
                Format::PdfA => "For archiving: fonts embedded, colours fixed.",
                Format::Markdown => "For Logseq, Obsidian and other Markdown apps, with attached files.",
                Format::Website => {
                    "A folder of HTML files for any web host. Exporting to it again removes pages that are no longer public."
                }
            }))
            .when_some(self.export.error.clone(), |form, error| {
                form.child(div().text_size(ui(13.)).text_color(palette.danger).child(error))
            })
            .into_any_element()
    }

    /// Asks where to save the ticked pages, then exports them there. The file is named after the
    /// page the dialog opened on when it is ticked, otherwise after the first page.
    fn choose_export_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hierarchy = self.derived.hierarchy(&self.workspace);
        let rows = self.derived.pages(&self.workspace);
        let tree = hierarchy.rows(|_| true).into_iter().map(|(page, _)| page);
        let journals = rows.iter().filter(|row| row.journal).map(|row| row.id);
        let pages: Vec<NodeId> = tree.chain(journals).filter(|page| self.export.pages.contains(page)).collect();
        let Some(&first) = pages.first() else { return };
        let named = self.export.focus.filter(|focus| pages.contains(focus)).unwrap_or(first);
        let format = self.export.format;
        let title = self.workspace.read(|graph| graph.short_title(named));
        let name = match (format, pages.len()) {
            (Format::Markdown, 2..) => format!("{} (Markdown)", file_stem(&self.graph_name)),
            (Format::Website, _) => format!("{} (Website)", file_stem(&self.graph_name)),
            _ => file_name(&title, format),
        };
        let request = Request {
            pages,
            child_pages: false,
            format,
            title: self.graph_name.clone(),
        };
        // A Driven App Has No One to Answer the Save Dialog, So `KASTALIA_DRIVER_SAVE` Names the File.
        #[cfg(feature = "driver")]
        if let Some(path) = std::env::var_os("KASTALIA_DRIVER_SAVE").map(PathBuf::from) {
            return self.export_to(request, path, window, cx);
        }
        let chosen = cx.prompt_for_new_path(&system::downloads(), Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else { return };
            this.update_in(cx, |this, window, cx| this.export_to(request, path, window, cx)).ok();
        })
        .detach();
    }

    /// Exports to `path` in the background and closes the dialog, or says in it what went wrong.
    fn export_to(&mut self, request: Request, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.service.as_ref().map(|service| service.host.clone()) else { return };
        self.export.busy = true;
        self.export.error = None;
        cx.notify();
        let target = path.clone();
        let exported = cx.background_spawn(async move {
            let export = host.export(LOCAL, request).await?;
            let said = (export.title.clone(), export.problems.join(" "));
            export.write(&target)?;
            Ok::<_, kastalia_engine::Error>(said)
        });
        cx.spawn_in(window, async move |this, cx| {
            let exported = exported.await;
            this.update_in(cx, |this, window, cx| {
                this.export.busy = false;
                match exported {
                    Ok((title, problems)) => {
                        window.close_dialog(cx);
                        this.inform(format!("Exported {title} to {}. {problems}", path.display()).trim_end().to_owned());
                    }
                    Err(error) => this.export.error = Some(format!("Export failed: {error}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Whether websites may show `page`.
    pub(crate) fn is_public(&self, page: NodeId) -> bool {
        self.workspace.read(|graph| graph.is_public(page))
    }

    /// Shows `page` on websites or keeps it off them. The page only holds what differs from the
    /// graph's default.
    pub(crate) fn set_public(&mut self, page: NodeId, public: bool, cx: &mut Context<Self>) {
        let by_default = self.workspace.read(|graph| graph.public_by_default());
        let result = self.workspace.apply(website::set_public(page, (public != by_default).then_some(public)));
        if self.report(result).is_some() {
            self.inform(if public { "Public: exported websites show this page" } else { "Private: exported websites leave this page out" });
        }
        cx.notify();
    }

    /// Makes the open graph's pages public or private unless they say otherwise.
    pub(crate) fn set_public_by_default(&mut self, public: bool, cx: &mut Context<Self>) {
        let result = self.workspace.set_public_by_default(public);
        self.report(result);
        cx.notify();
    }

    /// The page the dialog starts on: the open page, or today's journal on the journals stream.
    fn exported_page(&self) -> Option<NodeId> {
        match self.route {
            Route::Page(_) | Route::Block(_) => self.shown_page(),
            Route::Journals => self.derived.journals(&self.workspace).first().copied(),
            _ => None,
        }
    }

    /// The export template `page` chose for itself, if any.
    pub(crate) fn page_export_template(&self, page: NodeId) -> Option<String> {
        self.workspace.read(|graph| {
            let property = graph.node(page)?.properties.get(kastalia_domain::layout::EXPORT_TEMPLATE)?;
            Some(property.value.trim().to_owned()).filter(|name| !name.is_empty())
        })
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// The dialog's page list. Without a query: the named pages as their tree, every branch open, then
/// the journals. With one: every page whose full title holds it, ignoring case, flat. With `public`,
/// only public pages, each under the nearest public page above it.
fn listed<'a>(pages: &'a [PageRow], hierarchy: &Hierarchy, query: &str, public: bool) -> Vec<Listed<'a>> {
    let pages = pages.iter().filter(move |row| row.public || !public);
    let query = query.trim().to_lowercase();
    if !query.is_empty() {
        return pages
            .filter(|row| row.title.to_lowercase().contains(&query))
            .map(|row| Listed { row, depth: 0, shown: &row.title })
            .collect();
    }
    let by_id: std::collections::HashMap<NodeId, &PageRow> = pages.clone().map(|row| (row.id, row)).collect();
    let mut above: Vec<usize> = Vec::new();
    let tree = hierarchy.rows(|_| true).into_iter().filter_map(|(page, depth)| {
        while above.last().is_some_and(|last| *last >= depth) {
            above.pop();
        }
        let row = *by_id.get(&page)?;
        let shown = if above.is_empty() { &row.title } else { &row.short };
        above.push(depth);
        Some(Listed { row, depth: above.len() - 1, shown })
    });
    let journals = pages.filter(|row| row.journal).map(|row| Listed { row, depth: 0, shown: &row.title });
    tree.chain(journals).collect()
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

/// What a website export of `ticked` pages holds, out of the `public` ones among all `pages`.
fn website_summary(ticked: usize, public: usize, pages: usize) -> String {
    let exported = format!("Exports {ticked} of {}.", plural(public, "public page"));
    match pages - public {
        0 => exported,
        1 => format!("{exported} 1 page is private and never exported."),
        private => format!("{exported} {private} pages are private and never exported."),
    }
}

fn blocks(count: usize) -> String {
    if count == 1 { "1 block".to_owned() } else { format!("{count} blocks") }
}

/// A file name for `title`: its characters that file systems refuse replaced, then the format's
/// extension.
fn file_name(title: &str, format: Format) -> String {
    let stem = file_stem(title);
    match format {
        Format::Pdf => format!("{stem}.pdf"),
        Format::PdfA => format!("{stem} (PDF-A).pdf"),
        Format::Markdown => format!("{stem}.md"),
        Format::Website => stem,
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
        let all = listed(&rows, &hierarchy, "", false);
        let shown: Vec<(&str, usize)> = all.iter().map(|listed| (listed.shown, listed.depth)).collect();
        assert_eq!(shown, [("Projects", 0), ("Acme", 1), ("Q1", 2), ("Beta", 1), ("Rust", 0), ("Dec 13th, 2026", 0)]);
        let found = listed(&rows, &hierarchy, " acme ", false);
        assert_eq!(found.iter().map(|listed| listed.shown).collect::<Vec<_>>(), ["Projects/Acme", "Projects/Acme/Q1"]);
        assert!(listed(&rows, &hierarchy, "nothing", false).is_empty());
    }

    #[::core::prelude::v1::test]
    fn a_website_lists_public_pages_under_the_nearest_public_one() {
        let (graph, mut rows, [projects, _, q1, beta, _]) = tree();
        let hierarchy = graph.hierarchy();
        for row in &mut rows {
            row.public = [projects, q1, beta].contains(&row.id);
        }
        let shown = |rows: &[PageRow]| -> Vec<(String, usize)> {
            listed(rows, &hierarchy, "", true).iter().map(|listed| (listed.shown.to_owned(), listed.depth)).collect()
        };
        assert_eq!(shown(&rows), [("Projects".to_owned(), 0), ("Q1".to_owned(), 1), ("Beta".to_owned(), 1)]);
        rows.iter_mut().filter(|row| row.id == projects).for_each(|row| row.public = false);
        assert_eq!(shown(&rows), [("Projects/Acme/Q1".to_owned(), 0), ("Projects/Beta".to_owned(), 0)]);
        assert!(listed(&rows, &hierarchy, "acme", true).iter().all(|listed| listed.row.id == q1));
    }

    #[::core::prelude::v1::test]
    fn the_website_summary_counts_one_page_as_one() {
        assert_eq!(website_summary(1, 1, 2), "Exports 1 of 1 public page. 1 page is private and never exported.");
        assert_eq!(website_summary(2, 3, 28), "Exports 2 of 3 public pages. 25 pages are private and never exported.");
        assert_eq!(website_summary(3, 3, 3), "Exports 3 of 3 public pages.");
    }

    #[::core::prelude::v1::test]
    fn ticking_a_page_ticks_its_branch() {
        let (graph, _, [projects, acme, q1, beta, _]) = tree();
        let hierarchy = graph.hierarchy();
        let mut ticked: HashSet<NodeId> = branch(&hierarchy, acme).into_iter().collect();
        assert_eq!(ticked, HashSet::from([acme, q1]));
        toggle(&mut ticked, &hierarchy, projects);
        assert_eq!(ticked, HashSet::from([projects, acme, q1, beta]));
        toggle(&mut ticked, &hierarchy, acme);
        assert_eq!(ticked, HashSet::from([projects, beta]));
    }

    #[::core::prelude::v1::test]
    fn file_names_are_safe_on_every_platform() {
        assert_eq!(file_name("Dec 13th, 2026", Format::Pdf), "Dec 13th, 2026.pdf");
        assert_eq!(file_name("a/b: c?", Format::PdfA), "a-b- c- (PDF-A).pdf");
        assert_eq!(file_name(" .. ", Format::Pdf), "Page.pdf");
        assert_eq!(file_name("Plans", Format::Markdown), "Plans.md");
    }
}
