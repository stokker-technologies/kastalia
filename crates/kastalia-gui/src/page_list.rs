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
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, key};
use crate::components::{LongList, h_stack, icon, label};
use crate::derived::PageRow;
use crate::page::column;
use crate::theme::{MONO, Palette, ui};
use crate::views::heading;
use kastalia_domain::markup::normalize;
use kastalia_domain::{Condition, Query, Sort};

/* === Constants === */

const TITLE_WIDTH: f32 = 240.;

/// The height of a page row.
const PAGE_ROW: f32 = 34.;

/// The window height above and below the page list: the toolbar, heading, filter and column titles.
const RESERVED: f32 = 260.;
const DATE_WIDTH: f32 = 105.;
const COUNT_WIDTH: f32 = 70.;
const ATTRIBUTE_WIDTH: f32 = 110.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The All Pages view's filter line and order.
pub(crate) struct PageList {
    pub filter: Entity<InputState>,
    pub order: Order,
}

/// What All Pages sorts by, and which way.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Order {
    pub sort: Sort,
    pub descending: bool,
}

/// A filter line, read: tags, property conditions and words the title must contain.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Filter {
    pub tags: Vec<String>,
    pub attributes: Vec<Condition>,
    pub words: Vec<String>,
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
            filter: cx.new(|cx| InputState::new(window, cx).placeholder("Filter by #tag, key: value or title")),
            order: Order::default(),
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
    /// Reads a filter line: parts split by commas, each `#tag`, `key: value`, `key:` (has the key) or
    /// title words.
    pub fn parse(text: &str) -> Self {
        let mut filter = Self::default();
        for part in text.split(',').map(str::trim).filter(|part| !part.is_empty()) {
            if let Some(tag) = part.strip_prefix('#') {
                filter.tags.extend(tag.split_whitespace().map(|tag| tag.trim_start_matches('#').to_owned()));
            } else if let Some((key, value)) = part.split_once(':') {
                let (key, value) = (key.trim().to_lowercase(), value.trim());
                if !key.is_empty() {
                    filter.attributes.push(Condition {
                        key,
                        value: (!value.is_empty()).then(|| value.to_owned()),
                    });
                }
            } else {
                filter.words.extend(part.split_whitespace().map(normalize));
            }
        }
        filter
    }

    /// The domain query for the filter's tags and properties, in `order`.
    pub fn query(&self, order: &Order) -> Query {
        Query {
            kind: Some(kastalia_domain::Kind::Page),
            tags: self.tags.clone(),
            attributes: self.attributes.clone(),
            sort: order.sort.clone(),
            descending: order.descending,
            ..Query::default()
        }
    }

    /// Whether a title holds every word.
    pub fn matches(&self, title: &str) -> bool {
        let title = normalize(title);
        self.words.iter().all(|word| title.contains(word.as_str()))
    }

    /// The property keys to show as columns, in filter order.
    pub fn columns(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        self.attributes.iter().filter(|condition| seen.insert(condition.key.clone())).map(|condition| condition.key.clone()).collect()
    }
}

impl Outliner {
    pub(crate) fn render_all_pages(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let (filter, rows) = self.page_rows(cx);
        let total = self.derived.pages(&self.workspace).len();
        let matching = self.derived.listed(&self.workspace, &filter, &self.page_list.order).len();
        let caption = if matching == total { format!("{total} pages") } else { format!("{matching} of {total} pages") };
        let columns = filter.columns();
        column()
            .pt_10()
            .child(heading("All Pages", &caption))
            .child(div().pb_3().child(Input::new(&self.page_list.filter).small().cleanable(true).text_size(ui(13.))))
            .child(
                h_stack()
                    .px_2()
                    .pb_1()
                    .border_b_1()
                    .border_color(palette.rule)
                    .child(self.sort_header("Title", Sort::Label, None, cx).flex_1())
                    .children(
                        columns
                            .iter()
                            .map(|key| self.sort_header(&title_case(key), Sort::Attribute(key.clone()), Some(ATTRIBUTE_WIDTH), cx)),
                    )
                    .child(self.sort_header("Updated", Sort::UpdatedAt, Some(DATE_WIDTH), cx))
                    .child(self.sort_header("Created", Sort::CreatedAt, Some(DATE_WIDTH), cx))
                    .child(div().w(px(COUNT_WIDTH)).child(label("Blocks", &palette)))
                    .child(div().w(px(COUNT_WIDTH)).child(label("References", &palette))),
            )
            // Only the Rows on Screen Are Built: a Graph Can Hold Thousands of Pages.
            .child(
                LongList::new(
                    "all-pages",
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
                .unframed()
                .empty("No page matches the filter."),
            )
    }

    /// The filter line read, and the rows All Pages lists as places in the derived page list: the
    /// namespace tree then the journals with no filter and no sort, else the filtered, sorted pages.
    pub(crate) fn page_rows(&self, cx: &App) -> (Filter, Vec<(usize, Option<Branch>)>) {
        let filter = Filter::parse(&self.page_list.filter.read(cx).value());
        if filter != Filter::default() || self.page_list.order != Order::default() {
            let listed = self.derived.listed(&self.workspace, &filter, &self.page_list.order);
            return (filter, listed.iter().map(|&position| (position, None)).collect());
        }
        let pages = self.derived.pages(&self.workspace);
        let hierarchy = self.derived.hierarchy(&self.workspace);
        let positions = self.derived.positions(&self.workspace);
        let journals = pages.iter().filter(|row| row.journal).map(|row| (row.id, 0));
        let rows = hierarchy
            .rows(|page| self.expanded_pages.contains(&page))
            .into_iter()
            .chain(journals)
            .filter_map(|(id, depth)| {
                let branch = Branch {
                    depth,
                    children: hierarchy.children_of(id).len(),
                    open: self.expanded_pages.contains(&id),
                };
                Some((*positions.get(&id)?, Some(branch)))
            })
            .collect();
        (filter, rows)
    }

    /// A column title that sorts by `sort` when clicked, with an arrow while it does.
    fn sort_header(&self, title: &str, sort: Sort, width: Option<f32>, cx: &mut Context<Self>) -> Stateful<Div> {
        let palette = self.palette;
        let active = self.page_list.order.sort == sort;
        let arrow = if self.page_list.order.descending { "chevron-down" } else { "chevron-up" };
        h_stack()
            .id(SharedString::from(format!("sort-{title}")))
            .when_some(width, |header, width| header.w(px(width)))
            .gap_1()
            .cursor_pointer()
            .child(label(title, &palette))
            .when(active, |header| header.child(icon(arrow, palette.muted, 12.)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.page_list.order.toggle(sort.clone());
                cx.notify();
            }))
    }

    /// One page row; in the tree, `branch` places it under its parent with a fold arrow.
    fn listed_page(
        &self, page: &PageRow, branch: Option<Branch>, columns: &[String], offset: time::UtcOffset, cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.palette;
        let id = page.id;
        let twisty = branch.map(|branch| {
            div().id(("page-fold", key(id))).w(ui(16.)).flex_shrink_0().when(branch.children > 0, |twisty| {
                twisty
                    .cursor_pointer()
                    .child(icon(if branch.open { "chevron-down" } else { "chevron-right" }, palette.muted, 14.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if !this.expanded_pages.remove(&id) {
                            this.expanded_pages.insert(id);
                        }
                        cx.notify();
                    }))
            })
        });
        let title = if branch.is_some() { page.short.clone() } else { page.title.clone() };
        h_stack()
            .id(("page-row", key(id)))
            .px_2()
            .h(ui(PAGE_ROW))
            .border_b_1()
            .border_color(palette.rule)
            .cursor_pointer()
            .hover(|row| row.bg(palette.plate))
            .child(
                h_stack()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .pr_3()
                    .gap_2()
                    .when_some(branch, |cell, branch| cell.pl(ui(18. * branch.depth as f32)))
                    .children(twisty)
                    .child(icon(if page.journal { "calendar-days" } else { "file-text" }, palette.faint, 14.))
                    // The Title Keeps Its Room; Tags That Do Not Fit Are Cut Off Instead.
                    .child(div().flex_none().max_w(px(TITLE_WIDTH)).truncate().child(title))
                    .when_some(branch.filter(|branch| branch.children > 0), |cell, branch| {
                        cell.child(div().flex_none().text_size(ui(12.)).text_color(palette.faint).child(branch.children.to_string()))
                    })
                    .child(
                        h_stack()
                            .min_w_0()
                            .overflow_hidden()
                            .gap_1p5()
                            .children(page.tags.iter().map(|tag| tag_pill(tag, &palette).flex_none())),
                    ),
            )
            .children(columns.iter().map(|key| {
                let value = page.attributes.get(key).cloned().unwrap_or_default();
                div().w(px(ATTRIBUTE_WIDTH)).pr_2().truncate().text_size(ui(13.)).text_color(palette.muted).child(value)
            }))
            .child(date_cell(page.updated_at, offset, &palette))
            .child(date_cell(page.created_at, offset, &palette))
            .child(count_cell(page.blocks, &palette))
            .child(count_cell(page.references, &palette))
            .on_click(self.opener(id, cx))
            .context_menu(self.page_menu(id, cx))
            .into_any_element()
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

fn date_cell(ms: i64, offset: time::UtcOffset, palette: &Palette) -> Div {
    div().w(px(DATE_WIDTH)).font_family(MONO).text_size(ui(12.5)).text_color(palette.muted).child(local_date(ms, offset))
}

fn count_cell(value: usize, palette: &Palette) -> Div {
    div().w(px(COUNT_WIDTH)).font_family(MONO).text_size(ui(12.5)).text_color(palette.muted).child(value.to_string())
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
    fn filters_read_tags_properties_and_words() {
        let filter = Filter::parse("#book #Later, Rating: 5, status:, dune  messiah");
        assert_eq!(filter.tags, ["book", "Later"]);
        assert_eq!(
            filter.attributes,
            [
                Condition {
                    key: "rating".into(),
                    value: Some("5".into())
                },
                Condition { key: "status".into(), value: None }
            ]
        );
        assert_eq!(filter.words, ["dune", "messiah"]);
        assert!(filter.matches("Dune Messiah"));
        assert!(!filter.matches("Dune"));
        assert_eq!(filter.columns(), ["rating", "status"]);
        assert_eq!(Filter::parse("  "), Filter::default());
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
