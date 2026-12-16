/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Tasks: a block becomes a task when it has a `status` property. Status, priority, the scheduled and
// deadline dates and the time log are ordinary typed properties, so a task syncs, imports, undoes and
// queries like any other property. Each time log entry is one member of the multi-valued `logbook`
// property, so two devices that each log time keep both entries.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fmt;

// Third Party Imports

// Local Imports
use crate::edits::{PropertyChange, SetProperties};
use crate::error::Error;
use crate::graph::{Graph, Kind, Node, NodeId, Property, PropertyKind};

/* === Constants === */

/// The property that makes a block a task: its [`Status`], as text.
pub const STATUS: &str = "status";

/// A task's [`Priority`], as text.
pub const PRIORITY: &str = "priority";

/// The date a task is planned for.
pub const SCHEDULED: &str = "scheduled";

/// The date a task is due.
pub const DEADLINE: &str = "deadline";

/// The multi-valued property holding a task's time log: one [`Clock`] per member, keyed
/// `logbook/<entry id>`.
pub const LOGBOOK: &str = "logbook";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// One time log entry: when work on a task started, when it stopped (none while the clock runs), and
/// who worked on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clock {
    /// Unix milliseconds.
    pub start: i64,
    /// Unix milliseconds; `None` while the clock runs.
    pub end: Option<i64>,
    /// The principal that started the clock, such as `local` or `agent:mcp`.
    pub principal: String,
}

/// A task as its block's properties describe it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub status: Status,
    pub priority: Option<Priority>,
    /// `YYYY-MM-DD`.
    pub scheduled: Option<String>,
    /// `YYYY-MM-DD`.
    pub deadline: Option<String>,
    /// Time log entries by entry id, oldest first.
    pub clocks: Vec<(String, Clock)>,
}

/* === Enums === */

/// Where a task stands. Logseq's `LATER` and `NOW` read as `Todo` and `Doing`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Status {
    Todo,
    Doing,
    Done,
    Canceled,
}

/// How urgent a task is, from Logseq 2's scale; Logseq's `[#A]`, `[#B]` and `[#C]` read as high,
/// medium and low.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Priority {
    Urgent,
    High,
    Medium,
    Low,
}

/* === Traits === */

/* === Implementations === */

impl Status {
    pub const ALL: [Self; 4] = [Self::Todo, Self::Doing, Self::Done, Self::Canceled];

    /// The canonical property text: `todo`, `doing`, `done` or `canceled`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Todo => "todo",
            Self::Doing => "doing",
            Self::Done => "done",
            Self::Canceled => "canceled",
        }
    }

    /// The label the app shows.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Todo => "Todo",
            Self::Doing => "Doing",
            Self::Done => "Done",
            Self::Canceled => "Canceled",
        }
    }

    /// Reads canonical text and the markers other outliners write, ignoring case: `todo`, `later`,
    /// `doing`, `now`, `in-progress`, `done`, `canceled` and `cancelled`, among others.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text.trim().to_ascii_lowercase().replace([' ', '_'], "-").as_str() {
            "todo" | "later" | "backlog" | "wait" | "waiting" => Self::Todo,
            "doing" | "now" | "in-progress" | "in-review" => Self::Doing,
            "done" => Self::Done,
            "canceled" | "cancelled" => Self::Canceled,
            _ => return None,
        })
    }

    /// Whether the task is finished, done or not.
    pub const fn closed(self) -> bool {
        matches!(self, Self::Done | Self::Canceled)
    }

    /// The status a click on the task's marker moves to: Todo, Doing, Done, and back to Todo.
    pub const fn next(self) -> Self {
        match self {
            Self::Todo => Self::Doing,
            Self::Doing => Self::Done,
            Self::Done | Self::Canceled => Self::Todo,
        }
    }

    /// The step the cycle shortcut takes from `status`: a plain block becomes a Todo, then Doing, then
    /// Done, then a plain block again.
    pub const fn cycle(status: Option<Self>) -> Option<Self> {
        match status {
            None => Some(Self::Todo),
            Some(Self::Todo) => Some(Self::Doing),
            Some(Self::Doing) => Some(Self::Done),
            Some(Self::Done | Self::Canceled) => None,
        }
    }
}

impl fmt::Display for Status {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl Priority {
    pub const ALL: [Self; 4] = [Self::Urgent, Self::High, Self::Medium, Self::Low];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Urgent => "urgent",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Urgent => "Urgent",
            Self::High => "High",
            Self::Medium => "Medium",
            Self::Low => "Low",
        }
    }

    /// Reads canonical text and Logseq's letters `a`, `b` and `c`, ignoring case.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text.trim().to_ascii_lowercase().as_str() {
            "urgent" => Self::Urgent,
            "high" | "a" => Self::High,
            "medium" | "b" => Self::Medium,
            "low" | "c" => Self::Low,
            _ => return None,
        })
    }
}

impl fmt::Display for Priority {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl Clock {
    /// A clock started at `start` by `principal`, still running.
    pub fn started(start: i64, principal: impl Into<String>) -> Self {
        Self {
            start,
            end: None,
            principal: principal.into(),
        }
    }

    /// The canonical property text: `<start>/<end> <principal>` in Unix milliseconds, with nothing
    /// after the slash while the clock runs, such as `1765638000000/1765639800000 local`.
    pub fn to_text(&self) -> String {
        let end = self.end.map(|end| end.to_string()).unwrap_or_default();
        format!("{}/{end} {}", self.start, self.principal)
    }

    /// Reads [`Clock::to_text`]'s form.
    pub fn parse(text: &str) -> Option<Self> {
        let (span, principal) = text.trim().split_once(' ').unwrap_or((text.trim(), ""));
        let (start, end) = span.split_once('/')?;
        let start = start.parse().ok()?;
        let end = match end {
            "" => None,
            end => Some(end.parse().ok()?),
        };
        Some(Self {
            start,
            end,
            principal: principal.trim().to_owned(),
        })
    }

    /// The entry as a typed property value.
    pub fn to_property(&self) -> Property {
        Property {
            kind: PropertyKind::Clock,
            value: self.to_text(),
        }
    }

    /// How long the entry lasted, or has lasted by `now` while it runs, in milliseconds; never negative.
    pub fn duration(&self, now: i64) -> i64 {
        (self.end.unwrap_or(now) - self.start).max(0)
    }

    pub const fn running(&self) -> bool {
        self.end.is_none()
    }
}

impl Task {
    /// The task `node` is, when it has a status.
    pub fn of(node: &Node) -> Option<Self> {
        if node.kind != Kind::Block {
            return None;
        }
        let status = Status::parse(&node.properties.get(STATUS)?.value)?;
        let text = |key: &str| node.properties.get(key).map(|property| property.value.trim().to_owned()).filter(|value| !value.is_empty());
        let mut clocks: Vec<(String, Clock)> = node
            .properties
            .range(format!("{LOGBOOK}/")..)
            .take_while(|(key, _)| key.starts_with(&format!("{LOGBOOK}/")))
            .filter_map(|(key, property)| Some((key[LOGBOOK.len() + 1..].to_owned(), Clock::parse(&property.value)?)))
            .collect();
        clocks.sort_by(|left, right| (left.1.start, &left.0).cmp(&(right.1.start, &right.0)));
        Some(Self {
            status,
            priority: text(PRIORITY).as_deref().and_then(Priority::parse),
            scheduled: text(SCHEDULED),
            deadline: text(DEADLINE),
            clocks,
        })
    }

    /// The running clock, if any.
    pub fn running(&self) -> Option<&Clock> {
        self.clocks.iter().map(|(_, clock)| clock).find(|clock| clock.running())
    }

    /// The time logged on the task by `now`, the running clock included, in milliseconds.
    pub fn total(&self, now: i64) -> i64 {
        self.clocks.iter().map(|(_, clock)| clock.duration(now)).sum()
    }
}

impl Graph {
    /// Every live task, in page order and then outline order, leaving out tasks inside templates.
    pub fn tasks(&self) -> Vec<(NodeId, Task)> {
        let mut out = Vec::new();
        for page in self.pages().into_iter().filter(|page| !self.in_template(*page)) {
            self.collect_tasks(page, &mut out);
        }
        out
    }

    fn collect_tasks(&self, id: NodeId, out: &mut Vec<(NodeId, Task)>) {
        let Some(node) = self.node(id) else { return };
        for &child in &node.children {
            // A Template's Subtree Holds No Real Tasks; Its Ancestors Were Already Checked on the Way Down.
            if self.node(child).is_some_and(|node| node.properties.contains_key(crate::template::TEMPLATE)) {
                continue;
            }
            if let Some(task) = self.node(child).and_then(Task::of) {
                out.push((child, task));
            }
            self.collect_tasks(child, out);
        }
    }
}

/* === Public Functions === */

/// The edit that moves `node` to `status`, or makes it a plain block again with `None`, as one undoable
/// step. Entering Doing starts a clock for `principal` under the new entry id `entry`; leaving Doing
/// stops every running clock at `now`. Removing the status keeps the time log and the dates.
pub fn set_status(
    graph: &Graph, node: NodeId, status: Option<Status>, now: i64, principal: &str, entry: NodeId,
) -> Result<SetProperties, Error> {
    let block = graph.require(node)?;
    if block.kind != Kind::Block {
        return Err(Error::NotABlock(node));
    }
    let task = Task::of(block);
    let before = task.as_ref().map(|task| task.status);
    let mut changes = vec![PropertyChange {
        key: STATUS.to_owned(),
        value: status.map(|status| Property {
            kind: PropertyKind::Text,
            value: status.as_str().to_owned(),
        }),
    }];
    if status != Some(Status::Doing) {
        for (id, clock) in task.iter().flat_map(|task| &task.clocks).filter(|(_, clock)| clock.running()) {
            changes.push(PropertyChange {
                key: format!("{LOGBOOK}/{id}"),
                value: Some(
                    Clock {
                        end: Some(now.max(clock.start)),
                        ..clock.clone()
                    }
                    .to_property(),
                ),
            });
        }
    } else if before != Some(Status::Doing) || task.as_ref().is_some_and(|task| task.running().is_none()) {
        changes.push(PropertyChange {
            key: format!("{LOGBOOK}/{entry}"),
            value: Some(Clock::started(now, principal).to_property()),
        });
    }
    Ok(SetProperties { node, changes })
}

/// The edit that sets or clears a task's priority.
pub fn set_priority(node: NodeId, priority: Option<Priority>) -> SetProperties {
    let value = priority.map(|priority| Property {
        kind: PropertyKind::Text,
        value: priority.as_str().to_owned(),
    });
    SetProperties {
        node,
        changes: vec![PropertyChange { key: PRIORITY.to_owned(), value }],
    }
}

/// The edit that sets or clears a task date, `scheduled` or `deadline`, given as `YYYY-MM-DD`.
pub fn set_date(node: NodeId, key: &str, date: Option<&str>) -> SetProperties {
    let value = date.map(|date| Property {
        kind: PropertyKind::Date,
        value: date.trim().to_owned(),
    });
    SetProperties {
        node,
        changes: vec![PropertyChange { key: key.to_owned(), value }],
    }
}

/// Splits a leading task marker off block text, as typed or imported: `TODO buy milk` gives
/// `(Todo, "buy milk")`. Markers are upper case words followed by a space, as Logseq writes them.
pub fn strip_marker(text: &str) -> Option<(Status, &str)> {
    let (word, rest) = text.split_once(' ')?;
    if word.is_empty() || !word.bytes().all(|byte| byte.is_ascii_uppercase() || byte == b'-') {
        return None;
    }
    Some((Status::parse(word)?, rest.trim_start()))
}

/// A duration as the app shows it: `0:42`, `1:05:09`, rounded down to the second, hours unbounded.
pub fn format_duration(ms: i64) -> String {
    let seconds = ms.max(0) / 1000;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edits::Edit;

    fn graph() -> Graph {
        let mut graph = Graph::default();
        graph.nodes.insert(
            NodeId(1),
            Node {
                children: vec![NodeId(2)],
                ..Node::page("Work", None)
            },
        );
        graph.nodes.insert(NodeId(2), Node::block(NodeId(1), "write the report"));
        graph
    }

    fn apply(graph: &mut Graph, edit: SetProperties) {
        Edit::from(edit).commit_to(graph).unwrap();
    }

    #[test]
    fn doing_starts_a_clock_and_done_stops_it() {
        let mut graph = graph();
        let todo = set_status(&graph, NodeId(2), Some(Status::Todo), 1_000, "local", NodeId(10)).unwrap();
        assert_eq!(todo.changes.len(), 1);
        apply(&mut graph, todo);

        let edit = set_status(&graph, NodeId(2), Some(Status::Doing), 2_000, "local", NodeId(11)).unwrap();
        apply(&mut graph, edit);
        let task = Task::of(graph.node(NodeId(2)).unwrap()).unwrap();
        assert_eq!(task.status, Status::Doing);
        assert_eq!(task.running(), Some(&Clock::started(2_000, "local")));
        assert_eq!(task.total(5_000), 3_000);

        // Doing Again Keeps the Clock It Has.
        assert_eq!(set_status(&graph, NodeId(2), Some(Status::Doing), 3_000, "local", NodeId(12)).unwrap().changes.len(), 1);

        let edit = set_status(&graph, NodeId(2), Some(Status::Done), 62_000, "local", NodeId(13)).unwrap();
        apply(&mut graph, edit);
        let task = Task::of(graph.node(NodeId(2)).unwrap()).unwrap();
        assert_eq!(task.status, Status::Done);
        assert!(task.running().is_none());
        assert_eq!(task.total(1_000_000), 60_000);
        assert_eq!(task.clocks[0].0, NodeId(11).to_string());
    }

    #[test]
    fn removing_the_status_stops_the_clock_and_keeps_the_log() {
        let mut graph = graph();
        let edit = set_status(&graph, NodeId(2), Some(Status::Doing), 0, "agent:mcp", NodeId(10)).unwrap();
        apply(&mut graph, edit);
        let edit = set_status(&graph, NodeId(2), None, 500, "local", NodeId(11)).unwrap();
        apply(&mut graph, edit);
        let node = graph.node(NodeId(2)).unwrap();
        assert!(Task::of(node).is_none());
        let clock = Clock::parse(&node.properties[&format!("{LOGBOOK}/{}", NodeId(10))].value).unwrap();
        assert_eq!(
            clock,
            Clock {
                start: 0,
                end: Some(500),
                principal: "agent:mcp".into()
            }
        );
    }

    #[test]
    fn statuses_cycle_and_parse_markers() {
        assert_eq!(Status::cycle(None), Some(Status::Todo));
        assert_eq!(Status::cycle(Some(Status::Done)), None);
        assert_eq!(Status::Done.next(), Status::Todo);
        assert_eq!(Status::parse("LATER"), Some(Status::Todo));
        assert_eq!(Status::parse("now"), Some(Status::Doing));
        assert_eq!(Status::parse("CANCELLED"), Some(Status::Canceled));
        assert_eq!(Priority::parse("A"), Some(Priority::High));
        assert_eq!(strip_marker("TODO buy milk"), Some((Status::Todo, "buy milk")));
        assert_eq!(strip_marker("Todo buy milk"), None);
        assert_eq!(strip_marker("TODONE"), None);
    }

    #[test]
    fn clocks_round_trip_and_durations_format() {
        let clock = Clock {
            start: 5,
            end: Some(9),
            principal: "agent:sdk".into(),
        };
        assert_eq!(Clock::parse(&clock.to_text()), Some(clock));
        assert_eq!(Clock::parse("5/ local"), Some(Clock::started(5, "local")));
        assert_eq!(format_duration(42_999), "0:42");
        assert_eq!(format_duration(3_909_000), "1:05:09");
    }

    #[test]
    fn tasks_list_in_outline_order() {
        let mut graph = graph();
        let edit = set_status(&graph, NodeId(2), Some(Status::Todo), 0, "local", NodeId(10)).unwrap();
        apply(&mut graph, edit);
        apply(&mut graph, set_priority(NodeId(2), Some(Priority::High)));
        apply(&mut graph, set_date(NodeId(2), DEADLINE, Some("2026-12-24")));
        let tasks = graph.tasks();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].1.priority, Some(Priority::High));
        assert_eq!(tasks[0].1.deadline.as_deref(), Some("2026-12-24"));
    }
}
