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
// property, so two devices that each log time keep both entries. A task with a `repeat` property,
// such as `.+1w`, comes back instead of closing: marking it done moves its dates on and leaves it
// to do, as Logseq's repeaters do.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fmt;

// Third Party Imports

// Local Imports
use crate::edits::{Entry, PropertyChange, SetProperties};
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

/// How a task repeats, as Logseq writes it: `+1w`, `++1w` or `.+1w`; see [`Repeat`].
pub const REPEAT: &str = "repeat";

/// The day a task was done, `YYYY-MM-DD`, set when it enters a done status and cleared when it reopens.
pub const COMPLETED: &str = "completed";

/// The property of the graph's statuses page listing its task statuses, in order, as
/// `To-Do, Next, Waiting, Doing: active, Done: done, Canceled: canceled`; see [`Workflow`].
pub const STATUSES: &str = "statuses";

/// The page holding the graph's task statuses in its `statuses` property: an ordinary page, so the
/// list syncs, undoes and can be read or edited like any other, with one identity in every graph so
/// two devices that both create it end up with one page.
pub const STATUSES_PAGE: NodeId = NodeId(0x0000_0000_0000_7000_8000_7374_6174_7573);

/// The title [`set_workflow`] gives the statuses page when it creates it.
pub const STATUSES_TITLE: &str = "Task Statuses";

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

/// How often a task comes back, and from when its next date counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Repeat {
    pub from: RepeatFrom,
    pub count: u32,
    pub unit: Unit,
}

/// A calendar date, as task dates are written: `YYYY-MM-DD`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Day {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

/// One status of a graph's task workflow: a name of the graph's choosing, such as Waiting, and the
/// built-in [`Status`] it counts as for clocks, filters, reminders and queries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    /// What the `status` property holds: the name in lower case with spaces as hyphens, `waiting`.
    pub key: String,

    /// The name as the graph writes it, `Waiting`.
    pub label: String,

    /// What it counts as: open (To-Do), active (Doing), done or canceled.
    pub category: Status,
}

/// A graph's task statuses in cycle order. Without its own list a graph has To-Do, Doing, Done and
/// Canceled. It always has an open status and a done one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workflow {
    pub states: Vec<State>,
}

/// A task as its block's properties describe it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    /// What the task's status counts as.
    pub status: Status,

    /// The status as the block holds it, such as `waiting`, and its label in the graph's workflow.
    pub state: String,
    pub label: String,

    /// The day it was done, `YYYY-MM-DD`.
    pub completed: Option<String>,

    pub priority: Option<Priority>,
    pub repeat: Option<Repeat>,
    /// `YYYY-MM-DD`.
    pub scheduled: Option<String>,
    /// `YYYY-MM-DD`.
    pub deadline: Option<String>,
    /// Time log entries by entry id, oldest first.
    pub clocks: Vec<(String, Clock)>,
}

/* === Enums === */

/// Where a task stands. Logseq's `LATER` and `NOW` read as To-Do and `Doing`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Status {
    Todo,
    Doing,
    Done,
    Canceled,
}

/// Where a repeating task's next date counts from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatFrom {
    /// `+`: the current date, moved on once.
    Date,
    /// `++`: the current date, moved on until it lies after today.
    Catch,
    /// `.+`: the day it was done.
    Done,
}

/// The step a task repeats by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Day,
    Week,
    Month,
    Year,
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
            Self::Todo => "To-Do",
            Self::Doing => "Doing",
            Self::Done => "Done",
            Self::Canceled => "Canceled",
        }
    }

    /// Reads canonical text and the markers other outliners write, ignoring case: `todo`, `later`,
    /// `doing`, `now`, `in-progress`, `done`, `canceled` and `cancelled`, among others.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text.trim().to_ascii_lowercase().replace([' ', '_'], "-").as_str() {
            "todo" | "to-do" | "later" | "backlog" | "wait" | "waiting" => Self::Todo,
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

    /// The status a click on the task's marker moves to: To-Do, Doing, Done, and back to To-Do.
    pub const fn next(self) -> Self {
        match self {
            Self::Todo => Self::Doing,
            Self::Doing => Self::Done,
            Self::Done | Self::Canceled => Self::Todo,
        }
    }

    /// The step the cycle shortcut takes from `status`: a plain block becomes a To-Do, then Doing, then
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

impl Repeat {
    /// Reads `+1d`, `++2w` or `.+1m`; units are `d`, `w`, `m` and `y`, and `h` reads as a day.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (from, rest) = if let Some(rest) = text.strip_prefix(".+") {
            (RepeatFrom::Done, rest)
        } else if let Some(rest) = text.strip_prefix("++") {
            (RepeatFrom::Catch, rest)
        } else {
            (RepeatFrom::Date, text.strip_prefix('+')?)
        };
        let unit = match rest.chars().last()? {
            'd' | 'h' => Unit::Day,
            'w' => Unit::Week,
            'm' => Unit::Month,
            'y' => Unit::Year,
            _ => return None,
        };
        let count: u32 = rest[..rest.len() - 1].parse().ok().filter(|count| *count > 0)?;
        Some(Self { from, count, unit })
    }

    /// The repeat as written: `.+1w`.
    pub fn to_text(self) -> String {
        let from = match self.from {
            RepeatFrom::Date => "+",
            RepeatFrom::Catch => "++",
            RepeatFrom::Done => ".+",
        };
        let unit = match self.unit {
            Unit::Day => 'd',
            Unit::Week => 'w',
            Unit::Month => 'm',
            Unit::Year => 'y',
        };
        format!("{from}{}{unit}", self.count)
    }

    /// The repeat in words: `Every Day`, `Every 2 Weeks`.
    pub fn label(self) -> String {
        let unit = match self.unit {
            Unit::Day => "Day",
            Unit::Week => "Week",
            Unit::Month => "Month",
            Unit::Year => "Year",
        };
        match self.count {
            1 => format!("Every {unit}"),
            count => format!("Every {count} {unit}s"),
        }
    }

    /// The date after `date` for a task done on `today`.
    pub fn next(self, date: Day, today: Day) -> Day {
        match self.from {
            RepeatFrom::Date => self.step(date),
            RepeatFrom::Done => self.step(today),
            RepeatFrom::Catch => {
                let mut next = self.step(date);
                // Each Step Moves at Least a Day, So This Ends; the Cap Guards Against Absurd Dates.
                for _ in 0..100_000 {
                    if next > today {
                        break;
                    }
                    next = self.step(next);
                }
                next
            }
        }
    }

    fn step(self, date: Day) -> Day {
        let count = i64::from(self.count);
        match self.unit {
            Unit::Day => date.add_days(count),
            Unit::Week => date.add_days(count * 7),
            Unit::Month => date.add_months(count),
            Unit::Year => date.add_months(count * 12),
        }
    }
}

impl Day {
    /// Reads `YYYY-MM-DD`.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.trim().splitn(3, '-');
        let year = parts.next()?.parse().ok()?;
        let month = parts.next()?.parse().ok().filter(|month| (1..=12).contains(month))?;
        let day = parts.next()?.parse().ok().filter(|day| *day >= 1 && *day <= days_in_month(year, month))?;
        Some(Self { year, month, day })
    }

    pub fn to_text(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    pub fn add_days(self, days: i64) -> Self {
        Self::from_ordinal(self.ordinal() + days)
    }

    /// The same day `months` later, or the month's last day when it is shorter.
    pub fn add_months(self, months: i64) -> Self {
        let index = i64::from(self.year) * 12 + i64::from(self.month) - 1 + months;
        let year = i32::try_from(index.div_euclid(12)).unwrap_or(self.year);
        let month = u32::try_from(index.rem_euclid(12)).unwrap_or(0) + 1;
        Self {
            year,
            month,
            day: self.day.min(days_in_month(year, month)),
        }
    }

    /// Days since 1970-01-01.
    pub fn ordinal_days(self) -> i64 {
        self.ordinal()
    }

    /// Days since 1970-01-01, counted on the proleptic Gregorian calendar in 400-year eras.
    fn ordinal(self) -> i64 {
        let year = i64::from(self.year) - i64::from(self.month <= 2);
        let era = year.div_euclid(400);
        let year_of_era = year - era * 400;
        let month = i64::from(self.month);
        let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(self.day) - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        era * 146_097 + day_of_era - 719_468
    }

    fn from_ordinal(days: i64) -> Self {
        let days = days + 719_468;
        let era = days.div_euclid(146_097);
        let day_of_era = days - era * 146_097;
        let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let shifted = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * shifted + 2) / 5 + 1;
        let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
        let year = year_of_era + era * 400 + i64::from(month <= 2);
        Self {
            year: i32::try_from(year).unwrap_or(i32::MAX),
            month: u32::try_from(month).unwrap_or(1),
            day: u32::try_from(day).unwrap_or(1),
        }
    }
}

impl Task {
    /// The task `node` is, when it has a status, read with the built-in statuses. Prefer
    /// [`Graph::task`], which reads the graph's own statuses.
    pub fn of(node: &Node) -> Option<Self> {
        Self::of_in(node, &Workflow::default())
    }

    /// The task `node` is, with statuses read from `workflow`. A status the workflow does not know,
    /// such as one since removed, counts as open and keeps its text.
    pub fn of_in(node: &Node, workflow: &Workflow) -> Option<Self> {
        if node.kind != Kind::Block {
            return None;
        }
        let written = node.properties.get(STATUS)?.value.trim();
        if written.is_empty() {
            return None;
        }
        let (status, state, label) = match workflow.find(written) {
            Some(state) => (state.category, state.key.clone(), state.label.clone()),
            None => (Status::Todo, key_of(written), written.to_owned()),
        };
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
            state,
            label,
            completed: text(COMPLETED),
            priority: text(PRIORITY).as_deref().and_then(Priority::parse),
            repeat: text(REPEAT).as_deref().and_then(Repeat::parse),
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

impl Default for Workflow {
    fn default() -> Self {
        Self::parse("")
    }
}

impl Workflow {
    /// Reads a status list, `To-Do, Next, Waiting, Doing: active, Done: done, Canceled: canceled`: each
    /// name may say what it counts as (`open`, `active`, `done` or `canceled`, or a built-in name);
    /// without one, a built-in name or marker counts as itself and any other name as open. Repeats
    /// are dropped. An empty list is the built-in four; a list with no open or no done status gains
    /// To-Do or Done.
    pub fn parse(text: &str) -> Self {
        let mut states: Vec<State> = Vec::new();
        for item in text.split([',', '\n']) {
            let (name, kind) = match item.split_once(':') {
                Some((name, kind)) => (name.trim(), Some(kind.trim())),
                None => (item.trim(), None),
            };
            if name.is_empty() {
                continue;
            }
            let category = kind
                .and_then(|kind| match kind.to_ascii_lowercase().as_str() {
                    "open" => Some(Status::Todo),
                    "active" => Some(Status::Doing),
                    other => Status::parse(other),
                })
                .or_else(|| Status::parse(name))
                .unwrap_or(Status::Todo);
            // A built-in label, such as `To-Do`, keeps the built-in key, so it names the same tasks.
            let key = match Status::parse(name) {
                Some(status) if key_of(name) == key_of(status.label()) => status.as_str().to_owned(),
                _ => key_of(name),
            };
            if !states.iter().any(|state| state.key == key) {
                states.push(State { key, label: name.to_owned(), category });
            }
        }
        if states.is_empty() {
            states = Status::ALL.iter().map(|status| State::builtin(*status)).collect();
        }
        if !states.iter().any(|state| state.category == Status::Todo) {
            states.insert(0, State::builtin(Status::Todo));
        }
        if !states.iter().any(|state| state.category == Status::Done) {
            states.push(State::builtin(Status::Done));
        }
        Self { states }
    }

    /// The list as [`Workflow::parse`] reads it, naming what each status counts as only where its name
    /// alone would read differently.
    pub fn to_text(&self) -> String {
        self.states
            .iter()
            .map(|state| {
                let implied = Status::parse(&state.label).unwrap_or(Status::Todo);
                match state.category == implied {
                    true => state.label.clone(),
                    false => format!("{}: {}", state.label, category_word(state.category)),
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The status `text` names, by key or label ignoring case; a marker other outliners write, such
    /// as `LATER` or `NOW`, names the first status counting as what it means.
    pub fn find(&self, text: &str) -> Option<&State> {
        let key = key_of(text);
        self.states.iter().find(|state| state.key == key).or_else(|| Status::parse(text).and_then(|status| self.first(status)))
    }

    /// The status marker at the start of `text` and the text after it: an upper-case word naming one
    /// of the workflow's statuses or a marker other outliners write, such as `WAITING ` or `TODO `,
    /// followed by a space.
    pub fn strip_marker<'a>(&self, text: &'a str) -> Option<(&State, &'a str)> {
        let (word, rest) = text.split_once(' ')?;
        if word.is_empty() || !word.bytes().all(|byte| byte.is_ascii_uppercase() || byte == b'-' || byte == b'_') {
            return None;
        }
        Some((self.find(word)?, rest.trim_start()))
    }

    /// The first status that counts as `status`.
    pub fn first(&self, status: Status) -> Option<&State> {
        self.states.iter().find(|state| state.category == status)
    }

    /// The status a click on a task's marker moves to: the next one in the list, passing over
    /// canceled ones, and from the last back to the first.
    pub fn next(&self, current: &str) -> &State {
        let cycle: Vec<&State> = self.states.iter().filter(|state| state.category != Status::Canceled).collect();
        let at = self.find(current).and_then(|found| cycle.iter().position(|state| state.key == found.key));
        match at {
            Some(at) => cycle[(at + 1) % cycle.len()],
            None => cycle[0],
        }
    }

    /// The step the cycle shortcut takes: a plain block becomes the first status, each status the
    /// next, and a done or canceled one a plain block again.
    pub fn cycle(&self, current: Option<&str>) -> Option<&State> {
        match current.and_then(|current| self.find(current)) {
            None if current.is_some() => self.first(Status::Todo),
            None => self.states.first(),
            Some(state) if state.category.closed() => None,
            Some(state) => Some(self.next(&state.key)),
        }
    }
}

impl State {
    fn builtin(status: Status) -> Self {
        Self {
            key: status.as_str().to_owned(),
            label: status.label().to_owned(),
            category: status,
        }
    }
}

impl Graph {
    /// The graph's task statuses: its statuses page's `statuses`, else the built-in four.
    pub fn workflow(&self) -> Workflow {
        self.node(STATUSES_PAGE)
            .and_then(|node| node.properties.get(STATUSES))
            .map(|property| Workflow::parse(&property.value))
            .unwrap_or_default()
    }

    /// The task block `id` is, read with the graph's statuses.
    pub fn task(&self, id: NodeId) -> Option<Task> {
        let node = self.node(id).filter(|node| node.properties.contains_key(STATUS))?;
        Task::of_in(node, &self.workflow())
    }

    /// Every live task, in page order and then outline order, leaving out tasks inside templates.
    pub fn tasks(&self) -> Vec<(NodeId, Task)> {
        let workflow = self.workflow();
        let mut out = Vec::new();
        for page in self.pages().into_iter().filter(|page| !self.in_template(*page)) {
            self.collect_tasks(page, &workflow, &mut out);
        }
        out
    }

    fn collect_tasks(&self, id: NodeId, workflow: &Workflow, out: &mut Vec<(NodeId, Task)>) {
        let Some(node) = self.node(id) else { return };
        for &child in &node.children {
            // A Template's Subtree Holds No Real Tasks; Its Ancestors Were Already Checked on the Way Down.
            if self.node(child).is_some_and(|node| node.properties.contains_key(crate::template::TEMPLATE)) {
                continue;
            }
            if let Some(task) = self.node(child).and_then(|node| Task::of_in(node, workflow)) {
                out.push((child, task));
            }
            self.collect_tasks(child, workflow, out);
        }
    }
}

/* === Public Functions === */

/// The edit that moves `node` to `status`, or makes it a plain block again with `None`, as one undoable
/// step. Entering Doing starts a clock for `principal` under the new entry id `entry`; leaving Doing
/// stops every running clock at `now`. Removing the status keeps the time log and the dates. A
/// repeating task with a date that is marked done stays to do, its dates moved on from `today`.
/// A built-in status names the graph's first status that counts as it.
pub fn set_status(
    graph: &Graph, node: NodeId, status: Option<Status>, now: i64, principal: &str, entry: NodeId, today: &str,
) -> Result<SetProperties, Error> {
    let workflow = graph.workflow();
    let state = status.map(|status| workflow.first(status).map_or_else(|| status.as_str().to_owned(), |state| state.key.clone()));
    set_state(graph, node, state.as_deref(), now, principal, entry, today)
}

/// The edit that moves `node` to the graph status `state`, such as `waiting`, or makes it a plain
/// block again with `None`, as [`set_status`] describes. Entering a done status records the day in
/// `completed`; moving to an open, active or canceled status clears it.
pub fn set_state(
    graph: &Graph, node: NodeId, state: Option<&str>, now: i64, principal: &str, entry: NodeId, today: &str,
) -> Result<SetProperties, Error> {
    let block = graph.require(node)?;
    if block.kind != Kind::Block {
        return Err(Error::NotABlock(node));
    }
    let workflow = graph.workflow();
    let task = Task::of_in(block, &workflow);
    let before = task.as_ref().map(|task| task.status);
    let mut moved = Vec::new();
    let mut written: Option<String> = state.map(|state| workflow.find(state).map_or_else(|| key_of(state), |found| found.key.clone()));
    let mut status = state.map(|state| workflow.find(state).map_or(Status::Todo, |found| found.category));
    if status == Some(Status::Done)
        && let Some(task) = &task
        && let Some(repeat) = task.repeat
        && let Some(today) = Day::parse(today)
    {
        for (key, date) in [(SCHEDULED, &task.scheduled), (DEADLINE, &task.deadline)] {
            if let Some(date) = date.as_deref().and_then(Day::parse) {
                moved.push(PropertyChange {
                    key: key.to_owned(),
                    value: Some(Property {
                        kind: PropertyKind::Date,
                        value: repeat.next(date, today).to_text(),
                    }),
                });
            }
        }
        if !moved.is_empty() {
            status = Some(Status::Todo);
            written = Some(workflow.first(Status::Todo).map_or_else(|| Status::Todo.as_str().to_owned(), |state| state.key.clone()));
        }
    }
    let mut changes = vec![PropertyChange {
        key: STATUS.to_owned(),
        value: written.map(|value| Property { kind: PropertyKind::Text, value }),
    }];
    let completed = task.as_ref().and_then(|task| task.completed.clone());
    match status {
        Some(Status::Done) if before != Some(Status::Done) || completed.is_none() => changes.push(PropertyChange {
            key: COMPLETED.to_owned(),
            value: Some(Property {
                kind: PropertyKind::Date,
                value: today.to_owned(),
            }),
        }),
        Some(Status::Todo | Status::Doing | Status::Canceled) if completed.is_some() => {
            changes.push(PropertyChange { key: COMPLETED.to_owned(), value: None });
        }
        _ => {}
    }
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
    changes.extend(moved);
    Ok(SetProperties { node, changes })
}

/// The properties of a new block that starts out in `state`: its status, with the day it was done for a
/// done one and a clock running for `principal` under the entry id `entry` for an active one, as
/// [`set_state`] would leave it.
pub fn starting_in(state: &State, now: i64, principal: &str, entry: NodeId, today: &str) -> Vec<Entry> {
    let mut entries = vec![Entry {
        key: STATUS.to_owned(),
        value: Property {
            kind: PropertyKind::Text,
            value: state.key.clone(),
        },
    }];
    match state.category {
        Status::Done => entries.push(Entry {
            key: COMPLETED.to_owned(),
            value: Property {
                kind: PropertyKind::Date,
                value: today.to_owned(),
            },
        }),
        Status::Doing => entries.push(Entry {
            key: format!("{LOGBOOK}/{entry}"),
            value: Clock::started(now, principal).to_property(),
        }),
        Status::Todo | Status::Canceled => {}
    }
    entries
}

/// The edit that sets a task's repeat, or stops it repeating with `None`.
pub fn set_repeat(node: NodeId, repeat: Option<Repeat>) -> SetProperties {
    let value = repeat.map(|repeat| Property {
        kind: PropertyKind::Text,
        value: repeat.to_text(),
    });
    SetProperties {
        node,
        changes: vec![PropertyChange { key: REPEAT.to_owned(), value }],
    }
}

/// The days in `month` of `year`.
fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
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
/// `(Status::Todo, "buy milk")`. Markers are upper case words followed by a space, as Logseq writes them.
pub fn strip_marker(text: &str) -> Option<(Status, &str)> {
    let (word, rest) = text.split_once(' ')?;
    if word.is_empty() || !word.bytes().all(|byte| byte.is_ascii_uppercase() || byte == b'-') {
        return None;
    }
    Some((Status::parse(word)?, rest.trim_start()))
}

/// The edit that gives the graph `workflow` as its task statuses, creating its statuses page when
/// missing, titled Task Statuses or, when a page already has that title, Task Statuses 2 and so on.
/// Blocks keep the status text they hold.
pub fn set_workflow(graph: &Graph, workflow: &Workflow) -> crate::edits::Patch {
    use crate::edits::{CreateNode, Op, SetValue};
    let mut ops = Vec::new();
    if graph.node(STATUSES_PAGE).is_none() {
        let title = std::iter::once(STATUSES_TITLE.to_owned())
            .chain((2..).map(|number| format!("{STATUSES_TITLE} {number}")))
            .find(|title| graph.find_titled(title).is_none())
            .unwrap_or_default();
        ops.push(Op::Create(CreateNode {
            id: STATUSES_PAGE,
            kind: Kind::Page,
            parent: None,
            order: String::new(),
            title,
            content: String::new(),
            journal: None,
        }));
    }
    ops.push(Op::Value(SetValue {
        node: STATUSES_PAGE,
        key: STATUSES.to_owned(),
        value: Some(Property {
            kind: PropertyKind::Text,
            value: workflow.to_text(),
        }),
    }));
    crate::edits::Patch { ops }
}

/// A status name as the `status` property holds it: lower case, spaces and underscores as hyphens.
pub fn key_of(name: &str) -> String {
    name.trim().to_lowercase().split([' ', '_', '-']).filter(|part| !part.is_empty()).collect::<Vec<_>>().join("-")
}

/// The word [`Workflow::parse`] reads for what a status counts as.
fn category_word(status: Status) -> &'static str {
    match status {
        Status::Todo => "open",
        Status::Doing => "active",
        Status::Done => "done",
        Status::Canceled => "canceled",
    }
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
    fn dates_step_by_days_months_and_years() {
        let day = |text: &str| Day::parse(text).unwrap();
        assert_eq!(day("2024-02-28").add_days(1), day("2024-02-29"));
        assert_eq!(day("2024-12-31").add_days(1), day("2025-01-01"));
        assert_eq!(day("2024-03-01").add_days(-1), day("2024-02-29"));
        assert_eq!(day("1969-12-31").add_days(1), day("1970-01-01"));
        assert_eq!(day("2024-01-31").add_months(1), day("2024-02-29"), "a shorter month ends on its last day");
        assert_eq!(day("2024-11-15").add_months(3), day("2025-02-15"));
        assert_eq!(Day::parse("2023-02-29"), None);
    }

    #[test]
    fn repeats_parse_and_move_dates_on() {
        let day = |text: &str| Day::parse(text).unwrap();
        let today = day("2026-12-19");
        for text in ["+1d", "++2w", ".+1m", "+1y"] {
            assert_eq!(Repeat::parse(text).unwrap().to_text(), text);
        }
        assert_eq!(Repeat::parse("+0d"), None);
        assert_eq!(Repeat::parse("1d"), None);
        assert_eq!(Repeat::parse("++2w").unwrap().label(), "Every 2 Weeks");
        assert_eq!(Repeat::parse("+1w").unwrap().next(day("2026-12-01"), today), day("2026-12-08"), "+ moves on once");
        assert_eq!(Repeat::parse("++1w").unwrap().next(day("2026-12-01"), today), day("2026-12-22"), "++ moves past today");
        assert_eq!(Repeat::parse(".+1w").unwrap().next(day("2026-12-01"), today), day("2026-12-26"), ".+ counts from today");
    }

    #[test]
    fn a_workflow_reads_its_own_statuses_and_what_they_count_as() {
        let workflow = Workflow::parse("Todo, Next, Waiting, In Review: active, Done, Won't Do: canceled");
        let keys: Vec<&str> = workflow.states.iter().map(|state| state.key.as_str()).collect();
        assert_eq!(keys, ["todo", "next", "waiting", "in-review", "done", "won't-do"]);
        assert_eq!(workflow.find("In Review").unwrap().category, Status::Doing);
        assert_eq!(workflow.find("waiting").unwrap().category, Status::Todo);
        assert_eq!(workflow.find("NOW").unwrap().key, "in-review", "a foreign marker names the first status of its kind");
        assert_eq!(Workflow::parse(&workflow.to_text()), workflow, "the text form reads back the same");
        assert_eq!(workflow.next("waiting").key, "in-review");
        assert_eq!(workflow.next("done").key, "todo", "the cycle passes over canceled and wraps");
        assert_eq!(workflow.cycle(None).unwrap().key, "todo");
        assert_eq!(workflow.cycle(Some("done")), None, "a done task becomes a plain block");
        let (state, rest) = workflow.strip_marker("WAITING on Ana").unwrap();
        assert_eq!((state.key.as_str(), rest), ("waiting", "on Ana"));
        assert_eq!(workflow.strip_marker("LATER buy milk").unwrap().0.key, "todo");
        assert!(workflow.strip_marker("NASA called").is_none());

        let lean = Workflow::parse("Backlog: open, Shipped: done");
        assert_eq!(lean.states.len(), 2, "a list with an open and a done status gains nothing");
        let keys: Vec<String> = Workflow::parse("Doing").states.into_iter().map(|state| state.key).collect();
        assert_eq!(keys, ["todo", "doing", "done"], "a list gains To-Do and Done when it lacks them");
        assert_eq!(Workflow::parse(" , "), Workflow::default());
        assert_eq!(Workflow::default().states[0].label, "To-Do");
        assert_eq!(Workflow::default().to_text(), "To-Do, Doing, Done, Canceled", "built-in labels need no category");
        let spelled: Vec<String> = Workflow::parse("To Do, Doing, Done").states.into_iter().map(|state| state.key).collect();
        assert_eq!(spelled, ["todo", "doing", "done"], "To-Do keeps the built-in key");
    }

    #[test]
    fn graph_statuses_live_on_their_page_and_done_records_the_day() {
        let mut graph = graph();
        Edit::from(set_workflow(&graph, &Workflow::parse("Todo, Waiting, Doing, Done, Canceled"))).commit_to(&mut graph).unwrap();
        assert_eq!(graph.find_page("task statuses"), Some(STATUSES_PAGE));
        assert_eq!(graph.workflow().states[1].label, "Waiting");

        let edit = set_state(&graph, NodeId(2), Some("Waiting"), 0, "local", NodeId(10), "2026-12-19").unwrap();
        apply(&mut graph, edit);
        let task = graph.task(NodeId(2)).unwrap();
        assert_eq!((task.state.as_str(), task.label.as_str(), task.status), ("waiting", "Waiting", Status::Todo));
        assert_eq!(graph.tasks().len(), 1);

        let edit = set_state(&graph, NodeId(2), Some("done"), 0, "local", NodeId(11), "2026-12-20").unwrap();
        apply(&mut graph, edit);
        assert_eq!(graph.task(NodeId(2)).unwrap().completed.as_deref(), Some("2026-12-20"));
        let edit = set_state(&graph, NodeId(2), Some("done"), 0, "local", NodeId(12), "2026-12-21").unwrap();
        apply(&mut graph, edit);
        assert_eq!(graph.task(NodeId(2)).unwrap().completed.as_deref(), Some("2026-12-20"), "staying done keeps the day");
        let edit = set_status(&graph, NodeId(2), Some(Status::Todo), 0, "local", NodeId(13), "2026-12-21").unwrap();
        apply(&mut graph, edit);
        assert_eq!(graph.task(NodeId(2)).unwrap().completed, None, "reopening clears it");

        // A Status Since Removed From the List Counts as Open and Keeps Its Text.
        Edit::from(set_workflow(&graph, &Workflow::default())).commit_to(&mut graph).unwrap();
        let edit = set_state(&graph, NodeId(2), Some("waiting"), 0, "local", NodeId(14), "2026-12-21").unwrap();
        apply(&mut graph, edit);
        let task = graph.task(NodeId(2)).unwrap();
        assert_eq!((task.state.as_str(), task.status), ("todo", Status::Todo), "a foreign word for open names To-Do");
        apply(
            &mut graph,
            SetProperties {
                node: NodeId(2),
                changes: vec![PropertyChange {
                    key: STATUS.to_owned(),
                    value: Some(Property {
                        kind: PropertyKind::Text,
                        value: "blocked".to_owned(),
                    }),
                }],
            },
        );
        let task = graph.task(NodeId(2)).unwrap();
        assert_eq!((task.label.as_str(), task.status), ("blocked", Status::Todo));
    }

    #[test]
    fn done_on_a_repeating_task_moves_its_dates_and_keeps_it_open() {
        let mut graph = graph();
        let edit = set_status(&graph, NodeId(2), Some(Status::Todo), 0, "local", NodeId(10), "2026-12-19").unwrap();
        apply(&mut graph, edit);
        apply(&mut graph, set_date(NodeId(2), SCHEDULED, Some("2026-12-19")));
        apply(&mut graph, set_repeat(NodeId(2), Repeat::parse(".+1d")));
        let edit = set_status(&graph, NodeId(2), Some(Status::Done), 0, "local", NodeId(11), "2026-12-19").unwrap();
        apply(&mut graph, edit);
        let task = Task::of(graph.node(NodeId(2)).unwrap()).unwrap();
        assert_eq!(task.status, Status::Todo);
        assert_eq!(task.scheduled.as_deref(), Some("2026-12-20"));
        apply(&mut graph, set_repeat(NodeId(2), None));
        let edit = set_status(&graph, NodeId(2), Some(Status::Done), 0, "local", NodeId(12), "2026-12-20").unwrap();
        apply(&mut graph, edit);
        assert_eq!(Task::of(graph.node(NodeId(2)).unwrap()).unwrap().status, Status::Done, "without a repeat it closes");
    }

    #[test]
    fn doing_starts_a_clock_and_done_stops_it() {
        let mut graph = graph();
        let todo = set_status(&graph, NodeId(2), Some(Status::Todo), 1_000, "local", NodeId(10), "2026-12-19").unwrap();
        assert_eq!(todo.changes.len(), 1);
        apply(&mut graph, todo);

        let edit = set_status(&graph, NodeId(2), Some(Status::Doing), 2_000, "local", NodeId(11), "2026-12-19").unwrap();
        apply(&mut graph, edit);
        let task = Task::of(graph.node(NodeId(2)).unwrap()).unwrap();
        assert_eq!(task.status, Status::Doing);
        assert_eq!(task.running(), Some(&Clock::started(2_000, "local")));
        assert_eq!(task.total(5_000), 3_000);

        // Doing Again Keeps the Clock It Has.
        assert_eq!(set_status(&graph, NodeId(2), Some(Status::Doing), 3_000, "local", NodeId(12), "2026-12-19").unwrap().changes.len(), 1);

        let edit = set_status(&graph, NodeId(2), Some(Status::Done), 62_000, "local", NodeId(13), "2026-12-19").unwrap();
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
        let edit = set_status(&graph, NodeId(2), Some(Status::Doing), 0, "agent:mcp", NodeId(10), "2026-12-19").unwrap();
        apply(&mut graph, edit);
        let edit = set_status(&graph, NodeId(2), None, 500, "local", NodeId(11), "2026-12-19").unwrap();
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
        let edit = set_status(&graph, NodeId(2), Some(Status::Todo), 0, "local", NodeId(10), "2026-12-19").unwrap();
        apply(&mut graph, edit);
        apply(&mut graph, set_priority(NodeId(2), Some(Priority::High)));
        apply(&mut graph, set_date(NodeId(2), DEADLINE, Some("2026-12-24")));
        let tasks = graph.tasks();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].1.priority, Some(Priority::High));
        assert_eq!(tasks[0].1.deadline.as_deref(), Some("2026-12-24"));
    }
}
