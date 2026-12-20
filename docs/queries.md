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

![A table query](images/queries-light.png)

## Language

| Clause | Meaning |
| --- | --- |
| `list` | Matching blocks grouped by page, with their children (the default view) |
| `table a, b, …` | One row per match with the named columns; `title` and `page` when none |
| `tasks` | Like `list`, limited to blocks with a status |
| `from …` | `#tag`, `[[Page]]` (blocks on or linking to it), `journals`, `pages`, `blocks`, `tasks`, combined with `and`, `or`, `not` and parentheses |
| `where …` | Conditions with `=`, `!=`, `<`, `<=`, `>`, `>=`, `in (a, b)`, `contains("text")`, a bare field (it is set), `not`, `and`, `or` |
| `group by field` | Groups rows under headings |
| `sort field [asc\|desc], …` | Orders rows; priorities and statuses sort by rank, numbers numerically, empty values last |
| `limit n` | Shows at most `n` rows |

Fields are `title`, `page`, `created`, `updated`, `tags`, `kind` and any property key. Values are
words, quoted text, numbers, `[[Page]]`, `#tag`, `this` (the page the block is on), dates
(`2026-12-24`) and relative dates: `today`, `today+7d`, `today-2w`, `this-week`, `next-month`,
`last-year`, and ranges such as `deadline in this-week`. Words compare ignoring case. Keywords are
not case sensitive. `board` and `calendar` are reserved for later views.

The parser recovers clause by clause, so a mistake underlines only its own words with a hint
(`unknown property 'statsu', did you mean 'status'?`) while the rest still runs. Editing the block
offers completions for clause words, fields, `#tags` and `[[pages]]`.

## Engine

`kastalia_domain::query` parses, highlights and checks the text. `kastalia_storage::query` compiles
a statement to one SQL statement over four temporary views (`query_nodes`, `query_properties`,
`query_tags`, `query_links`), which keep the schema unchanged and give the compiler a stable
contract. The most selective condition drives the scan and the rest run as indexed `EXISTS`
lookups. `Workspace::run_query` resolves page names and aliases and orders unsorted results in
outline order. The app re-runs a query only while it is on screen and after a save that changed
the graph, and caches the answer by text, graph revision and day.

Benchmarks in `crates/kastalia-runtime/benches/query` run seven queries over a 100,000-block
fixture. `tools/scripts/bench.py` fails a run over 10 ms per query (20 ms for the overdue scan,
which reads every deadline).
