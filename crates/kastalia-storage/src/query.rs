/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Running queries: a [`Statement`] of the query language compiled to one SQL query over six stable
// views, so the language never names a table and a storage change only has to keep the views.
//
// The views are temporary, created on the connection the first time it runs a query, so they add
// nothing to the graph file and leave its schema fingerprint alone. `docs/storage.md` documents them
// as the query contract:
//
// - `query_nodes (id, kind, page, page_title, title, journal_day, created_at, updated_at)`: every live
//   page and block. A page is its own `page`; a block's `title` is its text.
// - `query_properties (node, key, member, type, value)`: every visible property value as text, one row
//   per member of a multi-valued property.
// - `query_values`: the same rows without the visibility check, which costs a call per row. A query that
//   names a visible key reads this one.
// - `query_tags (node, tag)`: a node's normalized tags, from its `#tags` and its `tags` property.
// - `query_templates (node)`: every template and every block inside one.
// - `query_links (node, target)`: the normalized titles a block links with `[[…]]`.
//
// `query_nodes` is a plain join, not a union, so SQLite flattens it into the query and drives the
// search from whichever condition is an index lookup (properties by key and value, references by
// target, blocks by page, journals by day): a query costs about what it matches, not what the graph
// holds. Per-row values read a node's own properties by primary key (`+key` keeps the planner off
// the key index there).

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fmt::Write as _;

// Third Party Imports
use rusqlite::functions::FunctionFlags;
use rusqlite::types::Value as Sql;
use rusqlite::{OptionalExtension, params_from_iter};

// Local Imports
use crate::error::Result;
use crate::store::{Store, parse_id};
use kastalia_domain::markup::normalize;
use kastalia_domain::namespace::PARENT;
use kastalia_domain::query::{Column, Context, Expr, Field, Op, Source, Spanned, Statement, Value, View};
use kastalia_domain::task::Day;
use kastalia_domain::template::TEMPLATE;
use kastalia_domain::{Kind, NodeId};

/* === Constants === */

/// The most results a query returns, whatever its limit.
pub const MAX_ROWS: usize = 1_000;

/// A candidate in the outer search, in a property driver and in the journals driver.
const NODE: Names = Names { id: "n.id", title: "n.title" };
const PROPERTY_DRIVER: Names = Names { id: "d.node", title: "n.title" };
const JOURNALS_DRIVER: Names = Names { id: "b.id", title: "b.content" };

/// The query views, created once per connection.
const VIEWS: &str = r"
    CREATE TEMP VIEW IF NOT EXISTS query_nodes (id, kind, page, page_title, title, journal_day, created_at, updated_at) AS
        SELECT n.id, n.kind, coalesce(b.page, p.id), pp.title, coalesce(p.title, b.content), pp.journal_day, n.created_at, n.updated_at
        FROM nodes n
        LEFT JOIN blocks b ON b.id = n.id
        LEFT JOIN pages p ON p.id = n.id
        LEFT JOIN pages pp ON pp.id = coalesce(b.page, p.id)
        WHERE n.deleted_at IS NULL;
    CREATE TEMP VIEW IF NOT EXISTS query_properties (node, key, member, type, value) AS
        SELECT node, key, member, type, value_text FROM properties WHERE value IS NOT NULL AND kastalia_property_visible(key);
    CREATE TEMP VIEW IF NOT EXISTS query_values (node, key, member, type, value) AS
        SELECT node, key, member, type, value_text FROM properties WHERE value IS NOT NULL;
    CREATE TEMP VIEW IF NOT EXISTS query_tags (node, tag) AS
        SELECT source, target_name FROM refs WHERE kind = 'tag'
        UNION ALL
        SELECT node, member FROM properties WHERE key = 'tags' AND member <> '' AND value IS NOT NULL;
    CREATE TEMP VIEW IF NOT EXISTS query_templates (node) AS
        WITH RECURSIVE inside (id) AS (
            SELECT node FROM properties WHERE key = 'template' AND value IS NOT NULL AND trim(value_text) <> ''
            UNION SELECT b.id FROM inside JOIN blocks b ON b.parent = inside.id
        ) SELECT id FROM inside;
    CREATE TEMP VIEW IF NOT EXISTS query_links (node, target) AS
        SELECT source, target_name FROM refs WHERE kind = 'link';
";

/* === Macros === */

/* === Type Aliases === */

/// Resolves a `[[page]]` to the page's id and every name it is linked by (its title and aliases),
/// normalized; `None` when no page has the title.
pub type Resolve<'a> = &'a dyn Fn(&str) -> Option<(NodeId, Vec<String>)>;

/* === Structs === */

/// Where a query runs, beyond its text.
#[derive(Clone, Copy)]
pub struct Scope<'a> {
    pub context: Context,

    /// The local time zone's offset from UTC, in seconds, for days compared with creation times.
    pub offset: i32,

    /// The page the query sits on, for `this`, and its own block, which never lists itself.
    pub page: Option<NodeId>,
    pub block: Option<NodeId>,

    pub resolve: Option<Resolve<'a>>,

    /// The most rows a query without a lower limit returns, at most [`MAX_ROWS`] for a block on a
    /// page; lists such as All Pages ask for more.
    pub rows: usize,
}

/// What a query found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Results {
    /// The table's columns, or none for a list.
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
    /// Whether more nodes matched than the rows hold: the query's limit, or the scope's, cut them.
    pub more: bool,
}

/// One result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: NodeId,
    pub kind: Kind,
    /// The page the node is on; a page is on itself.
    pub page: Option<NodeId>,
    /// The group heading, when the query groups.
    pub group: Option<String>,
    /// One text per column, `None` when the node has no value.
    pub values: Vec<Option<String>>,
}

/// SQL being built, with its parameters in order.
struct Builder<'a> {
    sql: String,
    params: Vec<Sql>,
    scope: &'a Scope<'a>,

    /// Whether membership conditions are written as correlated lookups rather than as the driver.
    correlated: bool,

    /// What the conditions being written call the candidate node.
    names: Names,

    /// Conditions the driver's own subquery tests, so a node they reject is never looked up.
    pushed: Vec<&'a Expr>,
}

/// The SQL names of a candidate node's id and text.
#[derive(Clone, Copy)]
struct Names {
    id: &'static str,
    title: &'static str,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl<'a> Scope<'a> {
    pub fn new(context: Context) -> Self {
        Self {
            context,
            offset: 0,
            page: None,
            block: None,
            resolve: None,
            rows: MAX_ROWS,
        }
    }
}

impl Store {
    /// Runs a query over the stored graph.
    pub fn query(&self, statement: &Statement, scope: &Scope<'_>) -> Result<Results> {
        self.ensure_query_views()?;
        let columns = match statement.view {
            View::Table => statement.table_columns(),
            View::List | View::Tasks => Vec::new(),
        };
        let mut select = Builder::new(scope);
        select.sql.push_str("SELECT n.id, n.kind, n.page, ");
        match &statement.group {
            Some(group) => select.value(&group.value),
            None => select.sql.push_str("NULL"),
        }
        for column in &columns {
            select.sql.push_str(", ");
            select.value(&column.field.value);
        }
        select.sql.push_str(" FROM query_nodes n WHERE n.page IS NOT ");
        select.param(NodeId::project(self.graph_id()).to_string());
        select.sql.push_str(" AND (");
        let mut filter = Builder::new(scope);
        filter.conditions(statement);
        filter.sql.push(')');
        let mut order = Builder::new(scope);
        order.order(statement);
        let limit = statement.limit.unwrap_or(scope.rows).min(scope.rows);
        // One Row Past the Limit Says Whether More Matched, Without Counting Them All.
        let sql = format!("{}{} ORDER BY {} LIMIT {}", select.sql, filter.sql, order.sql, limit + 1);
        let params: Vec<&Sql> = select.params.iter().chain(&filter.params).chain(&order.params).collect();
        // A Query Block Runs the Same SQL After Every Save, and Compiling It Costs More Than a Small Search.
        let mut prepared = self.connection.prepare_cached(&sql)?;
        let mut found = prepared.query(params_from_iter(params))?;
        let mut rows = Vec::new();
        while let Some(row) = found.next()? {
            let kind = match row.get_ref(1)?.as_str().unwrap_or_default() {
                "page" => Kind::Page,
                _ => Kind::Block,
            };
            let page: Option<String> = row.get(2)?;
            let mut values = Vec::with_capacity(columns.len());
            for (index, column) in columns.iter().enumerate() {
                values.push(text(row.get(4 + index)?, &column.field.value, scope));
            }
            rows.push(Row {
                id: parse_id(&row.get::<_, String>(0)?)?,
                kind,
                page: page.as_deref().and_then(NodeId::parse),
                group: statement.group.as_ref().and_then(|group| text(row.get(3).ok()?, &group.value, scope)),
                values,
            });
        }
        let more = rows.len() > limit;
        rows.truncate(limit);
        Ok(Results { columns, rows, more })
    }

    /// Every property key a live node has, sorted, for checking and completing queries.
    pub fn property_keys(&self) -> Result<Vec<String>> {
        self.ensure_query_views()?;
        let mut statement = self.connection.prepare(
            "SELECT DISTINCT key FROM query_properties JOIN query_nodes ON id=node
             WHERE page IS NOT ?1 AND key NOT IN ('tags', 'tag', 'description') ORDER BY key",
        )?;
        let keys = statement
            .query_map([NodeId::project(self.graph_id()).to_string()], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        Ok(keys)
    }

    fn ensure_query_views(&self) -> Result<()> {
        let exists = self
            .connection
            .prepare_cached("SELECT 1 FROM sqlite_temp_master WHERE type = 'view' AND name = 'query_links'")?
            .query_row([], |_| Ok(()))
            .optional()?
            .is_some();
        if !exists {
            // Queries Read Many Rows: a 64 MB Page Cache (Filled Only as Used) Keeps Repeat Refreshes Off
            // the Disk, and Sorts Stay in Memory.
            self.connection.pragma_update(None, "cache_size", -65_536)?;
            self.connection.pragma_update(None, "temp_store", "MEMORY")?;
            let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC | FunctionFlags::SQLITE_INNOCUOUS;
            self.connection.create_scalar_function("kastalia_property_visible", 1, flags, |ctx| {
                Ok(ctx.get_raw(0).as_str().is_ok_and(|key| !kastalia_domain::plugin::reserved(key)))
            })?;
            self.connection.execute_batch(VIEWS)?;
        }
        Ok(())
    }
}

impl<'a> Builder<'a> {
    fn new(scope: &'a Scope<'a>) -> Self {
        Self {
            sql: String::new(),
            params: Vec::new(),
            scope,
            correlated: false,
            names: NODE,
            pushed: Vec::new(),
        }
    }

    fn param(&mut self, value: impl Into<Sql>) {
        self.sql.push('?');
        self.params.push(value.into());
    }

    /// The WHERE conditions: the kinds of node the query can list, its `from` and `where`, and never
    /// the query's own block, another query or, as in [`kastalia_domain::Graph::in_template`], a block
    /// inside a template.
    ///
    /// SQLite drives a search from one `n.id IN (…)` and builds every other one in full before
    /// filtering, so the most selective condition of the top-level `and` is written as the driver
    /// and every other as a correlated `EXISTS`, a primary-key lookup per candidate. A condition the
    /// driver's own tables can answer is tested inside the driver, before the node is looked up.
    fn conditions(&mut self, statement: &'a Statement) {
        const TASKS: &Expr = &Expr::Source(Source::Tasks);
        let mut all: Vec<&'a Expr> = Vec::new();
        for expr in statement.from.iter().chain(statement.filter.iter()) {
            flatten(expr, &mut all);
        }
        let status = Field::Property(kastalia_domain::task::STATUS.into());
        let has_status = all.iter().any(|expr| match expr {
            Expr::Compare { field, op, .. } => *op != Op::Ne && field.value == status,
            Expr::In { field, .. } | Expr::Exists(field) => field.value == status,
            _ => false,
        });
        if statement.view == View::Tasks && !has_status {
            all.push(TASKS);
        }
        let driver =
            all.iter().enumerate().filter_map(|(index, expr)| selectivity(expr).map(|rank| (rank, index))).min().map(|(_, index)| index);
        self.sql.push_str(if statement.includes_pages() { "1" } else { "n.kind = 'block'" });
        // Query Blocks Hold Queries, Not Notes, So No Query Lists Them.
        self.sql.push_str(" AND n.title NOT LIKE '```query%'");
        // Templates Hold No Real Notes or Tasks, Unless the Query Asks About Templates Themselves. The
        // List Is Built Once Per Query, From the Key and Parent Indexes.
        let template = Field::Property(TEMPLATE.into());
        if !statement.fields().iter().any(|field| field.value == template) {
            self.sql.push_str(if statement.includes_pages() { " AND (n.kind = 'page' OR " } else { " AND (" });
            self.sql.push_str("n.id NOT IN (SELECT node FROM query_templates))");
        }
        if let Some(block) = self.scope.block {
            self.sql.push_str(" AND n.id <> ");
            self.param(block.to_string());
        }
        if let Some(driver) = driver {
            let driver = all.remove(driver);
            let (pushed, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|expr| pushes_into(driver, expr));
            self.pushed = pushed;
            all = rest;
            self.sql.push_str(" AND ");
            self.expr(driver);
            self.correlated = true;
        }
        // Without a Driver Every Condition Is a Filter Over the Scan, Where a Lookup Is Cheapest.
        for expr in all {
            self.sql.push_str(" AND ");
            self.expr(expr);
        }
        self.correlated = false;
    }

    /// Writes the pushed conditions inside the driver's subquery, where the candidate goes by `names`.
    fn pushed(&mut self, names: Names) {
        let outer = std::mem::replace(&mut self.names, names);
        let correlated = std::mem::replace(&mut self.correlated, true);
        for expr in std::mem::take(&mut self.pushed) {
            self.sql.push_str(" AND ");
            self.expr(expr);
        }
        self.names = outer;
        self.correlated = correlated;
    }

    /// `n.id IN (SELECT node FROM {from} WHERE …)`, or as a correlated lookup, `EXISTS (SELECT 1 FROM
    /// {from} WHERE node = n.id AND …)`.
    fn member(&mut self, from: &str, condition: impl FnOnce(&mut Self)) {
        match self.correlated {
            true => {
                let _ = write!(self.sql, "EXISTS (SELECT 1 FROM {from} WHERE node = {} AND ", self.names.id);
                condition(self);
            }
            false => {
                let _ = write!(self.sql, "n.id IN (SELECT node FROM {from} d WHERE ");
                condition(self);
                self.pushed(PROPERTY_DRIVER);
            }
        }
        self.sql.push(')');
    }

    /// A property's key test: by the key index as a driver, by the node's own rows when correlated.
    fn key(&mut self, key: &str) {
        self.sql.push_str(if self.correlated { "+key = " } else { "key = " });
        self.param(key.to_owned());
    }

    fn expr(&mut self, expr: &Expr) {
        match expr {
            Expr::And(all) | Expr::Or(all) => {
                let joiner = if matches!(expr, Expr::And(_)) { " AND " } else { " OR " };
                self.sql.push('(');
                for (index, inner) in all.iter().enumerate() {
                    if index > 0 {
                        self.sql.push_str(joiner);
                    }
                    self.expr(inner);
                }
                self.sql.push(')');
            }
            Expr::Not(inner) => {
                let correlated = self.correlated;
                self.correlated = true;
                self.sql.push_str("NOT ");
                self.expr(inner);
                self.correlated = correlated;
            }
            Expr::Tag(tag) => self.tagged(tag),
            Expr::Link(title) => self.linked(title),
            Expr::Source(Source::Journals) if self.correlated => self.sql.push_str("(n.journal_day IS NOT NULL AND n.kind = 'block')"),
            Expr::Source(source) => match source {
                Source::Journals => {
                    // `CROSS` Keeps the Journals Outermost; the Planner Would Otherwise Scan Every Block.
                    self.sql
                        .push_str("n.id IN (SELECT b.id FROM pages j CROSS JOIN blocks b ON b.page = j.id WHERE j.journal_day IS NOT NULL");
                    self.pushed(JOURNALS_DRIVER);
                    self.sql.push(')');
                }
                Source::Pages => self.sql.push_str("n.kind = 'page'"),
                Source::Blocks => self.sql.push_str("n.kind = 'block'"),
                Source::Tasks => {
                    self.member(properties(kastalia_domain::task::STATUS), |builder| builder.key(kastalia_domain::task::STATUS))
                }
            },
            Expr::Contains(phrase) => {
                let _ = write!(self.sql, "{} LIKE ", self.names.title);
                self.param(format!("%{}%", escape_like(phrase)));
                self.sql.push_str(" ESCAPE '\\'");
            }
            Expr::Exists(field) => self.exists(&field.value),
            Expr::Compare { field, op, value } => self.compare(&field.value, *op, value),
            Expr::In { field, values } if matches!(field.value, Field::Property(_)) => {
                let Field::Property(key) = &field.value else { return };
                self.member(properties(key), |builder| {
                    builder.key(key);
                    builder.sql.push_str(" AND (");
                    // Exact Words Share One Index Lookup; Ranges and Numbers Test One by One.
                    let words: Vec<String> = values
                        .iter()
                        .filter_map(|value| match value {
                            Value::Text(text) | Value::Tag(text) | Value::Page(text) => Some(text.as_str()),
                            _ => None,
                        })
                        .flat_map(spellings)
                        .collect();
                    let mut first = true;
                    if !words.is_empty() {
                        builder.sql.push_str("value IN (");
                        for (index, word) in words.into_iter().enumerate() {
                            if index > 0 {
                                builder.sql.push_str(", ");
                            }
                            builder.param(word);
                        }
                        builder.sql.push(')');
                        first = false;
                    }
                    for value in values.iter().filter(|value| !matches!(value, Value::Text(_) | Value::Tag(_) | Value::Page(_))) {
                        if !first {
                            builder.sql.push_str(" OR ");
                        }
                        first = false;
                        builder.test("value", Op::Eq, value, Scale::Text);
                    }
                    if first {
                        builder.sql.push('0');
                    }
                    builder.sql.push(')');
                });
            }
            Expr::In { field, values } => {
                self.sql.push('(');
                for (index, value) in values.iter().enumerate() {
                    if index > 0 {
                        self.sql.push_str(" OR ");
                    }
                    self.compare(&field.value, Op::Eq, value);
                }
                if values.is_empty() {
                    self.sql.push('0');
                }
                self.sql.push(')');
            }
        }
    }

    fn tagged(&mut self, tag: &str) {
        let tag = normalize(tag);
        self.member("query_tags", |builder| {
            builder.sql.push_str("tag = ");
            builder.param(tag);
        });
    }

    /// Nodes linking the page by its title or any of its aliases.
    fn linked(&mut self, title: &str) {
        let names = match self.scope.resolve.and_then(|resolve| resolve(title)) {
            Some((_, names)) if !names.is_empty() => names,
            _ => vec![normalize(title)],
        };
        self.member("query_links", |builder| {
            builder.sql.push_str("target IN (");
            for (index, name) in names.into_iter().enumerate() {
                if index > 0 {
                    builder.sql.push_str(", ");
                }
                builder.param(name);
            }
            builder.sql.push(')');
        });
    }

    fn exists(&mut self, field: &Field) {
        match field {
            Field::Property(key) => self.member(properties(key), |builder| builder.key(key)),
            Field::Tags => self.member("query_tags", |builder| builder.sql.push('1')),
            Field::Page => self.sql.push_str("n.page IS NOT NULL"),
            Field::Namespace => {
                self.parent_title();
                self.sql.push_str(" IS NOT NULL");
            }
            Field::Title => self.sql.push_str("n.title <> ''"),
            Field::Created | Field::Updated | Field::Kind => self.sql.push('1'),
        }
    }

    /// `field op value`. A property compares any of its values; `!=` holds for nodes without one.
    fn compare(&mut self, field: &Field, op: Op, value: &Value) {
        match field {
            Field::Tags => {
                let tag = match value {
                    Value::Tag(tag) | Value::Text(tag) | Value::Page(tag) => tag.clone(),
                    other => plain(other),
                };
                if op == Op::Ne {
                    self.sql.push_str("NOT ");
                }
                self.tagged(&tag);
            }
            Field::Property(key) => {
                let negated = op == Op::Ne;
                let correlated = self.correlated;
                if negated {
                    self.sql.push_str("NOT ");
                    self.correlated = true;
                }
                let op = if negated { Op::Eq } else { op };
                self.member(properties(key), |builder| {
                    builder.key(key);
                    builder.sql.push_str(" AND ");
                    builder.test("value", op, value, Scale::Text);
                });
                self.correlated = correlated;
            }
            Field::Page => match value {
                Value::Page(title) => self.page_is(op, title),
                Value::This => {
                    let page = self.scope.page.map(|page| page.to_string()).unwrap_or_default();
                    self.on_page(op, page);
                }
                Value::Date(_) | Value::Range(..) => self.test("n.journal_day", op, value, Scale::JournalDay),
                other => {
                    let title = plain(other);
                    self.page_is(op, &title);
                }
            },
            Field::Namespace => self.under(op, value),
            Field::Title => self.test("n.title", op, value, Scale::Text),
            Field::Kind => self.test("n.kind", op, value, Scale::Text),
            Field::Created => self.test("n.created_at", op, value, Scale::Millis),
            Field::Updated => self.test("n.updated_at", op, value, Scale::Millis),
        }
    }

    /// The node is, or is not, on the page `page` (a page is on itself).
    fn on_page(&mut self, op: Op, page: String) {
        match (self.correlated, op == Op::Ne) {
            (_, true) => self.sql.push_str("n.page IS NOT "),
            (true, false) => self.sql.push_str("n.page = "),
            (false, false) => {
                self.sql.push_str("n.id IN (SELECT id FROM blocks WHERE page = ? UNION ALL SELECT ?)");
                self.params.push(page.clone().into());
                self.params.push(page.into());
                return;
            }
        }
        self.param(page);
    }

    /// The node's page is, or is not, the page titled `title`.
    fn page_is(&mut self, op: Op, title: &str) {
        match self.scope.resolve.and_then(|resolve| resolve(title)) {
            Some((page, _)) => self.on_page(op, page.to_string()),
            None => {
                self.sql.push_str(if op == Op::Ne { "n.page_title IS NOT " } else { "n.page_title = " });
                self.param(title.to_owned());
                self.sql.push_str(" COLLATE NOCASE");
            }
        }
    }

    /// The node's page is, or is not, the page `value` names or one filed under it at any depth.
    /// The pages are walked once per query, through the key and value index; `UNION` ends a cycle.
    fn under(&mut self, op: Op, value: &Value) {
        let page = match value {
            Value::This => self.scope.page,
            other => self.scope.resolve.and_then(|resolve| resolve(&plain(other))).map(|(page, _)| page),
        };
        let negated = op == Op::Ne;
        let Some(page) = page else {
            self.sql.push(if negated { '1' } else { '0' });
            return;
        };
        let drives = !self.correlated && !negated;
        self.sql.push_str(match (drives, negated) {
            (true, _) => "n.id IN (",
            (false, true) => "n.page NOT IN (",
            (false, false) => "n.page IN (",
        });
        self.sql.push_str("WITH RECURSIVE under (id) AS (SELECT ");
        self.param(page.to_string());
        self.sql
            .push_str(" UNION SELECT c.id FROM under JOIN properties p ON p.value_text = under.id AND p.value IS NOT NULL AND p.key = ");
        self.param(PARENT.to_owned());
        self.sql.push_str(" JOIN nodes c ON c.id = p.node AND c.kind = 'page' AND c.deleted_at IS NULL) SELECT id FROM under");
        if drives {
            self.sql.push_str(" UNION ALL SELECT b.id FROM under JOIN blocks b ON b.page = under.id");
        }
        self.sql.push(')');
    }

    /// The name of the page the node's page is filed under, or null.
    fn parent_title(&mut self) {
        self.sql.push_str(
            "(SELECT above.title FROM properties p JOIN nodes a ON a.id = p.value_text AND a.deleted_at IS NULL \
             JOIN pages above ON above.id = a.id WHERE p.node = n.page AND p.value IS NOT NULL AND +p.key = ",
        );
        self.param(PARENT.to_owned());
        self.sql.push(')');
    }

    /// `column op value`, with dates and numbers on the column's scale.
    fn test(&mut self, column: &str, op: Op, value: &Value, scale: Scale) {
        let (low, high) = match value {
            Value::Date(date) => {
                let (start, end) = date.resolve(&self.scope.context);
                (Bound::Day(start), Bound::Day(end))
            }
            Value::Range(low, high) => (self.bound(low, true), self.bound(high, false)),
            Value::Number(number) => (Bound::Number(*number), Bound::Number(*number)),
            other => {
                let text = match other {
                    Value::This => self.scope.page.map(|page| page.to_string()).unwrap_or_default(),
                    other => plain(other),
                };
                (Bound::Text(text.clone()), Bound::Text(text))
            }
        };
        let numeric = matches!(low, Bound::Number(_)) || matches!(high, Bound::Number(_));
        let is_text = matches!(low, Bound::Text(_)) && matches!(high, Bound::Text(_));
        let column = match (scale, numeric) {
            (Scale::Text, true) => format!("CAST({column} AS REAL)"),
            _ => column.to_owned(),
        };
        let collate = if is_text && matches!(op, Op::Eq | Op::Ne) { " COLLATE NOCASE" } else { "" };
        if numeric && scale == Scale::Text {
            // Text That Is Not a Number Casts to Zero, So It Is Left Out.
            let _ = write!(self.sql, "({} GLOB '*[0-9]*') AND ", column.trim_start_matches("CAST(").trim_end_matches(" AS REAL)"));
        }
        let point = low == high;
        if let (Bound::Text(text), true, Op::Eq) = (&low, point, op)
            && scale == Scale::Text
            && column == "value"
        {
            // The Key-and-Value Index Only Finds Exact Text, So Each Usual Spelling Is Looked Up.
            self.sql.push_str("value IN (");
            for (index, variant) in spellings(text).into_iter().enumerate() {
                if index > 0 {
                    self.sql.push_str(", ");
                }
                self.param(variant);
            }
            self.sql.push(')');
            return;
        }
        match op {
            Op::Eq if point => {
                let _ = write!(self.sql, "{column} = ");
                self.bound_param(&low, scale, false);
                self.sql.push_str(collate);
            }
            Op::Ne if point => {
                let _ = write!(self.sql, "{column} IS NOT ");
                self.bound_param(&low, scale, false);
                self.sql.push_str(collate);
            }
            Op::Eq | Op::Ne => {
                let _ = write!(self.sql, "{column} {}BETWEEN ", if op == Op::Ne { "NOT " } else { "" });
                self.bound_param(&low, scale, false);
                self.sql.push_str(" AND ");
                self.bound_param(&high, scale, true);
            }
            Op::Lt => {
                let _ = write!(self.sql, "{column} < ");
                self.bound_param(&low, scale, false);
            }
            Op::Ge => {
                let _ = write!(self.sql, "{column} >= ");
                self.bound_param(&low, scale, false);
            }
            Op::Le => {
                let _ = write!(self.sql, "{column} <= ");
                self.bound_param(&high, scale, true);
            }
            Op::Gt => {
                let _ = write!(self.sql, "{column} > ");
                self.bound_param(&high, scale, true);
            }
        }
    }

    fn bound(&self, value: &Value, low: bool) -> Bound {
        match value {
            Value::Date(date) => {
                let (start, end) = date.resolve(&self.scope.context);
                Bound::Day(if low { start } else { end })
            }
            Value::Number(number) => Bound::Number(*number),
            other => Bound::Text(plain(other)),
        }
    }

    /// A bound as a parameter on `scale`; a day's upper bound is its last moment.
    fn bound_param(&mut self, bound: &Bound, scale: Scale, upper: bool) {
        match (bound, scale) {
            (Bound::Day(day), Scale::Text) => self.param(day.to_text()),
            (Bound::Day(day), Scale::JournalDay) => {
                self.param(i64::from(day.year) * 10_000 + i64::from(day.month) * 100 + i64::from(day.day))
            }
            (Bound::Day(day), Scale::Millis) => {
                let start = (day.ordinal_days() + i64::from(upper)) * 86_400_000 - i64::from(self.scope.offset) * 1_000;
                self.param(if upper { start - 1 } else { start });
            }
            (Bound::Number(number), _) => self.param(*number),
            (Bound::Text(text), _) => self.param(text.clone()),
        }
    }

    /// The SQL value of a field, for a column or a group heading.
    fn value(&mut self, field: &Field) {
        match field {
            Field::Title => self.sql.push_str("n.title"),
            Field::Page => self.sql.push_str("n.page_title"),
            Field::Namespace => self.parent_title(),
            Field::Created => self.sql.push_str("n.created_at"),
            Field::Updated => self.sql.push_str("n.updated_at"),
            Field::Kind => self.sql.push_str("n.kind"),
            Field::Tags => self.sql.push_str("(SELECT group_concat('#' || tag, ' ') FROM query_tags WHERE node = n.id)"),
            Field::Property(key) => {
                let _ = write!(self.sql, "(SELECT group_concat(value, ', ') FROM {} WHERE node = n.id AND +key = ", properties(key));
                self.param(key.clone());
                self.sql.push(')');
            }
        }
    }

    /// ORDER BY: the group first, then the sort keys, then journals newest first, pages by title and
    /// blocks oldest first. Missing values sort last either way.
    fn order(&mut self, statement: &Statement) {
        let mut keys = Vec::new();
        if let Some(group) = &statement.group {
            keys.push((group.value.clone(), matches!(group.value, Field::Page)));
        }
        for key in &statement.sort {
            keys.push((key.field.value.clone(), key.descending));
        }
        for (field, descending) in keys {
            let direction = if descending { "DESC" } else { "ASC" };
            match &field {
                Field::Page => {
                    let _ = write!(self.sql, "n.journal_day {direction} NULLS LAST, lower(n.page_title) ASC, n.page ASC, ");
                }
                Field::Property(key) => {
                    let rank = rank(key);
                    // The Smallest Value Sorts Ascending, the Largest Descending, So a Multi-Valued Key Sorts by Its Ends.
                    let pick = if descending { "max" } else { "min" };
                    let sub = |builder: &mut Self, expression: &str| {
                        let _ = write!(builder.sql, "(SELECT {pick}({expression}) FROM {} WHERE node = n.id AND +key = ", properties(key));
                        builder.param(key.clone());
                        builder.sql.push(')');
                    };
                    match rank {
                        Some(rank) => {
                            sub(self, rank);
                            let _ = write!(self.sql, " {direction} NULLS LAST, ");
                        }
                        // SQLite Sorts Numbers Before Text, So One Lookup Keeps Numbers First Ascending.
                        None if !descending => {
                            sub(self, "CASE WHEN type = 'number' THEN CAST(value AS REAL) ELSE lower(value) END");
                            self.sql.push_str(" ASC NULLS LAST, ");
                        }
                        None => {
                            sub(self, "CASE WHEN type = 'number' THEN CAST(value AS REAL) END");
                            let _ = write!(self.sql, " {direction} NULLS LAST, ");
                            sub(self, "lower(value)");
                            let _ = write!(self.sql, " {direction} NULLS LAST, ");
                        }
                    }
                }
                other => {
                    let mut value = Builder::new(self.scope);
                    value.value(other);
                    let expression = if matches!(other, Field::Title) { format!("lower({})", value.sql) } else { value.sql };
                    let _ = write!(self.sql, "{expression} {direction} NULLS LAST, ");
                    self.params.extend(value.params);
                }
            }
        }
        // Ties Fall Back to Creation Order; Without a Sort, Pages Come Journals Newest First, Then by Title.
        if statement.sort.is_empty() && statement.group.is_none() {
            self.sql.push_str("n.journal_day DESC NULLS LAST, lower(n.page_title) ASC, n.page ASC, ");
        }
        self.sql.push_str("n.created_at ASC, n.id ASC");
    }
}

/// The scale a column compares on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scale {
    /// Text; dates as `YYYY-MM-DD`.
    Text,
    /// Unix milliseconds.
    Millis,
    /// A journal's day as the integer `YYYYMMDD`.
    JournalDay,
}

/// One end of a comparison.
#[derive(Clone, Debug, PartialEq)]
enum Bound {
    Day(Day),
    Number(f64),
    Text(String),
}

/* === Public Functions === */

/// The local time zone's offset from UTC in seconds right now, or zero when it cannot be read.
pub fn local_offset() -> i32 {
    time::UtcOffset::current_local_offset().map_or(0, time::UtcOffset::whole_seconds)
}

/* === Private Functions === */

/// A value as plain text: a word, a page title or a tag without its marks.
fn plain(value: &Value) -> String {
    match value {
        Value::Text(text) | Value::Page(text) | Value::Tag(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Date(_) | Value::This | Value::Range(..) => String::new(),
    }
}

/// The terms of a top-level `and`, flattened.
fn flatten<'e>(expr: &'e Expr, out: &mut Vec<&'e Expr>) {
    match expr {
        Expr::And(all) => all.iter().for_each(|inner| flatten(inner, out)),
        other => out.push(other),
    }
}

/// The view a property's values are read from; only a reserved key needs the visibility check.
fn properties(key: &str) -> &'static str {
    if kastalia_domain::plugin::reserved(key) { "query_properties" } else { "query_values" }
}

/// Whether the driver's subquery can test `expr` itself: a property driver and the journals driver
/// test other properties, and the journals driver, which reads blocks, their text too.
fn pushes_into(driver: &Expr, expr: &Expr) -> bool {
    let property = |expr: &Expr| match expr {
        Expr::Compare { field, .. } | Expr::In { field, .. } | Expr::Exists(field) => matches!(field.value, Field::Property(_)),
        Expr::Source(Source::Tasks) => true,
        _ => false,
    };
    match driver {
        Expr::Source(Source::Journals) => property(expr) || matches!(expr, Expr::Contains(_)),
        driver => property(driver) && property(expr),
    }
}

/// How few nodes a condition likely matches, lowest first, for the conditions that can drive a
/// search from an index; `None` for the rest.
fn selectivity(expr: &Expr) -> Option<u8> {
    let point = |value: &Value| matches!(value, Value::Text(_) | Value::Tag(_) | Value::Page(_) | Value::This | Value::Number(_));
    match expr {
        Expr::Compare { field, op: Op::Eq, value }
            if matches!(field.value, Field::Page) && !matches!(value, Value::Date(_) | Value::Range(..)) =>
        {
            Some(0)
        }
        Expr::Compare { field, op: Op::Eq, value } if matches!(field.value, Field::Property(_)) && point(value) => Some(2),
        Expr::In { field, values } if matches!(field.value, Field::Property(_)) && values.iter().all(point) => Some(3),
        Expr::Link(_) => Some(1),
        Expr::Tag(_)
        | Expr::Compare {
            field: Spanned { value: Field::Tags, .. },
            op: Op::Eq,
            ..
        } => Some(1),
        Expr::Compare { field, op, .. } if matches!(field.value, Field::Property(_)) && *op != Op::Ne => Some(4),
        Expr::In { field, .. } if matches!(field.value, Field::Property(_)) => Some(4),
        Expr::Compare { field, op: Op::Eq, .. } if matches!(field.value, Field::Namespace) => Some(5),
        Expr::Source(Source::Journals) => Some(5),
        Expr::Exists(Spanned { value: Field::Property(_), .. }) | Expr::Source(Source::Tasks) => Some(6),
        _ => None,
    }
}

/// The spellings of `text` an equality looks up: as written, lowercase, uppercase and capitalized.
fn spellings(text: &str) -> Vec<String> {
    let mut chars = text.chars();
    let capitalized =
        chars.next().map(|first| first.to_uppercase().chain(chars.flat_map(char::to_lowercase)).collect()).unwrap_or_default();
    let mut out = vec![text.to_owned(), text.to_lowercase(), text.to_uppercase(), capitalized];
    out.sort();
    out.dedup();
    out
}

/// The SQL rank of a property whose values have an order of their own, so `priority desc` puts
/// urgent first and `status` sorts todo, doing, done, canceled.
fn rank(key: &str) -> Option<&'static str> {
    match key {
        "priority" => Some(
            "CASE lower(value) WHEN 'urgent' THEN 4 WHEN 'high' THEN 3 WHEN 'a' THEN 3 WHEN 'medium' THEN 2 WHEN 'b' THEN 2 \
             WHEN 'low' THEN 1 WHEN 'c' THEN 1 END",
        ),
        "status" => Some(
            "CASE lower(value) WHEN 'todo' THEN 1 WHEN 'later' THEN 1 WHEN 'doing' THEN 2 WHEN 'now' THEN 2 WHEN 'done' THEN 3 \
             WHEN 'canceled' THEN 4 WHEN 'cancelled' THEN 4 ELSE 5 END",
        ),
        _ => None,
    }
}

/// A column value as shown: times as local dates.
fn text(value: Option<Sql>, field: &Field, scope: &Scope<'_>) -> Option<String> {
    match value? {
        Sql::Null => None,
        Sql::Integer(millis) if matches!(field, Field::Created | Field::Updated) => {
            let days = (millis + i64::from(scope.offset) * 1_000).div_euclid(86_400_000);
            Some(Day { year: 1970, month: 1, day: 1 }.add_days(days).to_text())
        }
        Sql::Integer(number) => Some(number.to_string()),
        Sql::Real(number) => Some(number.to_string()),
        Sql::Text(text) => Some(text),
        Sql::Blob(_) => None,
    }
}

fn escape_like(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Context as Change;
    use kastalia_domain::edits::{Op as GraphOp, PropertyChange, SetProperties};
    use kastalia_domain::query::parse;
    use kastalia_domain::{CreatePage, Edit, EditBlock, Graph, InsertBlock, Property, PropertyKind};

    struct World {
        store: Store,
        graph: Graph,
        ids: std::collections::BTreeMap<&'static str, NodeId>,
        /// Each page's empty first block, which its first block written takes.
        first: std::collections::BTreeMap<NodeId, NodeId>,
    }

    impl World {
        fn apply(&mut self, edit: impl Into<Edit>) {
            let edit = edit.into();
            edit.commit_to(&mut self.graph).unwrap();
            let ops: Vec<GraphOp> = edit.ops();
            let ids: Vec<NodeId> = ops.iter().flat_map(|op| op.touched(&self.graph)).collect();
            let context = Change {
                actor: "local",
                cause: crate::store::Cause::Edit,
                edit: "test",
                ops: &ops,
                remote: None,
                whole: false,
            };
            self.store.sync_nodes(&self.graph, ids, context).unwrap();
        }

        fn page(&mut self, name: &'static str, journal: Option<u32>) -> NodeId {
            let (page, block) = (NodeId::generate(), NodeId::generate());
            self.apply(CreatePage { page, title: name.into(), journal, block });
            self.ids.insert(name, page);
            self.first.insert(page, block);
            page
        }

        fn block(&mut self, name: &'static str, page: NodeId, text: &str, properties: &[(&str, &str, PropertyKind)]) -> NodeId {
            let id = match self.first.remove(&page) {
                Some(first) => {
                    self.apply(EditBlock { block: first, content: text.into() });
                    first
                }
                None => {
                    let id = NodeId::generate();
                    let index = self.graph.node(page).map_or(0, |page| page.children.len());
                    let order = self.graph.order_at(page, index, None);
                    self.apply(InsertBlock {
                        block: id,
                        parent: page,
                        order,
                        content: text.into(),
                    });
                    id
                }
            };
            if !properties.is_empty() {
                let changes = properties
                    .iter()
                    .map(|(key, value, kind)| PropertyChange {
                        key: (*key).into(),
                        value: Some(Property { kind: *kind, value: (*value).into() }),
                    })
                    .collect();
                self.apply(SetProperties { node: id, changes });
            }
            self.ids.insert(name, id);
            id
        }

        fn run(&self, text: &str) -> Vec<&'static str> {
            let parsed = parse(text);
            assert!(parsed.problems.is_empty(), "{text}: {:?}", parsed.problems);
            let resolve = |title: &str| {
                let id = self.graph.find_page(title)?;
                Some((id, vec![normalize(title)]))
            };
            let scope = Scope {
                resolve: Some(&resolve),
                ..Scope::new(Context::new(Day::parse("2026-12-20").unwrap()))
            };
            let results = self.store.query(&parsed.statement, &scope).unwrap();
            results.rows.iter().map(|row| self.ids.iter().find(|(_, id)| **id == row.id).map_or("?", |(name, _)| *name)).collect()
        }
    }

    fn world() -> World {
        let mut world = World {
            store: Store::open_in_memory().unwrap(),
            graph: Graph::default(),
            ids: Default::default(),
            first: Default::default(),
        };
        let text = PropertyKind::Text;
        let date = PropertyKind::Date;
        let acme = world.page("Acme", None);
        let work = world.page("Work", None);
        let day = world.page("2026-12-19", Some(20_261_219));
        world.block(
            "plan",
            work,
            "Plan the [[Acme]] launch #project",
            &[("status", "todo", text), ("deadline", "2026-12-24", date), ("priority", "high", text)],
        );
        world.block(
            "ship",
            work,
            "Ship it #project",
            &[("status", "doing", text), ("deadline", "2027-01-15", date), ("priority", "urgent", text)],
        );
        world.block("old", work, "Old work #project #archived", &[("status", "todo", text), ("deadline", "2026-12-01", date)]);
        world.block("done", acme, "Kickoff call", &[("status", "done", text)]);
        world.block("note", acme, "A note to follow up on 100% of it", &[]);
        world.block("journal", day, "Met [[Acme]] today, follow up", &[]);
        world.block("query", day, "```query\nlist where contains(\"follow up\")\n```", &[]);
        world
    }

    #[test]
    fn the_example_query_finds_open_project_work_due_soon() {
        let world = world();
        let found = world.run(
            "table title, status, deadline, priority\nfrom #project\nwhere status in (todo, doing)\n  and deadline <= today + 7d\n  and not #archived\nsort deadline asc, priority desc",
        );
        assert_eq!(found, ["plan"]);
    }

    #[test]
    fn sources_tags_links_and_text() {
        let world = world();
        assert_eq!(world.run("list from #project sort title"), ["old", "plan", "ship"]);
        assert_eq!(world.run("list from [[Acme]]"), ["journal", "plan"]);
        assert_eq!(world.run("list from journals"), ["journal"]);
        assert_eq!(world.run("list where contains(\"follow up\")"), ["journal", "note"], "the query block never lists itself");
        assert_eq!(world.run("list where contains(\"100%\")"), ["note"]);
        assert_eq!(world.run("list from pages and not journals where title = acme"), ["Acme"]);
        assert_eq!(world.run("list where page = [[Acme]] sort title"), ["note", "done"]);
        assert_eq!(world.run("list where page = yesterday"), ["journal"]);
    }

    #[test]
    fn a_namespace_holds_its_page_and_everything_filed_under_it() {
        let mut world = world();
        let (acme, work) = (world.ids["Acme"], world.ids["Work"]);
        let launch = world.page("Launch", None);
        world.block("brief", launch, "The brief", &[]);
        let file = |world: &mut World, page: NodeId, parent: NodeId| {
            let change = PropertyChange {
                key: PARENT.into(),
                value: Some(kastalia_domain::namespace::parent_property(parent)),
            };
            world.apply(SetProperties { node: page, changes: vec![change] });
        };
        file(&mut world, acme, work);
        file(&mut world, launch, acme);
        assert_eq!(world.run("list from pages where namespace = [[Work/Acme]] sort title"), ["Acme", "Launch"]);
        assert_eq!(world.run("list from pages where namespace: Work sort title"), ["Acme", "Launch", "Work"]);
        assert_eq!(world.run("list from pages where not namespace = Work and title = launch"), Vec::<&str>::new());
        assert_eq!(world.run("list from pages where namespace != [[Work/Acme]] and title in (work, acme)"), ["Work"]);
        assert_eq!(world.run("list from pages where namespace: sort title"), ["Acme", "Launch"], "filed under a page");
        assert_eq!(world.run("list where namespace = [[Work/Acme]] sort title"), ["note", "done", "brief"], "blocks go by their page");
        assert_eq!(world.run("list from #project where namespace = Work and status = doing"), ["ship"]);
        assert_eq!(world.run("list from pages where namespace = [[Nowhere]]"), Vec::<&str>::new());
        assert_eq!(world.run("list from pages where not namespace = [[Nowhere]] and title = work"), ["Work"]);
    }

    #[test]
    fn blocks_inside_templates_are_left_out_before_the_limit() {
        let mut world = world();
        let text = PropertyKind::Text;
        let kit = world.page("Kit", None);
        let meeting = world.block("meeting", kit, "Meeting", &[("template", "Meeting", text), ("status", "todo", text)]);
        let nested = NodeId::generate();
        world.apply(InsertBlock {
            block: nested,
            parent: meeting,
            order: "a".into(),
            content: "Book a room #project".into(),
        });
        world.ids.insert("room", nested);
        let status = PropertyChange {
            key: "status".into(),
            value: Some(Property { kind: text, value: "doing".into() }),
        };
        world.apply(SetProperties { node: nested, changes: vec![status] });
        let daily = world.page("Daily", None);
        world.block("morning", daily, "Plan the day #project", &[("status", "doing", text)]);
        let template = PropertyChange {
            key: "template".into(),
            value: Some(Property { kind: text, value: "Daily".into() }),
        };
        world.apply(SetProperties { node: daily, changes: vec![template] });

        assert_eq!(world.run("tasks where status = doing"), ["ship"]);
        assert_eq!(world.run("tasks where status = doing limit 1"), ["ship"], "templates never use up the limit");
        assert_eq!(world.run("list from #project sort title"), ["old", "plan", "ship"]);
        assert_eq!(world.run("list from pages where title = daily"), ["Daily"], "a template page is still a page");
        assert_eq!(world.run("list where template"), ["meeting"], "asking about templates lists them");
    }

    #[test]
    fn comparisons_lists_and_ranges() {
        let world = world();
        assert_eq!(world.run("tasks where status != done sort deadline"), ["old", "plan", "ship"]);
        assert_eq!(world.run("tasks where deadline in this-month sort deadline desc"), ["plan", "old"]);
        assert_eq!(world.run("tasks where deadline in 2026-12-02..2027-12-31 sort deadline"), ["plan", "ship"]);
        assert_eq!(world.run("tasks sort priority desc, title"), ["ship", "plan", "done", "old"]);
        assert_eq!(world.run("tasks where status in (TODO) and not deadline > 2026-12-10"), ["old"]);
        assert_eq!(world.run("list where priority"), ["plan", "ship"]);
        assert_eq!(world.run("list where created >= today - 1d and status = done"), ["done"]);
    }

    #[test]
    fn tables_carry_their_columns_and_groups() {
        let world = world();
        let parsed = parse("table title, status, created as \"Made\"\nfrom #project\ngroup by status\nlimit 2");
        let results = world.store.query(&parsed.statement, &Scope::new(Context::new(Day::parse("2026-12-20").unwrap()))).unwrap();
        assert_eq!(results.columns.len(), 3);
        assert_eq!(results.rows.len(), 2);
        assert_eq!(results.rows[0].group.as_deref(), Some("todo"), "status groups follow the task order");
        assert_eq!(results.rows[0].values[0].as_deref(), Some("Plan the [[Acme]] launch #project"));
        assert_eq!(results.rows[0].values[2].as_deref().map(str::len), Some(10));
        assert!(results.more, "a third result was cut by the limit");
        assert_eq!(world.store.property_keys().unwrap(), ["deadline", "priority", "status"]);
    }

    #[test]
    fn conditions_tested_inside_the_driver_keep_their_meaning() {
        let mut world = world();
        let (text, number) = (PropertyKind::Text, PropertyKind::Number);
        let day = world.ids["2026-12-19"];
        world.block("ten", day, "Call back, follow up", &[("status", "todo", text), ("effort", "10", number)]);
        world.block("nine", day, "Write it down", &[("status", "todo", text), ("effort", "9", number)]);
        world.block("some", day, "Follow up later", &[("status", "doing", text), ("effort", "Some", text)]);
        assert_eq!(world.run("list from journals where contains(\"follow up\") sort title"), ["ten", "some", "journal"]);
        assert_eq!(world.run("list from journals where contains(\"follow up\") and effort"), ["ten", "some"]);
        assert_eq!(world.run("tasks where status = todo and effort != 9 and contains(\"follow up\")"), ["ten"]);
        assert_eq!(world.run("tasks where status = todo and priority in (high, urgent)"), ["plan"]);
        assert_eq!(world.run("list from journals where effort sort effort"), ["nine", "ten", "some"], "numbers sort by value, before text");
        assert_eq!(world.run("list from journals where effort sort effort desc"), ["ten", "nine", "some"]);
    }

    #[test]
    fn deleted_blocks_are_never_results() {
        let mut world = world();
        let ship = world.ids["ship"];
        world.apply(kastalia_domain::DeleteBlock { block: ship });
        assert_eq!(world.run("list from #project sort title"), ["old", "plan"]);
    }
}
