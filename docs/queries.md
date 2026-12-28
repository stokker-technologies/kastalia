# Query Blocks

A query block is a fenced block in the `query` language. It reads like a short report: a view
word, then optional clauses, one per line. Results render live under the block and are the real
blocks, so they can be edited in place.

````text
```query
table title, status, priority, deadline, page
from #project and not [[Archive]]
where status in (todo, doing) and deadline <= today+7d
group by page
sort priority desc, title
limit 50
```
````

![A three-line query with its table of open tasks below](screenshots/query-editing-light.png)

## Language

| Clause | Meaning |
| --- | --- |
| `list` | Matching blocks grouped by page, with their children (the default view) |
| `table a, b, …` | One row per match with the named columns; `title` and `page` when none |
| `tasks` | Like `list`, limited to blocks with a status |
| `from …` | `#tag` or `#tag("Two Words")`, `[[Page]]` (blocks on or linking to it), `journals`, `pages`, `blocks`, `tasks`, combined with `and`, `or`, `not` and parentheses |
| `where …` | Conditions with `=`, `!=`, `<`, `<=`, `>`, `>=`, `in (a, b)`, `contains("text")`, a bare field (it is set), `not`, `and`, `or` |
| `group by field` | Groups rows under headings |
| `sort field [asc\|desc], …` | Orders rows; priorities and statuses sort by rank, numbers numerically, empty values last |
| `limit n` | Shows at most `n` rows |

Fields are `title`, `page`, `namespace`, `created`, `updated`, `tags`, `kind` and any property key.
`namespace = [[Projects]]` holds for that page and everything filed under it at any depth, and for
blocks by their page; `namespace` alone holds for pages filed under another. Values are
words, quoted text, numbers, `[[Page]]`, `#tag`, `this` (the page the block is on), dates
(`2026-12-24`) and relative dates: `today`, `today+7d`, `today-2w`, `this-week`, `next-month`,
`last-year`, and ranges such as `deadline in this-week`. Words compare ignoring case. Keywords are
not case sensitive. `board` and `calendar` are reserved for later views.

Like the Tasks view, a query leaves out templates and the blocks inside them, so the
tasks a template holds are not listed until it is inserted. A query that names the `template`
property, such as `list where template`, does look inside. Template pages still count as pages.

The parser recovers clause by clause, so a mistake underlines only its own words with a hint
(`unknown property 'statsu', did you mean 'status'?`) while the rest still runs. Editing the block
offers completions for clause words, fields, `#tags` and `[[pages]]`.

## Filter Lines

All Pages, Graph View and the Tasks view take a one-line form of the language: a `where` condition without the
word. Terms set side by side or split by commas must all hold, `key:` asks only that a property is
set, `key: value` compares like `=`, and a bare word, number or quoted phrase finds titles holding
it. Clauses can follow (`#book rating >= 4 sort rating desc`), and a line that starts with a view or
clause word is a whole query. All Pages lists the pages it selects, with a column per property it
names; Graph View draws only those pages; the Tasks view lists the tasks it selects under the status chips. A `:` compares like `=` in
query blocks too.

## Graph Service, SDKs and MCP

`RunQuery` on the graph service runs a query's text over the served graph and returns the table's
columns and one row per match (id, kind, page, group, each cell as text); the Rust and Python SDKs
call it as `query`, and the MCP server offers it as the `query` tool, so agents read the graph in
the same language people write. See [SDKs](sdk.md) and [MCP](mcp.md).

## Engine

`kastalia_domain::query` parses, highlights and checks the text. `kastalia_storage::query` compiles
a statement to one SQL statement over six temporary views (`query_nodes`, `query_properties`,
`query_values`, `query_tags`, `query_templates`, `query_links`), which keep the schema unchanged and
give the compiler a stable contract. The most selective condition drives the scan and the rest run as
indexed `EXISTS` lookups, inside the driver's own subquery where its tables can answer them.
`kastalia_runtime::run_query` (behind `Workspace::run_query` and the engine's `Graph::run_query`) resolves page names and aliases and orders unsorted results in
outline order. The app re-runs a query only while it is on screen and after a save that changed
the graph, and caches the answer by text, graph revision and day.

Benchmarks in `crates/kastalia-runtime/benches/query` run seven queries over a 100,000-block
fixture. `tools/scripts/bench.py` fails a run over 10 ms per query (20 ms for the overdue scan,
which reads every deadline).
