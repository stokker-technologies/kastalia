# Tasks and Time Logs

A block becomes a task when it has a status, a click or a shortcut moves it on, and Doing runs a clock, as in
Logseq.

![The Tasks view, with open tasks grouped by status and page](screenshots/tasks-light.png)

## Make and Move Tasks

- Typing a marker at the start of a block (`TODO `, `DOING `, `DONE `, `LATER `, `NOW `,
  `CANCELED `, or a graph status in capitals such as `DELEGATED `) makes it a task and removes the
  marker, as in Logseq.
- Ctrl+Enter (Cmd+Enter on macOS) while editing cycles through the graph's statuses, by default
  plain, To-Do, Doing, Done, plain. Inside a
  fence it writes a new line instead, since Enter at the end of the code starts the next block. The
  binding is `CycleTask` in `keybindings/default.toml`.
- The slash commands `/todo`, `/doing`, `/done` and `/canceled` set a status.
- The marker before a task's text moves it to the next status on a click, passing over canceled
  ones and wrapping to the first. Its icon shows what the status counts as. A right-click offers every
  status of the graph, Edit Statuses…, the priorities, scheduling and deadlines for today or tomorrow,
  a repeat (every day, week, month or year; a task without a date is scheduled today), and Remove Task.
- Chips under the text show a status of the graph's own naming, the day a done task was done, the priority, the dates (an open task past its deadline in the danger
  colour), the repeat and the logged time, which ticks while the clock runs; a click on it opens the time log.
  Done and Canceled tasks fade.
- Go > Tasks (Alt+6), also in the sidebar, lists tasks across the graph grouped by status, active
  ones first, then open, done and canceled, each in the graph's order, filtered by Open, a built-in
  status or All, and narrowed by a query line in the one-line form of the [query language](queries.md)
  (`#project priority: high deadline <= today+7d`). Edit Statuses… there (and in the marker menu) edits the graph's list. Each task is its own block, editable in place, under its page's title.

## Name Your Own Statuses

Edit Statuses… takes the graph's statuses in the order Ctrl+Enter walks through them, each optionally saying
what it counts as:

```text
To-Do, Next, Delegated, Doing: active, Done: done, Won't Do: canceled
```

`open` and `active` mean To-Do and Doing, a name Kastalia knows, such as Waiting, counts as what it
means, and any other as open. What a status counts as
decides its clock, filters and reminders. The list is the `statuses` property of the page Task Statuses;
deleting that page brings back the built-in four.

## Repeat a Task

Marking a repeating task done keeps it To-Do and moves its dates on. The marker's right-click menu repeats it
every day, week, month or year; [the `repeat` property](task-properties.md#properties) takes other steps.

## Reminders

Once a day, from the hour set under Settings > Editor > Remind From (09:00 unless changed), the app
shows a desktop notification listing the open graph's open tasks that are scheduled for today or
due by today, overdue ones first, naming the first four. It checks every minute while the app runs,
so a later launch shows it then. The day it showed is kept per graph in `settings.toml`
(`[editor] reminded`), so it shows once a day per graph; Task Reminders turns it off. Notifications
go through `notify-rust`: D-Bus on Linux, Notification Center on macOS and toasts on Windows.
