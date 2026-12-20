/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Task reminders: once a day, from the hour Settings > Editor names, a desktop notification lists the
// open graph's open tasks that are scheduled for today or due by today. The day it showed is kept per
// graph in the settings, so a restart does not show it again.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::time::Duration;

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use kastalia_domain::task::{self, Status};
use kastalia_domain::{Graph, NodeId};

/* === Constants === */

/// How often the reminder checks whether it is time to show.
const POLL: Duration = Duration::from_secs(60);

/// How many tasks the notification names before it counts the rest.
const NAMED: usize = 4;

/* === Structs === */

/// An open task that needs attention today.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Due {
    pub block: NodeId,

    /// The task's text without its marker, on one line.
    pub text: String,

    /// Whether its deadline has passed.
    pub overdue: bool,
}

/* === Implementations === */

impl Outliner {
    /// Starts the reminder: a check shortly after launch, then every minute while the app runs.
    /// Tests never check on their own.
    pub(crate) fn schedule_reminders(&mut self, cx: &mut Context<Self>) {
        if self.config_dir.is_none() {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let alive = this.update(cx, |this, cx| {
                    let (today, hour) = local_now();
                    this.remind(&today, hour, cx);
                });
                if alive.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Turns the daily reminder on or off.
    pub(crate) fn set_reminders(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings.editor.reminders = on;
        self.save_settings();
        cx.notify();
    }

    /// Sets the hour, local time, from which the day's reminder may show.
    pub(crate) fn set_remind_at(&mut self, hour: u8, cx: &mut Context<Self>) {
        self.settings.editor.remind_at = hour.min(23);
        self.save_settings();
        cx.notify();
    }

    /// Shows today's reminder for the open graph when reminders are on, it is `hour` or later, it has
    /// not shown today and some task needs attention. Returns the tasks it named.
    pub(crate) fn remind(&mut self, today: &str, hour: u8, cx: &mut Context<Self>) -> Vec<Due> {
        let editor = &self.settings.editor;
        if !editor.reminders || hour < editor.remind_at || editor.reminded.get(&self.graph_name).is_some_and(|day| day == today) {
            return Vec::new();
        }
        let tasks = self.workspace.read(|graph| due(graph, today));
        self.settings.editor.reminded.insert(self.graph_name.clone(), today.to_owned());
        self.save_settings();
        if tasks.is_empty() {
            return tasks;
        }
        let (summary, body) = message(&tasks);
        self.status = Some(summary.clone().into());
        cx.notify();
        if self.config_dir.is_some() {
            cx.background_executor()
                .spawn(async move {
                    let shown = notify_rust::Notification::new().appname(crate::product!()).summary(&summary).body(&body).show();
                    if let Err(error) = shown {
                        tracing::warn!(%error, "cannot show the task reminder");
                    }
                })
                .detach();
        }
        tasks
    }
}

/* === Public Functions === */

/// The open tasks of `graph` scheduled for `today` or due by it, overdue ones first, each group in
/// outline order. `today` is `YYYY-MM-DD`, which sorts as dates do.
pub(crate) fn due(graph: &Graph, today: &str) -> Vec<Due> {
    let mut out: Vec<Due> = graph
        .tasks()
        .into_iter()
        .filter(|(_, task)| matches!(task.status, Status::Todo | Status::Doing))
        .filter_map(|(block, task)| {
            let overdue = task.deadline.as_deref().is_some_and(|deadline| deadline < today);
            let today_due = task.deadline.as_deref() == Some(today) || task.scheduled.as_deref() == Some(today);
            if !overdue && !today_due {
                return None;
            }
            let text = graph.ref_text(block).unwrap_or_default();
            let text = task::strip_marker(&text).map_or(text.as_str(), |(_, rest)| rest).trim().to_owned();
            Some(Due { block, text, overdue })
        })
        .collect();
    out.sort_by_key(|due| !due.overdue);
    out
}

/// The notification's title and body for `tasks`: a count, then the first few tasks by name.
pub(crate) fn message(tasks: &[Due]) -> (String, String) {
    let overdue = tasks.iter().filter(|due| due.overdue).count();
    let summary = match (tasks.len(), overdue) {
        (1, 1) => "1 Task Overdue".to_owned(),
        (1, _) => "1 Task Due Today".to_owned(),
        (count, 0) => format!("{count} Tasks Due Today"),
        (count, overdue) => format!("{count} Tasks Need Attention, {overdue} Overdue"),
    };
    let mut lines: Vec<String> = tasks
        .iter()
        .take(NAMED)
        .map(|due| {
            let text = if due.text.is_empty() { "Untitled task" } else { due.text.as_str() };
            if due.overdue { format!("{text} (overdue)") } else { text.to_owned() }
        })
        .collect();
    if tasks.len() > NAMED {
        lines.push(format!("and {} more", tasks.len() - NAMED));
    }
    (summary, lines.join("\n"))
}

/* === Private Functions === */

/// Today as `YYYY-MM-DD` and the hour, in local time.
fn local_now() -> (String, u8) {
    let offset = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
    let now = time::OffsetDateTime::now_utc().to_offset(offset);
    (format!("{:04}-{:02}-{:02}", now.year(), u8::from(now.month()), now.day()), now.hour())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn due_task(text: &str, overdue: bool) -> Due {
        Due {
            block: NodeId::default(),
            text: text.into(),
            overdue,
        }
    }

    #[::core::prelude::v1::test]
    fn the_message_counts_and_names_the_first_tasks() {
        assert_eq!(message(&[due_task("Call Ana", false)]), ("1 Task Due Today".into(), "Call Ana".into()));
        let many: Vec<Due> = (0..6).map(|index| due_task(&format!("Task {index}"), index == 0)).collect();
        let (summary, body) = message(&many);
        assert_eq!(summary, "6 Tasks Need Attention, 1 Overdue");
        assert_eq!(body, "Task 0 (overdue)\nTask 1\nTask 2\nTask 3\nand 2 more");
    }
}
