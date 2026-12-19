/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Tasks in the outline: the status marker before a task's text, which a click moves on and a
// right-click offers every status, priority and date from; the chips after it for priority, dates and
// the time log; the time log list a click on the clock opens; typed markers such as `TODO `; and the
// Tasks view. Every change is one edit from `kastalia_domain::task`, so undo takes back a status
// together with the clock it started or stopped.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

// Third Party Imports
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use time::OffsetDateTime;

// Local Imports
use crate::app::{Outliner, key};
use crate::components::{h_stack, icon, label, v_stack};
use crate::page::column;
use crate::theme::{MONO, Palette, line_px, ui};
use crate::views::{empty, heading};
use kastalia_domain::NodeId;
use kastalia_domain::task::{self, Clock, DEADLINE, Priority, SCHEDULED, Status, Task, format_duration};
use kastalia_runtime::workspace::LOCAL;

/* === Constants === */

/// How often a running clock on screen repaints.
const TICK: Duration = Duration::from_secs(1);

/* === Macros === */

/* === Type Aliases === */

type Handler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A task in the Tasks view: its block, and the page it is on with that page's title.
type Listed = (NodeId, Option<(NodeId, String)>);

/* === Structs === */

/// The task view state: which time logs are open, which statuses the Tasks view lists, and whether a
/// running clock was drawn, so the ticker repaints only while one is on screen.
#[derive(Default)]
pub struct Tasks {
    pub(crate) logbooks: HashSet<NodeId>,
    pub(crate) filter: Filter,
    pub(crate) ticking: Cell<bool>,
}

/// The status marker of a task: an outline for Todo, a dot for Doing, a check for Done and a slash for
/// Canceled.
#[derive(IntoElement)]
pub struct TaskMarker {
    id: ElementId,
    status: Status,
    on_click: Option<Handler>,
}

/// A small chip after a task's text: an icon and a caption, optionally tinted and clickable.
#[derive(IntoElement)]
pub struct TaskChip {
    id: ElementId,
    icon: &'static str,
    text: SharedString,
    color: Option<Hsla>,
    on_click: Option<Handler>,
}

/* === Enums === */

/// Which tasks the Tasks view lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    /// Doing and Todo.
    #[default]
    Open,
    Only(Status),
    All,
}

/* === Traits === */

/* === Implementations === */

impl Filter {
    const ALL: [Self; 6] = [
        Self::Open,
        Self::Only(Status::Doing),
        Self::Only(Status::Todo),
        Self::Only(Status::Done),
        Self::Only(Status::Canceled),
        Self::All,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Only(status) => status.label(),
            Self::All => "All",
        }
    }

    fn admits(self, status: Status) -> bool {
        match self {
            Self::Open => !status.closed(),
            Self::Only(only) => status == only,
            Self::All => true,
        }
    }
}

impl TaskMarker {
    pub fn new(id: impl Into<ElementId>, status: Status) -> Self {
        Self { id: id.into(), status, on_click: None }
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for TaskMarker {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::get(cx);
        let (name, color) = marker(self.status, &palette);
        div()
            .id(self.id)
            .h(line_px(cx))
            .pr_1p5()
            .flex()
            .items_center()
            .flex_shrink_0()
            .cursor_pointer()
            .child(icon(name, color, 16.))
            .when_some(self.on_click, |marker, handler| {
                marker.on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    handler(event, window, cx);
                })
            })
    }
}

impl TaskChip {
    pub fn new(id: impl Into<ElementId>, icon: &'static str, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon,
            text: text.into(),
            color: None,
            on_click: None,
        }
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for TaskChip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::get(cx);
        let color = self.color.unwrap_or(palette.muted);
        h_stack()
            .id(self.id)
            .gap_1()
            .px_1p5()
            .rounded_md()
            .bg(palette.plate)
            .text_size(ui(12.))
            .text_color(color)
            .child(icon(self.icon, color, 12.))
            .child(div().font_family(MONO).child(self.text))
            .when_some(self.on_click, |chip, handler| {
                chip.cursor_pointer().on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    handler(event, window, cx);
                })
            })
    }
}

impl Outliner {
    /// Moves `block` to `status`, or makes it a plain block with `None`, starting or stopping its clock.
    pub(crate) fn set_task_status(&mut self, block: NodeId, status: Option<Status>, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing == Some(block) {
            self.commit_text(window, cx);
        }
        let edit = self
            .workspace
            .read(|graph| task::set_status(graph, block, status, now_ms(), LOCAL, NodeId::generate(), &today_text()).map_err(Into::into));
        let result = match self.report(edit) {
            Some(edit) => self.workspace.apply(edit),
            None => return,
        };
        self.report(result);
        cx.notify();
    }

    /// The cycle shortcut on the edited block: a plain block becomes a Todo, then Doing, then Done, then
    /// a plain block again. Inside a fence it writes a new line, as Ctrl+Enter does in every fence.
    pub(crate) fn cycle_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block) = self.editing else { return };
        if self.in_fence(cx) {
            crate::code::new_line(window, cx);
            return;
        }
        let status = self.workspace.read(|graph| graph.node(block).and_then(Task::of).map(|task| task.status));
        self.set_task_status(block, Status::cycle(status), window, cx);
    }

    /// A click on a task's marker: Todo, Doing, Done, and back to Todo.
    pub(crate) fn advance_task(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let status = self.workspace.read(|graph| graph.node(block).and_then(Task::of).map(|task| task.status));
        if let Some(status) = status {
            self.set_task_status(block, Some(status.next()), window, cx);
        }
    }

    pub(crate) fn set_task_priority(&mut self, block: NodeId, priority: Option<Priority>, cx: &mut Context<Self>) {
        let result = self.workspace.apply(task::set_priority(block, priority));
        self.report(result);
        cx.notify();
    }

    /// Sets the `scheduled` or `deadline` date `days` from today, or clears it with `None`.
    pub(crate) fn set_task_date(&mut self, block: NodeId, key: &str, days: Option<i64>, cx: &mut Context<Self>) {
        let date = days.map(|days| {
            let date = kastalia_runtime::journal::today() + time::Duration::days(days);
            format!("{:04}-{:02}-{:02}", date.year(), u8::from(date.month()), date.day())
        });
        let result = self.workspace.apply(task::set_date(block, key, date.as_deref()));
        self.report(result);
        cx.notify();
    }

    /// Makes a task repeat, or stop repeating with `None`. A repeating task without a date is
    /// scheduled for today, since a repeat moves its dates on.
    pub(crate) fn set_task_repeat(&mut self, block: NodeId, repeat: Option<task::Repeat>, cx: &mut Context<Self>) {
        let undated = self
            .workspace
            .read(|graph| graph.node(block).and_then(Task::of).is_some_and(|task| task.scheduled.is_none() && task.deadline.is_none()));
        let mut edit = task::set_repeat(block, repeat);
        if repeat.is_some() && undated {
            edit.changes.extend(task::set_date(block, SCHEDULED, Some(&today_text())).changes);
        }
        let result = self.workspace.apply(edit);
        self.report(result);
        cx.notify();
    }

    pub(crate) fn toggle_logbook(&mut self, block: NodeId, cx: &mut Context<Self>) {
        if !self.tasks.logbooks.remove(&block) {
            self.tasks.logbooks.insert(block);
        }
        cx.notify();
    }

    /// Turns a marker typed at the start of the edited block, such as `TODO `, into the block's status,
    /// as Logseq does: the marker leaves the text and the block becomes a task in one edit. A block that
    /// already is a task keeps a typed marker as text.
    pub(crate) fn follow_marker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block) = self.editing else { return };
        let value = self.editor.read(cx).value().to_string();
        let Some((status, rest)) = task::strip_marker(&value) else { return };
        if self.workspace.read(|graph| graph.node(block).is_none_or(|node| Task::of(node).is_some())) {
            return;
        }
        let rest = rest.to_owned();
        let edit = self.workspace.read(|graph| {
            task::set_status(graph, block, Some(status), now_ms(), LOCAL, NodeId::generate(), &today_text()).map_err(Into::into)
        });
        if let Some(edit) = self.report(edit) {
            let result = self.workspace.apply(edit);
            self.report(result);
        }
        let caret = rest.len();
        self.editor.update(cx, |editor, cx| {
            editor.set_value(rest, window, cx);
            editor.set_selected_range(caret..caret, cx);
        });
        cx.notify();
    }

    /// The marker before a task's text, with the status, priority and date menu on right-click.
    pub(crate) fn render_task_marker(&self, block: NodeId, status: Status, cx: &mut Context<Self>) -> impl IntoElement {
        let outliner = cx.entity().downgrade();
        div()
            .id(("task-menu", key(block)))
            .child(
                TaskMarker::new(("task", key(block)), status)
                    .on_click(cx.listener(move |this, _, window, cx| this.advance_task(block, window, cx))),
            )
            .context_menu(move |popup, _, _| task_menu(popup, &outliner, block, status))
    }

    /// The chips after a task's text: priority, scheduled and deadline dates, and the logged time, which
    /// ticks while the clock runs and opens the time log on a click. `None` when there is nothing to show.
    pub(crate) fn render_task_chips(&self, block: NodeId, task: &Task, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let palette = self.palette;
        let now = now_ms();
        let running = task.running().is_some();
        if running {
            self.tasks.ticking.set(true);
        }
        let total = task.total(now);
        let today = today_text();
        let mut chips: Vec<AnyElement> = Vec::new();
        if let Some(priority) = task.priority {
            let color = match priority {
                Priority::Urgent | Priority::High => palette.danger,
                Priority::Medium => palette.bronze,
                Priority::Low => palette.muted,
            };
            chips.push(TaskChip::new(("priority", key(block)), "flag", priority.label()).color(color).into_any_element());
        }
        if let Some(date) = &task.scheduled {
            chips.push(TaskChip::new(("scheduled", key(block)), "calendar", date.clone()).into_any_element());
        }
        if let Some(date) = &task.deadline {
            let overdue = !task.status.closed() && date.as_str() < today.as_str();
            let chip = TaskChip::new(("deadline", key(block)), "calendar-clock", date.clone());
            chips.push(if overdue { chip.color(palette.danger) } else { chip }.into_any_element());
        }
        if let Some(repeat) = task.repeat {
            chips.push(TaskChip::new(("repeat", key(block)), "repeat", repeat.label()).into_any_element());
        }
        if !task.clocks.is_empty() {
            let chip = TaskChip::new(("clock", key(block)), "timer", format_duration(total))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_logbook(block, cx)));
            chips.push(if running { chip.color(palette.accent) } else { chip }.into_any_element());
        }
        (!chips.is_empty()).then(|| h_stack().flex_wrap().gap_1p5().pt_0p5().children(chips))
    }

    /// A task's time log, newest first, when it is open.
    pub(crate) fn render_logbook(&self, block: NodeId, task: &Task) -> Option<impl IntoElement> {
        if !self.tasks.logbooks.contains(&block) || task.clocks.is_empty() {
            return None;
        }
        let palette = self.palette;
        let now = now_ms();
        Some(
            v_stack()
                .gap_0p5()
                .pt_1()
                .pb_1()
                .text_size(ui(12.))
                .font_family(MONO)
                .text_color(palette.muted)
                .child(label("Time Log", &palette))
                .children(task.clocks.iter().rev().map(|(_, clock)| {
                    h_stack()
                        .gap_3()
                        .child(div().child(span_text(clock)))
                        .child(div().text_color(palette.ink).child(format_duration(clock.duration(now))))
                        .child(div().text_color(palette.faint).child(clock.principal.clone()))
                })),
        )
    }

    /// The Tasks view: tasks across the graph, filtered by status, each shown as its block so it can be
    /// edited in place, under the page it is on.
    pub(crate) fn render_tasks(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let filter = self.tasks.filter;
        let tasks = self.workspace.read(|graph| {
            let mut tasks: Vec<(Status, Listed)> = graph
                .tasks()
                .into_iter()
                .filter(|(_, task)| filter.admits(task.status))
                .map(|(id, task)| {
                    (
                        task.status,
                        (id, graph.page_of(id).and_then(|page| graph.node(page).is_some().then(|| (page, graph.display_title(page))))),
                    )
                })
                .collect();
            // Doing First, Then Todo, Done and Canceled; Outline Order Within Each.
            tasks.sort_by_key(|(status, _)| match status {
                Status::Doing => 0,
                Status::Todo => 1,
                Status::Done => 2,
                Status::Canceled => 3,
            });
            tasks
        });
        let counts = format!("{} tasks", tasks.len());
        let mut groups: Vec<(Status, Vec<Listed>)> = Vec::new();
        for (status, listed) in tasks {
            match groups.last_mut() {
                Some((last, items)) if *last == status => items.push(listed),
                _ => groups.push((status, vec![listed])),
            }
        }
        column()
            .pt_10()
            .child(heading("Tasks", &counts))
            .child(h_stack().gap_1p5().pb_6().children(Filter::ALL.into_iter().map(|option| {
                let active = option == filter;
                div()
                    .id(SharedString::from(format!("filter-{}", option.label())))
                    .px_2p5()
                    .py_0p5()
                    .rounded_md()
                    .text_size(ui(13.))
                    .cursor_pointer()
                    .when(active, |chip| chip.bg(palette.plate).text_color(palette.ink))
                    .when(!active, |chip| chip.text_color(palette.muted).hover(|chip| chip.bg(palette.plate)))
                    .child(option.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tasks.filter = option;
                        cx.notify();
                    }))
            })))
            .when(groups.is_empty(), |view| {
                view.child(empty("Type TODO at the start of a block, or press Ctrl+Enter while editing one, to make it a task.", &palette))
            })
            .children(groups.into_iter().map(|(status, items)| {
                v_stack().pb_6().child(div().pb_2().child(label(status.label(), &palette))).children(items.into_iter().map(|(id, page)| {
                    v_stack()
                        .pb_1()
                        .when_some(page, |row, (page, title)| {
                            row.child(
                                div()
                                    .id(("task-page", key(id)))
                                    .pl(px(36.))
                                    .text_size(ui(12.))
                                    .text_color(palette.faint)
                                    .cursor_pointer()
                                    .hover(|title| title.text_color(palette.link))
                                    .child(title)
                                    .on_click(self.opener(page, cx)),
                            )
                        })
                        .child(self.render_block(id, 0, cx))
                }))
            }))
    }

    /// Starts the ticker that repaints running clocks once a second while one is on screen.
    pub(crate) fn start_ticker(cx: &mut Context<Self>) -> gpui_kit::Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let alive = this.update(cx, |this, cx| {
                    if this.tasks.ticking.take() {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
    }
}

/* === Public Functions === */

/// The icon and colour of a status marker.
pub fn marker(status: Status, palette: &Palette) -> (&'static str, Hsla) {
    match status {
        Status::Todo => ("circle", palette.muted),
        Status::Doing => ("circle-dot", palette.accent),
        Status::Done => ("circle-check", palette.faint),
        Status::Canceled => ("circle-slash", palette.faint),
    }
}

/// The current time in Unix milliseconds.
pub fn now_ms() -> i64 {
    i64::try_from(OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap_or(i64::MAX)
}

/* === Private Functions === */

fn task_menu(popup: PopupMenu, outliner: &WeakEntity<Outliner>, block: NodeId, current: Status) -> PopupMenu {
    let mut popup = popup.label("Status");
    for status in Status::ALL {
        let outliner = outliner.clone();
        popup = popup.item(PopupMenuItem::new(status.label()).checked(status == current).on_click(move |_, window, cx| {
            outliner.update(cx, |this, cx| this.set_task_status(block, Some(status), window, cx)).ok();
        }));
    }
    popup = popup.separator().label("Priority");
    for priority in Priority::ALL.map(Some).into_iter().chain([None]) {
        let outliner = outliner.clone();
        let name = priority.map_or("No Priority", Priority::label);
        popup = popup.item(PopupMenuItem::new(name).on_click(move |_, _, cx| {
            outliner.update(cx, |this, cx| this.set_task_priority(block, priority, cx)).ok();
        }));
    }
    popup = popup.separator();
    let dates: [(&str, &'static str, Option<i64>); 6] = [
        ("Schedule Today", SCHEDULED, Some(0)),
        ("Schedule Tomorrow", SCHEDULED, Some(1)),
        ("Clear Schedule", SCHEDULED, None),
        ("Deadline Today", DEADLINE, Some(0)),
        ("Deadline Tomorrow", DEADLINE, Some(1)),
        ("Clear Deadline", DEADLINE, None),
    ];
    for (name, date_key, days) in dates {
        let outliner = outliner.clone();
        popup = popup.item(PopupMenuItem::new(name).on_click(move |_, _, cx| {
            outliner.update(cx, |this, cx| this.set_task_date(block, date_key, days, cx)).ok();
        }));
    }
    popup = popup.separator().label("Repeat");
    let repeats = ["+1d", "+1w", "+1m", "+1y"].map(|step| task::Repeat::parse(&format!(".{step}")));
    for repeat in repeats.into_iter().chain([None]) {
        let outliner = outliner.clone();
        let name = repeat.map_or_else(|| "No Repeat".to_owned(), task::Repeat::label);
        popup = popup.item(PopupMenuItem::new(name).on_click(move |_, _, cx| {
            outliner.update(cx, |this, cx| this.set_task_repeat(block, repeat, cx)).ok();
        }));
    }
    let outliner = outliner.clone();
    popup.separator().item(PopupMenuItem::new("Remove Task").on_click(move |_, window, cx| {
        outliner.update(cx, |this, cx| this.set_task_status(block, None, window, cx)).ok();
    }))
}

/// Today as `YYYY-MM-DD` in the local time zone, for comparing with deadlines.
pub(crate) fn today_text() -> String {
    let date = kastalia_runtime::journal::today();
    format!("{:04}-{:02}-{:02}", date.year(), u8::from(date.month()), date.day())
}

/// A time log entry's span in local time, such as `2026-12-13 15:02 – 15:40`, or `– Running`.
fn span_text(clock: &Clock) -> String {
    let offset = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
    let at = |ms: i64| {
        OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
            .map(|time| time.to_offset(offset))
            .unwrap_or(OffsetDateTime::UNIX_EPOCH)
    };
    let start = at(clock.start);
    let head = format!("{:04}-{:02}-{:02} {:02}:{:02}", start.year(), u8::from(start.month()), start.day(), start.hour(), start.minute());
    match clock.end.map(at) {
        None => format!("{head} – Running"),
        Some(end) if end.date() == start.date() => format!("{head} – {:02}:{:02}", end.hour(), end.minute()),
        Some(end) => {
            format!("{head} – {:04}-{:02}-{:02} {:02}:{:02}", end.year(), u8::from(end.month()), end.day(), end.hour(), end.minute())
        }
    }
}

/* === Tests === */
