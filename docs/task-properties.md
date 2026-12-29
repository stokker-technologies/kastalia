# Task Properties

A task is a block with typed properties rather than markers in its text, so tasks sync, import, undo and
query like any other property. This is the contract for the app, the graph service, the SDKs, MCP and
plugins; `kastalia_domain::task` implements it. [Tasks and Time Logs](tasks.md) shows how to use them.

## Properties

| Property | Type | Values |
| --- | --- | --- |
| `status` | text | `todo`, `doing`, `done`, `canceled`, or a status of the graph's own (see [Custom Statuses](#custom-statuses)); its presence makes a block a task |
| `completed` | date | `YYYY-MM-DD`, the day the task entered a done status; cleared when it reopens |
| `priority` | text | `urgent`, `high`, `medium`, `low` |
| `scheduled` | date | `YYYY-MM-DD`, when the task is planned for |
| `deadline` | date | `YYYY-MM-DD`, when it is due |
| `repeat` | text | Logseq's repeater: `+1w` moves the dates on once, `++1w` past today, `.+1w` from the day it was done; units `d`, `w`, `m`, `y` |
| `logbook/<entry>` | clock | One time log entry per member |

Only blocks are tasks; a page's `status` property is an ordinary property. Logseq's `LATER` and
`NOW` read as `todo` and `doing`; its database statuses Backlog and Waiting read as `todo` and In
Review as `doing`. When tags become classes, Task becomes a built-in class whose schema is this
table, and these keys stay as they are.

## Custom Statuses

A graph may name its own statuses, as Logseq users ask for with custom TODO keywords. The list is
the `statuses` property of the page Task Statuses, which has the same id in every graph
(`task::STATUSES_PAGE`), so it syncs, undoes and can be edited like any page; deleting the page
brings back the built-in four. The value lists the statuses in cycle order, each optionally saying
what it counts as:

```text
To-Do, Next, Delegated, Doing: active, Done: done, Won't Do: canceled
```

`open` and `active` mean To-Do and Doing; a name that is a built-in status or marker counts as it
(Waiting and Later as To-Do, In Review and Now as Doing), and any other name as open. A list always
keeps an open and a done status. The `status` property holds the name in lower case with hyphens
(`won't-do`), and what a status counts as drives clocks, filters, reminders, the Tasks view groups
and the done date, so tools that only know the four built-in statuses still read every task:
`Task.status` is the built-in status and `Task.state`/`Task.label` the graph's own. A status since
removed from the list keeps its text and counts as open. `Graph::workflow` reads the list,
`task::set_workflow` writes it and `task::set_state` moves a task to one of its statuses.

## Time Log Entries

Each entry is one member of the multi-valued `logbook` property, keyed by a UUIDv7 entry id, so it
is one row in `properties` (`key = 'logbook'`, `member = <entry id>`) and one `value` operation in
the change log. Two devices that each log time keep both entries, and changing one entry never
touches another.

The value is the protobuf `kastalia.model.v1.Clock`: `start_ms`, `end_ms` (0 while the clock runs)
and the `principal` that started it, such as `local`, `agent:mcp` or `import:logseq`. Its
`value_text` projection, and the domain's canonical text, is `<start>/<end> <principal>` in Unix
milliseconds with nothing after the slash while it runs, so SQL can read entries directly:

```sql
SELECT node, value_text FROM properties WHERE key = 'logbook' AND value IS NOT NULL;
```

## Status Changes

`task::set_status` turns a status change into one `SetProperties` edit, so one undo takes back the
status together with the clock it started or stopped:

- Entering Doing starts a new entry for the caller's principal, unless one is already running.
- Leaving Doing, for any status or none, stops every running entry at that moment.
- Removing the status keeps the time log and the dates, so time stays on record.
- Entering a done status sets `completed` to today; staying done keeps the day, and moving to an
  open, active or canceled status clears it. `set_status` names a built-in status and moves to the
  graph's first status that counts as it.
- Marking a task with a `repeat` and a date done keeps it To-Do and moves its scheduled and deadline
  dates on, as Logseq's repeaters do. A month step on the 31st lands on a shorter month's last day.

The entry id and the time are chosen by the caller and carried in the edit, so applying an edit is
deterministic, as undo, redo and sync require.

## Import

The Logseq reader maps the database's status, priority, scheduled and deadline properties to these
values, and rebuilds the time log from Logseq's status history: each stretch in Doing becomes an
entry, still running if the block is still Doing. Text that carries Markdown task syntax, from
graphs converted from Markdown files, is read too: the leading marker, a `[#A]` priority,
`SCHEDULED:` and `DEADLINE:` lines with their repeaters (`<2024-01-05 Fri .+1w>`) and the
`:LOGBOOK:` drawer's `CLOCK:` lines; Markdown export writes repeaters back the same way. Imported entries
are attributed to `import:logseq` and keyed by the block and start time, so importing again adds
nothing twice.

## Graph Service, SDKs and MCP

`ListTasks` lists task blocks, optionally only some statuses, with their properties, and
`SetTaskStatus` applies the rules above for the caller's principal, so an agent's clock is its own
and only its undo takes it back. Both take the four built-in statuses, which stand for every status
of the graph that counts as them, or the graph's own by name (`states` and `state`); naming one the
graph lacks is refused. Clock values travel as `PropertyValue.clock`.

Text written through the service follows [the app's typing rule](tasks.md#make-and-move-tasks): `TODO Buy milk` makes a task
with the text `Buy milk`. Unlike typing in a block that already is a task, writing `DONE Buy milk`
over one moves it to that status. A block created with a `status` property keeps its text.

The Rust SDK has `Client::tasks` and `Client::set_task_status`, with `tasks_in_states` and
`set_task_state` for the graph's own statuses, and reads entries as `Value::Clock`. In Python,
`graph.tasks("todo")` lists tasks, `block.status = "doing"` moves one and `block.clocks` is its time
log. MCP offers `list_tasks` (open tasks unless statuses are given, with priority, dates, logged
seconds and the log) and `set_task_status`, with the built-in statuses.

## Integrations

Time tracking services connect through plugins, not through Kastalia itself. A plugin sees time log
entries as `value` operations on `logbook/<entry>` keys in the change stream (`WatchChanges` today,
plugin change observers per [plugins](plugins.md)), with the entry's `Clock` as the value, and can
write entries back through `SetProperty` with a clock value under its own principal. Kastalia keeps
no knowledge of any particular service.
