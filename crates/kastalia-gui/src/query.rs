/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Query blocks: a ```` ```query ```` fence shows the live results of the query it holds.
//
// At rest the block is a panel: a head naming the view and how many results it found, then the
// results. A list or tasks query shows the real blocks, grouped by page (or by the query's group),
// each editable in place with its open children, as linked references are. A table shows a row per
// result and a column per field; a header click sorts by that column until the sort is reset, the
// title opens the block, the page opens the page, and a property cell is edited in place.
//
// While the block is edited, the query is in the code box, highlighted by the query language's own
// lexer in the theme's syntax colours, with every problem underlined on its span (hover for the
// message and hint) and the results following below as it is typed. `#`, `[[` and a field name
// suggest tags, pages and the graph's property keys.
//
// Results come from SQLite as of the last saved edit. Each block's answer is kept until the graph
// changes (a new revision), the query text changes or the day turns, and only blocks on screen ask
// for one, so a page full of queries costs nothing until it is drawn.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::time::Instant;

// Third Party Imports
use gpui_kit::base::input::{
    Diagnostic, DiagnosticSeverity, EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, InputHighlighterFactory,
    Position,
};
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState, Rope};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Caret, Outliner, key};
use crate::components::{Card, HoverTools, h_stack, icon, page_name, v_stack, whole_name};
use crate::theme::{line_px, mono_family, text_px, ui};
use kastalia_domain::markup::{self, normalize};
use kastalia_domain::query::{self, Class, Expect, Field, Problem, Statement, View};
use kastalia_domain::task::{Day, Priority, Status};
use kastalia_domain::{Kind, NodeId, Property, PropertyKind, SetProperty};
use kastalia_runtime::{QueryResults, QueryRow, QueryScope};

/* === Constants === */

/// How many result rows show before Show More.
const PAGE_ROWS: usize = 100;

/// How many answers are kept between frames.
const CACHE_LIMIT: usize = 128;

/// The most suggestions the completion list shows.
const SUGGESTIONS: usize = 10;

/* === Macros === */

/* === Type Aliases === */

/// The property keys, and the revision they were read at unless some of its edits were not stored yet.
type Keys = (Option<u64>, Rc<Vec<String>>);

/* === Structs === */

/// The answers of the query blocks drawn lately, each table's sort and rows shown, and what is being
/// edited of them.
pub struct Queries {
    answers: RefCell<HashMap<NodeId, Rc<Answer>>>,
    keys: RefCell<Option<Keys>>,
    /// A table's sort chosen by a header click: the column and whether descending.
    sorts: RefCell<HashMap<NodeId, (usize, bool)>>,
    shown: RefCell<HashMap<NodeId, usize>>,

    /// The edited query's completion list.
    pub(crate) suggest: Option<Suggest>,

    /// The field a table cell is edited in, and the cell while one is.
    pub(crate) cell: Entity<InputState>,
    editing: Option<CellEdit>,
}

/// What a query block's text asks for and what it found.
pub struct Answer {
    body: String,
    /// The graph's revision, unless some of its edits were not stored yet.
    revision: Option<u64>,
    today: Day,
    pub statement: Statement,
    pub problems: Vec<Problem>,
    pub results: Result<QueryResults, String>,
    pub millis: f64,
}

/// The completion list of the query being edited: what it replaces in the code box and its rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggest {
    pub range: Range<usize>,
    pub items: Vec<Suggestion>,
    pub selected: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub label: String,
    pub insert: String,
    pub hint: &'static str,
}

/// The table cell being edited: the query block, the row's node and the property key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellEdit {
    pub block: NodeId,
    pub node: NodeId,
    pub key: String,
}

/// Highlights a query by its lexer, with a field told from a value by the words around it.
#[derive(Default)]
struct QueryHighlighter {
    classes: Vec<(Range<usize>, Class)>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Queries {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            answers: RefCell::default(),
            keys: RefCell::default(),
            sorts: RefCell::default(),
            shown: RefCell::default(),
            suggest: None,
            cell: cx.new(|cx| InputState::new(window, cx)),
            editing: None,
        }
    }

    /// The answer last computed for `block`, if any, without running anything.
    pub fn cached(&self, block: NodeId) -> Option<Rc<Answer>> {
        self.answers.borrow().get(&block).cloned()
    }

    /// Whether any query block was drawn lately.
    pub fn any(&self) -> bool {
        !self.answers.borrow().is_empty()
    }
}

impl InputHighlighter for QueryHighlighter {
    fn language(&self) -> SharedString {
        query::LANGUAGE.into()
    }

    fn update(&mut self, _: Option<InputEdit>, text: &Rope, _: bool, _: &mut Window, _: &mut Context<EditorState>) {
        // A Query Is a Few Lines, So It Is Lexed Whole on Every Change.
        self.classes = query::highlights(&text.to_string());
    }

    fn styles(&self, range: &Range<usize>, resolver: &dyn HighlightStyleResolver) -> Vec<(Range<usize>, HighlightStyle)> {
        let mut out = Vec::new();
        let mut at = range.start;
        for (span, class) in &self.classes {
            if span.end <= range.start || span.start >= range.end {
                continue;
            }
            let start = span.start.max(range.start);
            let end = span.end.min(range.end);
            if start > at {
                out.push((at..start, HighlightStyle::default()));
            }
            out.push((start..end, resolver.style(capture(*class)).unwrap_or_default()));
            at = end;
        }
        if at < range.end {
            out.push((at..range.end, HighlightStyle::default()));
        }
        out
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

impl Outliner {
    /// The answer for the query block `block` holding `body`: kept while the graph, the text and the
    /// day stay the same, run again otherwise.
    pub(crate) fn query_answer(&self, block: NodeId, body: &str) -> Rc<Answer> {
        // The Database Answers, So Until the Latest Edit Is Stored the Last Answer Stays.
        let settled = self.workspace.is_settled();
        let revision = settled.then(|| self.workspace.revision());
        let scope = QueryScope::now();
        let today = scope.context.today;
        if let Some(answer) = self.queries.answers.borrow().get(&block)
            && answer.body == body
            && (!settled || answer.revision == revision)
            && answer.today == today
        {
            return answer.clone();
        }
        let started = Instant::now();
        let parsed = query::parse(body);
        let mut problems = parsed.problems;
        problems.extend(query::check(&parsed.statement, &self.property_keys()));
        problems.sort_by_key(|problem| problem.span.start);
        let page = self.workspace.read(|graph| graph.page_of(block));
        let results = self
            .workspace
            .run_query(&parsed.statement, QueryScope { page, block: Some(block), ..scope })
            .map_err(|error| error.to_string());
        let answer = Rc::new(Answer {
            body: body.to_owned(),
            revision,
            today,
            statement: parsed.statement,
            problems,
            results,
            millis: started.elapsed().as_secs_f64() * 1_000.,
        });
        let mut answers = self.queries.answers.borrow_mut();
        if answers.len() >= CACHE_LIMIT {
            answers.clear();
        }
        answers.insert(block, answer.clone());
        answer
    }

    /// The graph's property keys, read once per stored revision.
    fn property_keys(&self) -> Rc<Vec<String>> {
        let settled = self.workspace.is_settled();
        let revision = settled.then(|| self.workspace.revision());
        if let Some((at, keys)) = self.queries.keys.borrow().as_ref()
            && (!settled || *at == revision)
        {
            return keys.clone();
        }
        let keys = Rc::new(self.workspace.property_keys().unwrap_or_default());
        self.queries.keys.replace(Some((revision, keys.clone())));
        keys
    }

    /// Whether the query block `host` shows `block` among its results or their children.
    pub(crate) fn query_shows(&self, host: NodeId, block: NodeId) -> bool {
        let Some(answer) = self.queries.cached(host) else { return false };
        let Ok(results) = &answer.results else { return false };
        self.workspace.read(|graph| results.rows.iter().any(|row| graph.is_within(block, row.id)))
    }

    /// Follows the query being edited: problems underlined, suggestions offered.
    pub(crate) fn query_changed(&mut self, cx: &mut Context<Self>) {
        let (body, cursor) = {
            let code = self.code_box.editor.read(cx);
            (code.value().to_string(), code.cursor())
        };
        let parsed = query::parse(&body);
        let mut problems = parsed.problems;
        problems.extend(query::check(&parsed.statement, &self.property_keys()));
        let rope = Rope::from(body.as_str());
        self.code_box.editor.update(cx, |code, cx| {
            if let Some(diagnostics) = code.diagnostics_mut() {
                diagnostics.reset(&rope);
                for problem in &problems {
                    let message = match &problem.hint {
                        Some(hint) => format!("{} {hint}", problem.message),
                        None => problem.message.clone(),
                    };
                    let severity = if problem.warning { DiagnosticSeverity::Warning } else { DiagnosticSeverity::Error };
                    let span = widen(&body, problem.span.clone());
                    diagnostics
                        .push(Diagnostic::new(position(&body, span.start)..position(&body, span.end), message).with_severity(severity));
                }
            }
            cx.notify();
        });
        self.follow_query_suggest(&body, cursor);
    }

    /// Opens, filters or closes the completion list for the caret at `cursor` in `body`.
    fn follow_query_suggest(&mut self, body: &str, cursor: usize) {
        let items: (Range<usize>, Vec<Suggestion>) = match query::expect(body, cursor) {
            Expect::Tag(range) => {
                let typed = normalize(&body[range.clone()]);
                let mut tags: Vec<(String, usize)> =
                    self.derived.tags(&self.workspace).iter().filter(|(tag, _)| normalize(tag).contains(&typed)).cloned().collect();
                tags.sort_by_key(|(tag, count)| (!normalize(tag).starts_with(&typed), std::cmp::Reverse(*count)));
                let items = tags
                    .into_iter()
                    .take(SUGGESTIONS)
                    .map(|(tag, _)| Suggestion {
                        insert: markup::tag_markup(&tag),
                        label: tag,
                        hint: "Tag",
                    })
                    .collect();
                // The `#` Is Replaced Too, So a Multi-Word Tag Is Written With Its Brackets.
                (range.start.saturating_sub(1)..range.end, items)
            }
            Expect::Page(range) => {
                let typed = &body[range.clone()];
                let items = self.workspace.read(|graph| {
                    self.workspace
                        .index()
                        .complete(graph, typed, SUGGESTIONS)
                        .into_iter()
                        .filter(|page| graph.node(*page).is_some())
                        .map(|page| {
                            let title = graph.page_title(page);
                            Suggestion {
                                insert: format!("{title}]]"),
                                label: title,
                                hint: "Page",
                            }
                        })
                        .collect()
                });
                let end = if body[range.end..].starts_with("]]") { range.end + 2 } else { range.end };
                (range.start..end, items)
            }
            Expect::Word(range) => {
                let typed = body[range.clone()].to_lowercase();
                let keys = self.property_keys();
                let words =
                    query::vocabulary().map(|word| (word.to_owned(), "Keyword")).chain(keys.iter().map(|key| (key.clone(), "Property")));
                let mut items: Vec<Suggestion> = words
                    .filter(|(word, _)| word.to_lowercase().starts_with(&typed) && word.to_lowercase() != typed)
                    .map(|(word, hint)| Suggestion { label: word.clone(), insert: word, hint })
                    .collect();
                items.sort_by_key(|item| (item.hint == "Keyword", item.label.len()));
                items.dedup_by(|a, b| a.label == b.label);
                items.truncate(SUGGESTIONS);
                (range, items)
            }
            Expect::Nothing => (0..0, Vec::new()),
        };
        let (range, items) = items;
        if items.is_empty() {
            self.queries.suggest = None;
            return;
        }
        let selected = match &self.queries.suggest {
            Some(open) if open.range.start == range.start => open.selected.min(items.len() - 1),
            _ => 0,
        };
        self.queries.suggest = Some(Suggest { range, items, selected });
    }

    /// Keys the completion list takes before the code box: Up, Down, Enter, Tab and Escape. True
    /// when the list took the key.
    pub(crate) fn query_suggest_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(open) = &mut self.queries.suggest else { return false };
        let count = open.items.len();
        match key {
            "up" => open.selected = (open.selected + count - 1) % count,
            "down" => open.selected = (open.selected + 1) % count,
            "enter" | "tab" => {
                let index = open.selected;
                self.pick_query_suggest(index, window, cx);
            }
            "escape" => self.queries.suggest = None,
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Writes the suggestion at `index` over what it completes.
    fn pick_query_suggest(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.queries.suggest.take() else { return };
        let Some(item) = open.items.get(index) else { return };
        let caret = open.range.start + item.insert.len();
        let text = item.insert.clone();
        self.code_box.editor.update(cx, |code, cx| {
            code.set_selected_range(open.range.clone(), cx);
            code.replace(text, window, cx);
            code.set_selected_range(caret..caret, cx);
        });
        self.queries.suggest = None;
        self.mirror_code(window, cx);
    }

    /// The completion list under the code box.
    pub(crate) fn render_query_suggest(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.queries.suggest.as_ref()?;
        let palette = self.palette;
        let rows = open.items.iter().enumerate().map(|(index, item)| {
            let glyph = match item.hint {
                "Tag" => "hash",
                "Page" => "file-text",
                "Property" => "list",
                _ => "code",
            };
            h_stack()
                .id(("query-suggest", index))
                .gap_2()
                .px_2()
                .py_1()
                .rounded(px(3.))
                .cursor_pointer()
                .when(index == open.selected, |row| row.bg(palette.plate))
                .hover(move |row| row.bg(palette.plate))
                .child(icon(glyph, palette.muted, 13.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(mono_family())
                        .text_size(ui(13.))
                        .text_color(palette.ink)
                        .child(item.label.clone()),
                )
                .child(div().flex_none().text_size(ui(11.)).text_color(palette.faint).child(item.hint))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.pick_query_suggest(index, window, cx);
                    }),
                )
        });
        Some(
            v_stack()
                .id("query-suggestions")
                .w(ui(300.))
                .max_h(px(280.))
                .overflow_y_scroll()
                .p_1()
                .rounded_md()
                .bg(palette.ground)
                .border_1()
                .border_color(palette.rule)
                .shadow_lg()
                .children(rows)
                .into_any_element(),
        )
    }

    /// A query block at rest: its head and results, or the editor's live results under the code.
    pub(crate) fn render_query(&self, id: NodeId, body: &str, editing: bool, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let answer = self.query_answer(id, body);
        let (count, more) = match &answer.results {
            Ok(results) => (results.rows.len(), results.more),
            Err(_) => (0, false),
        };
        let view = match answer.statement.view {
            View::List => "List",
            View::Table => "Table",
            View::Tasks => "Tasks",
        };
        let found = match (count, more) {
            (1, _) => "1 Result".to_owned(),
            (count, true) => format!("{count}+ Results"),
            (count, false) => format!("{count} Results"),
        };
        let head = h_stack()
            .id(("query-head", key(id)))
            .gap_1p5()
            .pb_1()
            .text_size(ui(12.))
            .text_color(palette.faint)
            .when(!editing, |head| head.cursor_text())
            .child(icon(if answer.statement.view == View::Table { "table" } else { "search" }, palette.faint, 12.))
            .child(format!("Query · {view}"))
            .child("·")
            .child(div().text_color(palette.muted).child(found))
            .child(div().ml_auto().font_family(mono_family()).text_size(ui(11.)).child(format!("{:.0} ms", answer.millis.max(1.))))
            .when(!editing, |head| {
                head.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.edit(id, Caret::End, window, cx);
                    }),
                )
            });
        // At Rest Only Errors Show Here; While Editing, the Code Box Underlines Every Problem.
        let errors: Vec<AnyElement> = match editing {
            true => Vec::new(),
            false => answer
                .problems
                .iter()
                .filter(|problem| !problem.warning)
                .map(|problem| {
                    let line = body[..problem.span.start.min(body.len())].matches('\n').count() + 1;
                    let text = match &problem.hint {
                        Some(hint) => format!("Line {line}: {} {hint}", problem.message),
                        None => format!("Line {line}: {}", problem.message),
                    };
                    div().text_size(ui(12.)).text_color(palette.danger).child(text).into_any_element()
                })
                .collect(),
        };
        let body = match &answer.results {
            Err(error) => div().text_size(ui(12.)).text_color(palette.danger).child(error.clone()).into_any_element(),
            Ok(results) if results.rows.is_empty() => {
                div().text_size(text_px(cx)).line_height(line_px(cx)).text_color(palette.faint).child("Nothing Matches").into_any_element()
            }
            Ok(results) => match answer.statement.view {
                View::Table => self.render_query_table(id, &answer, results, cx),
                View::List | View::Tasks => self.render_query_list(id, &answer.statement, results, cx),
            },
        };
        let shown = v_stack()
            .id(("query", key(id)))
            .w_full()
            .my_0p5()
            .px_2()
            .py_1p5()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(palette.rule)
            .bg(palette.plate.opacity(0.35))
            .child(head)
            .children(errors)
            .child(body);
        if editing {
            return shown.into_any_element();
        }
        HoverTools::new(("query-tools", key(id)), shown)
            .edit(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.edit(id, Caret::End, window, cx);
            }))
            .into_any_element()
    }

    /// The results as the real blocks, grouped by page or by the query's group.
    fn render_query_list(&self, id: NodeId, statement: &Statement, results: &QueryResults, cx: &mut Context<Self>) -> AnyElement {
        let shown = self.queries.shown.borrow().get(&id).copied().unwrap_or(PAGE_ROWS);
        let children = statement.view == View::List;
        let grouped = statement.group.is_some();
        // Each Group Is a Run of Rows Sharing a Page, or a Group Heading.
        let groups = self.workspace.read(|graph| {
            let mut groups: Vec<ListGroup> = Vec::new();
            for row in results.rows.iter().take(shown) {
                let (page, title) = match grouped {
                    true => (None, row.group.clone().unwrap_or_else(|| "None".into())),
                    false => (row.page, row.page.map(|page| graph.display_title(page)).unwrap_or_default()),
                };
                if groups.last().is_none_or(|(last, heading, _)| (*last, heading.as_str()) != (page, title.as_str())) {
                    groups.push((page, title, Vec::new()));
                }
                let rows = &mut groups.last_mut().unwrap().2;
                if row.kind == Kind::Page {
                    continue;
                }
                rows.push((row.id, 0));
                if children && !graph.node(row.id).is_some_and(|node| node.collapsed) {
                    rows.extend(graph.visible(row.id).into_iter().map(|(child, depth)| (child, depth + 1)));
                }
            }
            groups
        });
        let hosts = [id];
        v_stack()
            .gap_2()
            .children(groups.into_iter().enumerate().map(|(index, (page, title, rows))| {
                let rows = self.render_rows(rows, &hosts, cx);
                let card = Card::new(SharedString::from(format!("query-{id}-{index}")), title);
                match page {
                    Some(page) => card.on_title(self.opener(page, cx)).children(rows),
                    None => card.children(rows),
                }
            }))
            .children(self.render_show_more(id, results.rows.len(), shown, cx))
            .into_any_element()
    }

    /// Show More, when rows are hidden.
    fn render_show_more(&self, id: NodeId, total: usize, shown: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        (total > shown).then(|| {
            let palette = self.palette;
            div()
                .id(("query-more", key(id)))
                .text_size(ui(12.))
                .text_color(palette.link)
                .cursor_pointer()
                .child(format!("Show More ({} Hidden)", total - shown))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.queries.shown.borrow_mut().insert(id, shown + PAGE_ROWS);
                        cx.notify();
                    }),
                )
                .into_any_element()
        })
    }

    /// The results as a table: sortable headers, a row per result, groups as headings.
    fn render_query_table(&self, id: NodeId, answer: &Answer, results: &QueryResults, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let columns = &results.columns;
        let sort = self.queries.sorts.borrow().get(&id).copied().filter(|(column, _)| *column < columns.len());
        let mut rows: Vec<&QueryRow> = results.rows.iter().collect();
        if let Some((column, descending)) = sort {
            // A Header Sort Keeps the Groups and Orders Rows Within Each.
            rows.sort_by(|a, b| {
                let order = a.group.cmp(&b.group).then_with(|| compare_cells(a.values[column].as_deref(), b.values[column].as_deref()));
                if descending { order.reverse().then_with(|| a.group.cmp(&b.group)) } else { order }
            });
            if answer.statement.group.is_some() {
                rows.sort_by(|a, b| a.group.cmp(&b.group));
            }
        }
        let shown = self.queries.shown.borrow().get(&id).copied().unwrap_or(PAGE_ROWS);
        let width = |field: &Field| if *field == Field::Title { 2. } else { 1. };
        let header = h_stack()
            .w_full()
            .border_b_1()
            .border_color(palette.rule)
            .children(columns.iter().enumerate().map(|(index, column)| {
                let label = column.label.clone().unwrap_or_else(|| column.field.value.label());
                let arrow = match sort {
                    Some((sorted, false)) if sorted == index => " ↑",
                    Some((sorted, true)) if sorted == index => " ↓",
                    _ => "",
                };
                div()
                    .id(("query-col", index))
                    .flex_grow(width(&column.field.value))
                    .flex_basis(px(0.))
                    .min_w_0()
                    .px_1()
                    .py_0p5()
                    .truncate()
                    .text_size(ui(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.muted)
                    .cursor_pointer()
                    .hover(move |cell| cell.text_color(palette.ink))
                    .child(format!("{label}{arrow}"))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            let mut sorts = this.queries.sorts.borrow_mut();
                            // Ascending, Then Descending, Then the Query's Own Order Again.
                            match sorts.get(&id).copied() {
                                Some((sorted, false)) if sorted == index => sorts.insert(id, (index, true)),
                                Some((sorted, true)) if sorted == index => sorts.remove(&id),
                                _ => sorts.insert(id, (index, false)),
                            };
                            cx.notify();
                        }),
                    )
            }))
            .when(sort.is_some(), |header| {
                header.child(
                    div()
                        .id(("query-reset", key(id)))
                        .flex_none()
                        .px_1()
                        .text_size(ui(11.))
                        .text_color(palette.link)
                        .cursor_pointer()
                        .child("Reset Sort")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.queries.sorts.borrow_mut().remove(&id);
                                cx.notify();
                            }),
                        ),
                )
            });
        let mut body: Vec<AnyElement> = Vec::new();
        let mut group: Option<&Option<String>> = None;
        for (index, row) in rows.iter().take(shown).enumerate() {
            if answer.statement.group.is_some() && group != Some(&row.group) {
                group = Some(&row.group);
                body.push(
                    div()
                        .pt_1p5()
                        .pb_0p5()
                        .text_size(ui(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.ink)
                        .child(row.group.clone().unwrap_or_else(|| "None".into()))
                        .into_any_element(),
                );
            }
            let cells = columns.iter().enumerate().map(|(column, spec)| {
                let value = row.values.get(column).cloned().flatten();
                self.render_query_cell(id, row, &spec.field.value, value, width(&spec.field.value), cx)
            });
            body.push(
                h_stack()
                    .id(("query-row", index))
                    .w_full()
                    .border_b_1()
                    .border_color(palette.rule.opacity(0.5))
                    .hover(move |row| row.bg(palette.plate.opacity(0.6)))
                    .children(cells)
                    .into_any_element(),
            );
        }
        v_stack().w_full().child(header).children(body).children(self.render_show_more(id, rows.len(), shown, cx)).into_any_element()
    }

    /// One table cell: the title opens the block, the page opens the page, a property is edited in
    /// place, and the rest only shows.
    fn render_query_cell(
        &self, block: NodeId, row: &QueryRow, field: &Field, value: Option<String>, width: f32, cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.palette;
        let node = row.id;
        let cell = div()
            .id(SharedString::from(format!("query-cell-{node}-{}", field.name())))
            .flex_grow(width)
            .flex_basis(px(0.))
            .min_w_0()
            .px_1()
            .py_0p5()
            .truncate()
            .text_size(ui(13.))
            .line_height(line_px(cx));
        let editing = self
            .queries
            .editing
            .as_ref()
            .is_some_and(|edit| edit.block == block && edit.node == node && Field::Property(edit.key.clone()) == *field);
        if editing {
            return cell.child(Input::new(&self.queries.cell).small().appearance(false)).into_any_element();
        }
        match field {
            Field::Title => {
                let text = value.map(|text| markup::plain(&text)).unwrap_or_default();
                let page = row.kind == Kind::Page;
                cell.text_color(palette.ink)
                    .cursor_pointer()
                    .hover(move |cell| cell.text_color(palette.link))
                    .child(text)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            match page {
                                true if event.modifiers.shift => this.open_aside(node, cx),
                                true => this.open(node, window, cx),
                                false => this.jump_to_block(node, event.modifiers.shift, window, cx),
                            }
                        }),
                    )
                    .into_any_element()
            }
            Field::Page => {
                let page = row.page;
                let title = page.map(|page| self.workspace.read(|graph| graph.display_title(page))).unwrap_or_default();
                let title = SharedString::from(title);
                cell.text_color(palette.link)
                    .cursor_pointer()
                    .when_some(whole_name(&title), |cell, whole| cell.tooltip(whole))
                    .child(page_name(title))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            match (page, event.modifiers.shift) {
                                (Some(page), true) => this.open_aside(page, cx),
                                (Some(page), false) => this.open(page, window, cx),
                                _ => {}
                            }
                        }),
                    )
                    .into_any_element()
            }
            Field::Property(key) => {
                let key = key.clone();
                let shown = value.clone().unwrap_or_default();
                cell.text_color(if value.is_some() { palette.ink } else { palette.faint })
                    .cursor_text()
                    .hover(move |cell| cell.bg(palette.plate))
                    .child(if value.is_some() { shown.clone() } else { "—".to_owned() })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.edit_query_cell(CellEdit { block, node, key: key.clone() }, shown.clone(), window, cx);
                        }),
                    )
                    .into_any_element()
            }
            Field::Namespace | Field::Created | Field::Updated | Field::Tags | Field::Kind => {
                cell.text_color(palette.muted).child(value.unwrap_or_default()).into_any_element()
            }
        }
    }

    /// Starts editing a table cell, its text in the cell's field.
    fn edit_query_cell(&mut self, edit: CellEdit, value: String, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_query_cell(window, cx);
        self.queries.editing = Some(edit);
        self.queries.cell.update(cx, |field, cx| {
            field.set_value(value, window, cx);
            field.focus(window, cx);
        });
        cx.notify();
    }

    /// Follows the cell field: Enter and leaving it write the value, Escape drops it.
    pub(crate) fn on_query_cell(&mut self, _: &Entity<InputState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::PressEnter { .. } | InputEvent::Blur => self.commit_query_cell(window, cx),
            _ => {}
        }
    }

    /// Writes the edited cell as the node's property, typed like the value it replaces; an empty
    /// cell removes the property.
    fn commit_query_cell(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.queries.editing.take() else { return };
        let typed = self.queries.cell.read(cx).value().trim().to_owned();
        let current = self.workspace.read(|graph| graph.node(edit.node).and_then(|node| node.properties.get(&edit.key).cloned()));
        if current.as_ref().map(|property| property.value.as_str()) == Some(typed.as_str()) || (current.is_none() && typed.is_empty()) {
            return cx.notify();
        }
        let value = (!typed.is_empty()).then(|| cell_property(&edit.key, &typed, current.as_ref()));
        let result = self.workspace.apply(SetProperty { node: edit.node, key: edit.key, value });
        self.report(result);
        cx.notify();
    }
}

/* === Public Functions === */

/// The code box's editor for queries, with their highlighter.
pub(crate) fn code_editor(window: &mut Window, cx: &mut App) -> Entity<EditorState> {
    cx.new(|cx| {
        let mut editor = EditorState::new(window, cx).line_number(false).folding(false);
        editor.set_highlighter_factory(highlighter_factory(), cx);
        editor.set_highlighter(query::LANGUAGE, cx);
        editor
    })
}

/// The factory that gives the query code box its highlighter.
pub fn highlighter_factory() -> InputHighlighterFactory {
    Rc::new(|language| (language == query::LANGUAGE).then(|| Box::new(QueryHighlighter::default()) as Box<dyn InputHighlighter>))
}

/* === Private Functions === */

/// The theme capture a highlight class takes its colour from.
fn capture(class: Class) -> &'static str {
    match class {
        Class::Keyword => "keyword",
        Class::Field => "property",
        Class::Value => "string",
        Class::Number => "number",
        Class::Date => "constant",
        Class::Tag => "tag",
        Class::Page => "link_uri",
        Class::Function => "function",
        Class::Operator => "operator",
        Class::Punctuation => "punctuation",
        Class::Comment => "comment",
    }
}

/// The editor position of a byte offset: its line and its character on that line.
fn position(text: &str, offset: usize) -> Position {
    let offset = offset.min(text.len());
    let before = &text[..offset];
    let line = before.matches('\n').count();
    let start = before.rfind('\n').map_or(0, |at| at + 1);
    Position {
        line: u32::try_from(line).unwrap_or(u32::MAX),
        character: u32::try_from(before[start..].chars().count()).unwrap_or(u32::MAX),
    }
}

/// A problem's span, widened to one character when it is empty, so the underline shows.
fn widen(text: &str, span: Range<usize>) -> Range<usize> {
    if !span.is_empty() {
        return span;
    }
    let start = span.start.min(text.len());
    match text[start..].chars().next() {
        Some(c) if c != '\n' => start..start + c.len_utf8(),
        _ => match text[..start].char_indices().next_back() {
            Some((at, _)) => at..start,
            None => start..start,
        },
    }
}

/// Orders two cells: numbers by value, dates and text ignoring case, empty cells last.
fn compare_cells(a: Option<&str>, b: Option<&str>) -> std::cmp::Ordering {
    match (a, b) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (Some(_), None) => std::cmp::Ordering::Less,
        (Some(a), Some(b)) => match (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
            (Ok(a), Ok(b)) => a.total_cmp(&b),
            _ => a.to_lowercase().cmp(&b.to_lowercase()),
        },
    }
}

/// A list-view group: its page (none for a group heading), heading, and rows with their depth.
type ListGroup = (Option<NodeId>, String, Vec<(NodeId, usize)>);

/// The property a typed cell writes: statuses and priorities in their canonical words, and the kind
/// of the value it replaces when the text still reads as that kind.
fn cell_property(key: &str, typed: &str, current: Option<&Property>) -> Property {
    let text = |value: String| Property { kind: PropertyKind::Text, value };
    match key {
        kastalia_domain::task::STATUS => {
            return text(Status::parse(typed).map_or_else(|| typed.to_owned(), |status| status.as_str().to_owned()));
        }
        kastalia_domain::task::PRIORITY => {
            return text(Priority::parse(typed).map_or_else(|| typed.to_owned(), |priority| priority.as_str().to_owned()));
        }
        _ => {}
    }
    // A new value is a date when it reads as one, and text otherwise.
    let kind = current.map_or_else(
        || match Day::parse(typed) {
            Some(_) => PropertyKind::Date,
            None => PropertyKind::Text,
        },
        |property| property.kind,
    );
    let fits = match kind {
        PropertyKind::Number => typed.parse::<f64>().is_ok(),
        PropertyKind::Date => Day::parse(typed).is_some(),
        PropertyKind::Checkbox => matches!(typed, "true" | "false"),
        PropertyKind::Text => true,
        PropertyKind::Node | PropertyKind::Clock => false,
    };
    match fits {
        true => Property { kind, value: typed.to_owned() },
        false if Day::parse(typed).is_some() => Property {
            kind: PropertyKind::Date,
            value: typed.to_owned(),
        },
        false => text(typed.to_owned()),
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn positions_count_lines_and_characters() {
        let text = "table title\nwhere statsu = todo";
        assert_eq!(position(text, 18), Position { line: 1, character: 6 });
        assert_eq!(widen(text, 11..11), 10..11);
        assert_eq!(widen(text, 3..3), 3..4);
    }

    #[::core::prelude::v1::test]
    fn cells_keep_their_kind_and_canonical_words() {
        let date = Property {
            kind: PropertyKind::Date,
            value: "2026-12-01".into(),
        };
        assert_eq!(cell_property("deadline", "2026-12-24", Some(&date)).kind, PropertyKind::Date);
        assert_eq!(cell_property("deadline", "soon", Some(&date)).kind, PropertyKind::Text);
        assert_eq!(cell_property("status", "Now", None).value, "doing");
        assert_eq!(cell_property("priority", "A", None).value, "high");
        assert_eq!(cell_property("due", "2027-01-02", None).kind, PropertyKind::Date);
    }

    #[::core::prelude::v1::test]
    fn cells_sort_numbers_by_value_and_empty_last() {
        let mut cells = vec![Some("10"), None, Some("9"), Some("b"), Some("A")];
        cells.sort_by(|a, b| compare_cells(*a, *b));
        assert_eq!(cells, [Some("9"), Some("10"), Some("A"), Some("b"), None]);
    }

    #[::core::prelude::v1::test]
    fn highlights_cover_the_range_in_order() {
        let highlighter = QueryHighlighter {
            classes: query::highlights("list where a = b"),
        };
        struct Plain;
        impl HighlightStyleResolver for Plain {
            fn style(&self, _: &str) -> Option<HighlightStyle> {
                Some(HighlightStyle {
                    font_weight: Some(FontWeight::BOLD),
                    ..HighlightStyle::default()
                })
            }
        }
        let runs = highlighter.styles(&(2..16), &Plain);
        assert_eq!(runs.first().unwrap().0.start, 2);
        assert_eq!(runs.last().unwrap().0.end, 16);
        assert!(runs.windows(2).all(|pair| pair[0].0.end == pair[1].0.start));
    }
}
