/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// All Pages: every page with its tags and times, as the namespace tree until a filter or a sort is
// set, then as a flat list. The filter line takes `#tag`, `key: value` and title words, a click on a
// column sorts, and a `key:` in the filter also shows that property as a column, so pages sort by any
// property.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashSet;

// Third Party Imports
use gpui_kit::component::Sizable;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, key};
use crate::components::{Column, Table, TableRow, h_stack, icon};
use crate::derived::PageRow;
use crate::page::column;
use crate::theme::{Palette, mono_family, ui};
use crate::views::heading;
use kastalia_domain::query::{self, Expr, Field, Source, Statement};
use kastalia_domain::{NodeId, Sort};

/* === Constants === */

const TITLE_WIDTH: f32 = 240.;

/// The height of a page row.
const PAGE_ROW: f32 = 34.;

/// The window height above and below the page list: the toolbar, heading, filter and column titles.
const RESERVED: f32 = 260.;
const DATE_WIDTH: f32 = 125.;
const COUNT_WIDTH: f32 = 95.;
const ATTRIBUTE_WIDTH: f32 = 120.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The All Pages view's filter line and order.
pub(crate) struct PageList {
    pub filter: Entity<InputState>,
    pub order: Order,

    /// The pages whose child pages show; the others are folded.
    expanded: HashSet<NodeId>,
}

/// What All Pages sorts by, and which way.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Order {
    pub sort: Sort,
    pub descending: bool,
}

/// A filter line, read as the query language's one-line form: `#tag`, `key: value`, `key:`,
/// `rating >= 4`, title words and any clause, over pages only.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Filter {
    /// The query, or none for an empty line.
    pub statement: Option<Statement>,
    /// The first error in the line, to show under it.
    pub problem: Option<String>,
}

/// Where a page sits in the namespace tree.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Branch {
    depth: usize,
    children: usize,
    open: bool,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl PageList {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            filter: cx.new(|cx| InputState::new(window, cx).placeholder("Filter: #tag, key: value, rating >= 4, title words")),
            order: Order::default(),
            expanded: HashSet::new(),
        }
    }
}

impl Order {
    /// Sorts by `sort`, or reverses the order when it already is.
    pub fn toggle(&mut self, sort: Sort) {
        if self.sort == sort {
            self.descending = !self.descending;
        } else {
            // Times Read Newest First; Names Read A to Z.
            self.descending = matches!(sort, Sort::CreatedAt | Sort::UpdatedAt);
            self.sort = sort;
        }
    }
}

impl Filter {
    /// Reads a filter line; see [`query::filter`]. The query lists pages, journals included.
    pub fn parse(text: &str) -> Self {
        if text.trim().is_empty() {
            return Self::default();
        }
        let parsed = query::filter(text);
        let mut statement = parsed.statement;
        statement.from = Some(match statement.from.take() {
            Some(from) => Expr::And(vec![Expr::Source(Source::Pages), from]),
            None => Expr::Source(Source::Pages),
        });
        let problem = parsed.problems.into_iter().find(|problem| !problem.warning).map(|problem| match problem.hint {
            Some(hint) => format!("{} {hint}", problem.message),
            None => problem.message,
        });
        Self { statement: Some(statement), problem }
    }

    /// The property keys to show as columns, in filter order.
    pub fn columns(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let Some(statement) = &self.statement else { return Vec::new() };
        statement
            .fields()
            .into_iter()
            .chain(statement.sort.iter().map(|key| key.field.clone()))
            .filter_map(|field| match field.value {
                Field::Property(key) => seen.insert(key.clone()).then_some(key),
                _ => None,
            })
            .collect()
    }
}

impl Outliner {
    pub(crate) fn render_all_pages(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (filter, rows) = self.page_rows(cx);
        let total = self.derived.pages(&self.workspace).len();
        let matching = self.derived.listed(&self.workspace, &filter, &self.page_list.order).len();
        let caption = if matching == total { format!("{total} pages") } else { format!("{matching} of {total} pages") };
        let columns = filter.columns();
        column(cx)
            .pt_10()
            .child(heading("All Pages", &caption))
            .child(div().pb_3().child(Input::new(&self.page_list.filter).small().cleanable(true).text_size(ui(13.))))
            .when_some(filter.problem.clone(), |view, problem| {
                view.child(div().pb_3().mt(px(-6.)).text_size(ui(12.)).text_color(self.palette.danger).child(problem))
            })
            // Only the Rows on Screen Are Built: a Graph Can Hold Thousands of Pages.
            .child(
                Table::new(
                    "all-pages",
                    self.page_columns(&columns, cx),
                    rows.len(),
                    PAGE_ROW,
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        let (filter, rows) = this.page_rows(cx);
                        let (pages, columns, offset) = (this.derived.pages(&this.workspace), filter.columns(), local_offset());
                        rows[range]
                            .iter()
                            .map(|&(position, branch)| this.listed_page(&pages[position], branch, &columns, offset, cx))
                            .collect()
                    }),
                )
                .fill_window(RESERVED)
                .empty("No page matches the filter."),
            )
    }

    /// The filter line read, and the rows All Pages lists as places in the derived page list: the
    /// namespace tree then the journals with no filter and no sort, else the filtered, sorted pages.
    pub(crate) fn page_rows(&self, cx: &App) -> (Filter, Vec<(usize, Option<Branch>)>) {
        let filter = Filter::parse(&self.page_list.filter.read(cx).value());
        if filter.statement.is_some() || self.page_list.order != Order::default() {
            let listed = self.derived.listed(&self.workspace, &filter, &self.page_list.order);
            return (filter, listed.iter().map(|&position| (position, None)).collect());
        }
        let pages = self.derived.pages(&self.workspace);
        let hierarchy = self.derived.hierarchy(&self.workspace);
        let positions = self.derived.positions(&self.workspace);
        let journals = pages.iter().filter(|row| row.journal).map(|row| (row.id, 0));
        let rows = hierarchy
            .rows(|page| self.page_list.expanded.contains(&page))
            .into_iter()
            .chain(journals)
            .filter_map(|(id, depth)| {
                let branch = Branch {
                    depth,
                    children: hierarchy.children_of(id).len(),
                    open: self.page_list.expanded.contains(&id),
                };
                Some((*positions.get(&id)?, Some(branch)))
            })
            .collect();
        (filter, rows)
    }

    /// The All Pages columns: the title, a column per property key in the filter, the times and the
    /// counts. A click on a title, time or property column sorts by it.
    fn page_columns(&self, keys: &[String], cx: &mut Context<Self>) -> Vec<Column> {
        let sortable = |column: Column, sort: Sort, cx: &mut Context<Self>| {
            let order = &self.page_list.order;
            column.sorted((order.sort == sort).then_some(order.descending)).on_sort(cx.listener(move |this, _, _, cx| {
                this.page_list.order.toggle(sort.clone());
                cx.notify();
            }))
        };
        let mut columns = vec![sortable(Column::new("Title"), Sort::Label, cx)];
        for key in keys {
            columns.push(sortable(Column::new(title_case(key)).width(ATTRIBUTE_WIDTH), Sort::Attribute(key.clone()), cx));
        }
        columns.push(sortable(Column::new("Updated").width(DATE_WIDTH), Sort::UpdatedAt, cx));
        columns.push(sortable(Column::new("Created").width(DATE_WIDTH), Sort::CreatedAt, cx));
        columns.push(Column::new("Blocks").width(COUNT_WIDTH).end());
        columns.push(Column::new("References").width(COUNT_WIDTH).end());
        columns
    }

    /// One page row; in the tree, `branch` places it under its parent with a fold arrow.
    fn listed_page(
        &self, page: &PageRow, branch: Option<Branch>, columns: &[String], offset: time::UtcOffset, cx: &mut Context<Self>,
    ) -> TableRow {
        let palette = self.palette;
        let id = page.id;
        let twisty = branch.map(|branch| {
            div().id(("page-fold", key(id))).w(ui(16.)).flex_shrink_0().when(branch.children > 0, |twisty| {
                twisty
                    .cursor_pointer()
                    .child(icon(if branch.open { "chevron-down" } else { "chevron-right" }, palette.muted, 14.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if !this.page_list.expanded.remove(&id) {
                            this.page_list.expanded.insert(id);
                        }
                        cx.notify();
                    }))
            })
        });
        let title = kastalia_domain::namespace::display(if branch.is_some() { &page.short } else { &page.title });
        let title = h_stack()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .gap_2()
            .when_some(branch, |cell, branch| cell.pl(ui(18. * branch.depth as f32)))
            .children(twisty)
            .child(icon(if page.journal { "calendar-days" } else { "file-text" }, palette.faint, 14.))
            // The Title Keeps Its Room; Tags That Do Not Fit Are Cut Off Instead.
            .child(div().flex_none().max_w(ui(TITLE_WIDTH)).truncate().child(title))
            .when_some(branch.filter(|branch| branch.children > 0), |cell, branch| {
                cell.child(div().flex_none().text_size(ui(12.)).text_color(palette.faint).child(branch.children.to_string()))
            })
            .child(
                h_stack().min_w_0().overflow_hidden().gap_1p5().children(page.tags.iter().map(|tag| tag_pill(tag, &palette).flex_none())),
            );
        let mut row = TableRow::new(("page-row", key(id))).cell(title);
        for key in columns {
            let value = page.attributes.get(key).cloned().unwrap_or_default();
            row = row.cell(div().min_w_0().truncate().text_size(ui(13.)).text_color(palette.muted).child(value));
        }
        row.cell(mono(local_date(page.updated_at, offset), &palette))
            .cell(mono(local_date(page.created_at, offset), &palette))
            .cell(mono(page.blocks.to_string(), &palette))
            .cell(mono(page.references.to_string(), &palette))
            .on_click(self.opener(id, cx))
            .context_menu(self.page_menu(id, cx))
    }
}

/* === Public Functions === */

/// A small `#tag` label, as page rows and the page header show a page's own tags.
pub(crate) fn tag_pill(tag: &str, palette: &Palette) -> Div {
    div()
        .px_1p5()
        .rounded(px(2.))
        .border_1()
        .border_color(palette.rule)
        .text_size(ui(12.))
        .text_color(palette.bronze)
        .child(format!("#{tag}"))
}

/// The local time zone's offset from UTC, looked up once per list since the lookup reads the system's
/// zone files.
fn local_offset() -> time::UtcOffset {
    time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC)
}

/// Unix milliseconds at `offset`: `Today, HH:MM` for today, else `YYYY-MM-DD`; empty for an
/// unknown time.
fn local_date(ms: i64, offset: time::UtcOffset) -> String {
    if ms <= 0 {
        return String::new();
    }
    let Ok(time) = time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000) else { return String::new() };
    let time = time.to_offset(offset);
    if time.date() == time::OffsetDateTime::now_utc().to_offset(offset).date() {
        return format!("Today, {:02}:{:02}", time.hour(), time.minute());
    }
    format!("{:04}-{:02}-{:02}", time.year(), u8::from(time.month()), time.day())
}

/* === Private Functions === */

/// A muted mono cell value, such as a date or a count.
fn mono(text: String, palette: &Palette) -> Div {
    div().min_w_0().truncate().font_family(mono_family()).text_size(ui(12.5)).text_color(palette.muted).child(text)
}

/// A property key as a column title, such as `Due Date` for `due-date`.
fn title_case(key: &str) -> String {
    key.split(['-', '_', ' '])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map(|first| first.to_uppercase().chain(chars).collect::<String>()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn filters_read_as_queries_over_pages() {
        let filter = Filter::parse("#book #Later, Rating: 5, status:, dune  messiah sort year desc");
        assert_eq!(filter.problem, None);
        let statement = filter.statement.as_ref().unwrap();
        assert_eq!(statement.from, Some(Expr::Source(Source::Pages)));
        assert!(matches!(&statement.filter, Some(Expr::And(terms)) if terms.len() == 6));
        assert_eq!(filter.columns(), ["rating", "status", "year"]);
        assert_eq!(Filter::parse("  "), Filter::default());
        assert!(Filter::parse("rating >").problem.is_some());
    }

    #[::core::prelude::v1::test]
    fn column_titles_are_title_case() {
        assert_eq!(title_case("due-date"), "Due Date");
        assert_eq!(title_case("rating"), "Rating");
    }

    #[::core::prelude::v1::test]
    fn sorting_twice_reverses() {
        let mut list = Order::default();
        list.toggle(Sort::UpdatedAt);
        assert!(list.descending, "times start newest first");
        list.toggle(Sort::UpdatedAt);
        assert!(!list.descending);
        list.toggle(Sort::Label);
        assert!(!list.descending);
    }
}
