/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The query language: the text of a ```` ```query ```` block, the All Pages filter, the Tasks view,
// the MCP `query` tool and the SDKs. One language everywhere, written like Dataview, a clause per
// line and indented as the writer likes:
//
//     table title, status, deadline, priority
//     from #project and [[Acme]]
//     where status in (todo, doing)
//       and deadline <= today + 7d
//       and not #archived
//     group by page
//     sort deadline asc, priority desc
//     limit 50
//
// The first word picks the view (`table` with its columns, `list` or `tasks`). Then, in any order,
// `from` names where results come from (`#tag`, `[[page]]`, `journals`, `pages`, `blocks`, joined
// with `and`, `or`, `not` and parentheses), `where` filters them, `group by`, `sort` and `limit`
// shape them. Fields are property keys plus `title`, `page`, `created`, `updated`, `tags`, `kind`
// and `namespace`, which holds for a page and everything filed under it. Dates are
// `YYYY-MM-DD` or relative to today: `today`, `yesterday`, `tomorrow`, `this-week`, `last-month`, …, moved with `+ 7d`, `- 2w`, `+ 1m` or `+ 1y`. `//` starts a comment.
//
// Parsing never gives up: a clause it cannot read becomes a [`Problem`] on its own span and the rest
// of the query still runs, so a typo underlines one line instead of blanking the results. This
// module knows nothing of SQL; `kastalia-storage` compiles a [`Statement`] against stable views.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fmt;
use std::ops::Range;

// Third Party Imports

// Local Imports
use crate::task::Day;

/* === Constants === */

/// The fence language of a query block.
pub const LANGUAGE: &str = "query";

/// The words that start a clause, or open the query as its view.
const VIEWS: [&str; 5] = ["table", "list", "tasks", "board", "calendar"];
const CLAUSES: [&str; 5] = ["from", "where", "group", "sort", "limit"];

/// The other words with a fixed meaning, highlighted as keywords.
const KEYWORDS: [&str; 9] = ["and", "or", "not", "in", "by", "asc", "desc", "as", "contains"];

/// The words `from` reads as a source.
const SOURCES: [&str; 4] = ["journals", "pages", "blocks", "tasks"];

/// The words that name a day or a span of days relative to today.
const ANCHORS: [&str; 14] = [
    "today",
    "yesterday",
    "tomorrow",
    "this-week",
    "last-week",
    "next-week",
    "this-month",
    "last-month",
    "next-month",
    "this-year",
    "last-year",
    "next-year",
    "now",
    "this-day",
];

/// The fields every node has, whatever its properties.
pub const BUILT_IN: [&str; 8] = ["title", "page", "namespace", "created", "updated", "tags", "kind", "text"];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// One lexical token of a query's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Range<usize>,
}

/// Something wrong with a query, on the span of text it is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub span: Range<usize>,
    pub message: String,
    /// A suggested fix, such as the property key a typo probably meant.
    pub hint: Option<String>,
    /// A warning still runs the query; an error drops the clause it is in.
    pub warning: bool,
}

/// A query as read: what it asks for, and what could not be read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Parsed {
    pub statement: Statement,
    pub problems: Vec<Problem>,
}

/// What a query asks for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Statement {
    pub view: View,
    /// The table's columns, in order; empty for the default columns.
    pub columns: Vec<Column>,
    pub from: Option<Expr>,
    pub filter: Option<Expr>,
    pub group: Option<Spanned<Field>>,
    pub sort: Vec<SortKey>,
    pub limit: Option<usize>,
}

/// A value with the span of text it was read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spanned<T> {
    pub value: T,
    pub span: Range<usize>,
}

/// A table column: a field, with an optional heading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Column {
    pub field: Spanned<Field>,
    pub label: Option<String>,
}

/// One key of a sort.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SortKey {
    pub field: Spanned<Field>,
    pub descending: bool,
}

/// Where a query runs: the day it counts relative dates from, and the page it sits on, for `this`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Context {
    pub today: Day,
    /// The first day of the week, as days after Monday (0 = Monday, 6 = Sunday).
    pub week_start: u8,
}

/* === Enums === */

/// The kind of a [`Token`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    /// A word: a keyword, a field, a source or a bare value.
    Word,
    Number,
    /// A number with a unit: `7d`, `2w`, `1m`, `1y`.
    Duration,
    /// `YYYY-MM-DD`.
    Date,
    /// A quoted string.
    Text,
    /// `#tag` or `#tag("Two Words")` (and `#[[Two Words]]`, as older text writes it).
    Tag,
    /// `[[page]]`.
    Page,
    /// `=`, `!=`, `<`, `<=`, `>` or `>=`.
    Operator,
    Comma,
    Open,
    Close,
    /// `..`, between the ends of a range.
    Range,
    Plus,
    Minus,
    Comment,
    /// A character the language has no use for, or an unterminated string or link.
    Unknown,
}

/// How a span of query text is highlighted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Keyword,
    Field,
    Value,
    Number,
    Date,
    Tag,
    Page,
    Function,
    Operator,
    Punctuation,
    Comment,
}

/// What a query shows its results as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    /// The real blocks, grouped by page and editable in place.
    #[default]
    List,
    /// A row per result, a column per field.
    Table,
    /// Tasks, with their status markers.
    Tasks,
}

/// A field of a node.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    /// A page's title or a block's text.
    Title,
    /// The page a block is on, or a page itself.
    Page,
    /// The page a node's page is filed under; compared, that page and everything under it.
    Namespace,
    Created,
    Updated,
    Tags,
    /// `page` or `block`.
    Kind,
    Property(String),
}

/// A condition on nodes.
#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Not(Box<Expr>),
    /// The node carries the tag, normalized without its `#`.
    Tag(String),
    /// The node links the page, as written.
    Link(String),
    Source(Source),
    /// The node's text contains the phrase, ignoring case.
    Contains(String),
    /// The field is set.
    Exists(Spanned<Field>),
    Compare {
        field: Spanned<Field>,
        op: Op,
        value: Value,
    },
    /// The field equals one of the values; a range value matches anything inside it.
    In {
        field: Spanned<Field>,
        values: Vec<Value>,
    },
}

/// A source of results named in `from`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Blocks on journal pages.
    Journals,
    Pages,
    Blocks,
    /// Blocks with a status.
    Tasks,
}

/// A comparison operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// A value compared against a field.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// A bare word or a quoted string.
    Text(String),
    Number(f64),
    Date(DateExpr),
    /// `[[page]]`, as written.
    Page(String),
    /// `#tag`, normalized.
    Tag(String),
    /// `this`: the page the query is on.
    This,
    /// `low..high`, both ends included.
    Range(Box<Value>, Box<Value>),
}

/// A date as written, resolved against [`Context::today`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DateExpr {
    pub anchor: Anchor,
    /// Shifts applied in order, such as `+ 7d`.
    pub shifts: Vec<(i64, Unit)>,
}

/// Where a date starts before its shifts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    Day(Day),
    /// Today plus this many days.
    Today(i64),
    /// The week, month or year holding today, shifted by this many of them.
    Week(i64),
    Month(i64),
    Year(i64),
}

/// The unit of a date shift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Day,
    Week,
    Month,
    Year,
}

/// What the text before the cursor expects next, for autocomplete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expect {
    /// A tag, after `#`; the range is the typed part after the `#`.
    Tag(Range<usize>),
    /// A page title, after `[[`.
    Page(Range<usize>),
    /// A field name or keyword.
    Word(Range<usize>),
    Nothing,
}

/// A parse failure, before it becomes a [`Problem`].
#[derive(Debug)]
struct Failure {
    span: Range<usize>,
    message: String,
    hint: Option<String>,
}

/* === Traits === */

/* === Implementations === */

impl Context {
    pub const fn new(today: Day) -> Self {
        Self { today, week_start: 0 }
    }
}

impl Field {
    /// The field a word names: a built-in field, or a property key.
    pub fn named(word: &str) -> Self {
        match word.to_ascii_lowercase().as_str() {
            "title" | "text" | "name" => Self::Title,
            "page" => Self::Page,
            "namespace" => Self::Namespace,
            "created" | "created-at" => Self::Created,
            "updated" | "updated-at" => Self::Updated,
            "tags" | "tag" => Self::Tags,
            "kind" => Self::Kind,
            _ => Self::Property(word.to_lowercase()),
        }
    }

    /// The field's name as written in a query.
    pub fn name(&self) -> &str {
        match self {
            Self::Title => "title",
            Self::Page => "page",
            Self::Namespace => "namespace",
            Self::Created => "created",
            Self::Updated => "updated",
            Self::Tags => "tags",
            Self::Kind => "kind",
            Self::Property(key) => key,
        }
    }

    /// The column heading: the name in Title Case, words split at `-` and `_`.
    pub fn label(&self) -> String {
        self.name()
            .split(['-', '_'])
            .filter(|word| !word.is_empty())
            .map(|word| {
                let mut chars = word.chars();
                chars.next().map(|first| first.to_uppercase().chain(chars).collect::<String>()).unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

impl Statement {
    /// The table's columns: the written ones, or the title, the page and the fields the query
    /// filters on when none are written.
    pub fn table_columns(&self) -> Vec<Column> {
        if !self.columns.is_empty() {
            return self.columns.clone();
        }
        let mut fields = vec![Field::Title, Field::Page];
        let mut add = |field: &Field| {
            if !fields.contains(field) && !matches!(field, Field::Tags | Field::Kind | Field::Namespace) {
                fields.push(field.clone());
            }
        };
        for expr in self.filter.iter() {
            expr.fields(&mut add);
        }
        fields
            .into_iter()
            .map(|field| Column {
                field: Spanned { value: field, span: 0..0 },
                label: None,
            })
            .collect()
    }

    /// Whether pages, not only blocks, can be results: `from` names `pages` or a tag.
    pub fn includes_pages(&self) -> bool {
        self.from.as_ref().is_some_and(|from| from.mentions_pages())
    }

    /// Every field the statement names, with its span, for checking against the graph's keys.
    pub fn fields(&self) -> Vec<Spanned<Field>> {
        let mut out: Vec<Spanned<Field>> = self.columns.iter().map(|column| column.field.clone()).collect();
        for expr in self.from.iter().chain(self.filter.iter()) {
            expr.spanned_fields(&mut out);
        }
        out.extend(self.group.iter().cloned());
        out.extend(self.sort.iter().map(|key| key.field.clone()));
        out
    }
}

impl Expr {
    fn fields(&self, add: &mut impl FnMut(&Field)) {
        match self {
            Self::And(all) | Self::Or(all) => all.iter().for_each(|expr| expr.fields(add)),
            Self::Not(inner) => inner.fields(add),
            Self::Exists(field) | Self::Compare { field, .. } | Self::In { field, .. } => add(&field.value),
            Self::Tag(_) | Self::Link(_) | Self::Source(_) | Self::Contains(_) => {}
        }
    }

    fn spanned_fields(&self, out: &mut Vec<Spanned<Field>>) {
        match self {
            Self::And(all) | Self::Or(all) => all.iter().for_each(|expr| expr.spanned_fields(out)),
            Self::Not(inner) => inner.spanned_fields(out),
            Self::Exists(field) | Self::Compare { field, .. } | Self::In { field, .. } => out.push(field.clone()),
            Self::Tag(_) | Self::Link(_) | Self::Source(_) | Self::Contains(_) => {}
        }
    }

    fn mentions_pages(&self) -> bool {
        match self {
            Self::And(all) | Self::Or(all) => all.iter().any(Self::mentions_pages),
            Self::Not(_) => false,
            Self::Tag(_) | Self::Source(Source::Pages) => true,
            _ => false,
        }
    }
}

impl DateExpr {
    /// The first and last day the date covers: one day, or a whole week, month or year.
    pub fn resolve(&self, context: &Context) -> (Day, Day) {
        let today = context.today;
        let (mut start, mut end) = match self.anchor {
            Anchor::Day(day) => (day, day),
            Anchor::Today(days) => (today.add_days(days), today.add_days(days)),
            Anchor::Week(weeks) => {
                let back = (i64::from(weekday(today)) - i64::from(context.week_start)).rem_euclid(7);
                let start = today.add_days(weeks * 7 - back);
                (start, start.add_days(6))
            }
            Anchor::Month(months) => {
                let first = Day { day: 1, ..today }.add_months(months);
                (first, first.add_months(1).add_days(-1))
            }
            Anchor::Year(years) => {
                let first = Day {
                    year: today.year + i32::try_from(years).unwrap_or(0),
                    month: 1,
                    day: 1,
                };
                (first, Day { month: 12, day: 31, ..first })
            }
        };
        for &(count, unit) in &self.shifts {
            let shift = |day: Day| match unit {
                Unit::Day => day.add_days(count),
                Unit::Week => day.add_days(count * 7),
                Unit::Month => day.add_months(count),
                Unit::Year => day.add_months(count * 12),
            };
            (start, end) = (shift(start), shift(end));
        }
        (start, end)
    }
}

impl fmt::Display for Op {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Eq => "=",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
        })
    }
}

impl Failure {
    fn new(span: Range<usize>, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
            hint: None,
        }
    }

    fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

/// Reads tokens into a [`Statement`].
struct Parser<'a> {
    text: &'a str,
    tokens: Vec<Token>,
    at: usize,
    problems: Vec<Problem>,
    /// Reading a filter line: terms side by side or split by commas all must hold, and a bare word
    /// finds titles holding it.
    filter: bool,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        let tokens = tokens(text).into_iter().filter(|token| token.kind != TokenKind::Comment).collect();
        Self {
            text,
            tokens,
            at: 0,
            problems: Vec::new(),
            filter: false,
        }
    }

    /// Whether the next token can start another term of a filter line.
    fn starts_term(&self) -> bool {
        match self.peek() {
            None => false,
            Some(token) => match token.kind {
                TokenKind::Close => false,
                TokenKind::Word => self.word().is_some_and(|word| !CLAUSES.contains(&word.as_str()) && word != "or"),
                _ => true,
            },
        }
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn peek_at(&self, ahead: usize) -> Option<&Token> {
        self.tokens.get(self.at + ahead)
    }

    fn text_of(&self, token: &Token) -> &'a str {
        &self.text[token.span.clone()]
    }

    /// The lowercased word at the cursor, when the next token is a word.
    fn word(&self) -> Option<String> {
        self.word_at(0)
    }

    fn word_at(&self, ahead: usize) -> Option<String> {
        let token = self.peek_at(ahead)?;
        (token.kind == TokenKind::Word).then(|| self.text_of(token).to_ascii_lowercase())
    }

    fn is_word(&self, word: &str) -> bool {
        self.word().as_deref() == Some(word)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.at).cloned();
        self.at += usize::from(token.is_some());
        token
    }

    /// Reads a closing parenthesis, when one is next.
    fn close(&mut self) -> bool {
        let closes = self.peek().is_some_and(|token| token.kind == TokenKind::Close);
        if closes {
            self.next();
        }
        closes
    }

    /// The span just after the last token read, for "expected …" at the end of the text.
    fn here(&self) -> Range<usize> {
        match self.peek() {
            Some(token) => token.span.clone(),
            None => {
                let end = self.tokens.last().map_or(0, |token| token.span.end);
                end..end
            }
        }
    }

    fn at_clause(&self) -> bool {
        self.word().is_some_and(|word| CLAUSES.contains(&word.as_str()))
    }

    fn parse(mut self) -> Parsed {
        let mut statement = Statement::default();
        if self.filter && self.peek().is_some() && !self.at_clause() && !self.word().is_some_and(|word| VIEWS.contains(&word.as_str())) {
            match self.expr(false) {
                Ok(expr) => statement.filter = Some(expr),
                Err(failure) => self.fail(failure),
            }
        }
        if let Some(word) = self.word()
            && VIEWS.contains(&word.as_str())
        {
            let token = self.next().unwrap();
            match word.as_str() {
                "table" => {
                    statement.view = View::Table;
                    match self.columns() {
                        Ok(columns) => statement.columns = columns,
                        Err(failure) => self.fail(failure),
                    }
                }
                "list" => statement.view = View::List,
                "tasks" => statement.view = View::Tasks,
                _ => {
                    self.problems.push(Problem {
                        span: token.span,
                        message: format!("The {word} view is not available yet."),
                        hint: Some("Use table, list or tasks.".into()),
                        warning: true,
                    });
                }
            }
        }
        while let Some(token) = self.peek().cloned() {
            let result = match self.word().as_deref() {
                Some("from") => {
                    self.next();
                    self.expr(true).map(|expr| statement.from = Some(and(statement.from.take(), expr)))
                }
                Some("where") => {
                    self.next();
                    self.expr(false).map(|expr| statement.filter = Some(and(statement.filter.take(), expr)))
                }
                Some("group") => {
                    self.next();
                    if self.is_word("by") {
                        self.next();
                    }
                    self.field().map(|field| statement.group = Some(field))
                }
                Some("sort") => {
                    self.next();
                    if self.is_word("by") {
                        self.next();
                    }
                    self.sort_keys().map(|keys| statement.sort = keys)
                }
                Some("limit") => {
                    self.next();
                    self.limit().map(|limit| statement.limit = Some(limit))
                }
                Some(word) if VIEWS.contains(&word) => {
                    Err(Failure::new(token.span.clone(), format!("The view comes first: move '{word}' to the first line.")))
                }
                _ => Err(self.unexpected(&token)),
            };
            if let Err(failure) = result {
                self.fail(failure);
            }
        }
        Parsed { statement, problems: self.problems }
    }

    /// Records a failure and skips to the next clause.
    fn fail(&mut self, failure: Failure) {
        self.problems.push(Problem {
            span: failure.span,
            message: failure.message,
            hint: failure.hint,
            warning: false,
        });
        // A Failure Not at a Clause Word Moves On at Least One Token, So It Cannot Loop.
        if !self.at_clause() {
            self.next();
        }
        while self.peek().is_some() && !self.at_clause() {
            self.next();
        }
    }

    fn unexpected(&self, token: &Token) -> Failure {
        let text = self.text_of(token);
        match token.kind {
            TokenKind::Unknown if text.starts_with(['"', '\'']) => Failure::new(token.span.clone(), "This string has no closing quote."),
            TokenKind::Unknown if text.starts_with("[[") => Failure::new(token.span.clone(), "This link has no closing ]]."),
            TokenKind::Word => {
                let word = text.to_ascii_lowercase();
                let failure = Failure::new(token.span.clone(), format!("Unexpected '{text}'."));
                match closest(&word, CLAUSES.iter().chain(&VIEWS).copied()) {
                    Some(near) => failure.hint(format!("Did you mean '{near}'?")),
                    None => failure.hint("A clause starts with from, where, group by, sort or limit."),
                }
            }
            _ => Failure::new(token.span.clone(), format!("Unexpected '{text}'.")),
        }
    }

    fn columns(&mut self) -> Result<Vec<Column>, Failure> {
        let mut columns = Vec::new();
        if self.peek().is_none() || self.at_clause() {
            return Ok(columns);
        }
        loop {
            let field = self.field()?;
            let label = match self.is_word("as") {
                true => {
                    self.next();
                    match self.next() {
                        Some(token) if matches!(token.kind, TokenKind::Text | TokenKind::Word) => Some(unquote(self.text_of(&token))),
                        _ => return Err(Failure::new(self.here(), "Expected a heading after 'as', such as \"Due\".")),
                    }
                }
                false => None,
            };
            columns.push(Column { field, label });
            if self.peek().is_some_and(|token| token.kind == TokenKind::Comma) {
                self.next();
                continue;
            }
            return Ok(columns);
        }
    }

    fn field(&mut self) -> Result<Spanned<Field>, Failure> {
        match self.peek().cloned() {
            Some(token) if token.kind == TokenKind::Word => {
                let word = self.text_of(&token);
                let lower = word.to_ascii_lowercase();
                if CLAUSES.contains(&lower.as_str()) || KEYWORDS.contains(&lower.as_str()) {
                    return Err(Failure::new(token.span, format!("Expected a field before '{word}'.")));
                }
                self.next();
                Ok(Spanned {
                    value: Field::named(word),
                    span: token.span,
                })
            }
            Some(token) => Err(Failure::new(token.span.clone(), format!("Expected a field, found '{}'.", self.text_of(&token)))),
            None => Err(Failure::new(self.here(), "Expected a field, such as status or deadline.")),
        }
    }

    fn sort_keys(&mut self) -> Result<Vec<SortKey>, Failure> {
        let mut keys = Vec::new();
        loop {
            let field = self.field()?;
            let descending = match self.word().as_deref() {
                Some("desc") => {
                    self.next();
                    true
                }
                Some("asc") => {
                    self.next();
                    false
                }
                _ => false,
            };
            keys.push(SortKey { field, descending });
            if self.peek().is_some_and(|token| token.kind == TokenKind::Comma) {
                self.next();
                continue;
            }
            return Ok(keys);
        }
    }

    fn limit(&mut self) -> Result<usize, Failure> {
        match self.next() {
            Some(token) if token.kind == TokenKind::Number => {
                self.text_of(&token).parse().map_err(|_| Failure::new(token.span, "The limit is a whole number, such as 50."))
            }
            Some(token) => Err(Failure::new(token.span, "The limit is a whole number, such as 50.")),
            None => Err(Failure::new(self.here(), "Expected how many results to show, such as 50.")),
        }
    }

    fn expr(&mut self, from: bool) -> Result<Expr, Failure> {
        if self.peek().is_none() || self.at_clause() {
            let what = if from { "a source, such as #tag, [[page]] or journals" } else { "a condition, such as status = todo" };
            return Err(Failure::new(self.here(), format!("Expected {what}.")));
        }
        self.or(from)
    }

    fn or(&mut self, from: bool) -> Result<Expr, Failure> {
        let mut all = vec![self.and(from)?];
        while self.is_word("or") {
            self.next();
            all.push(self.and(from)?);
        }
        Ok(if all.len() == 1 { all.pop().unwrap() } else { Expr::Or(all) })
    }

    fn and(&mut self, from: bool) -> Result<Expr, Failure> {
        let mut all = vec![self.not(from)?];
        loop {
            if self.is_word("and") {
                self.next();
            } else if self.filter && self.peek().is_some_and(|token| token.kind == TokenKind::Comma) {
                self.next();
                continue;
            } else if !(self.filter && self.starts_term()) {
                break;
            }
            all.push(self.not(from)?);
        }
        Ok(if all.len() == 1 { all.pop().unwrap() } else { Expr::And(all) })
    }

    fn not(&mut self, from: bool) -> Result<Expr, Failure> {
        if self.is_word("not") {
            self.next();
            return Ok(Expr::Not(Box::new(self.not(from)?)));
        }
        self.atom(from)
    }

    fn atom(&mut self, from: bool) -> Result<Expr, Failure> {
        let Some(token) = self.peek().cloned() else {
            return Err(Failure::new(self.here(), "Expected a condition after this."));
        };
        let text = self.text_of(&token);
        match token.kind {
            TokenKind::Open => {
                self.next();
                let inner = self.or(from)?;
                match self.close() {
                    true => Ok(inner),
                    false => Err(Failure::new(token.span, "This parenthesis is never closed.")),
                }
            }
            TokenKind::Tag => {
                self.next();
                Ok(Expr::Tag(tag_name(text)))
            }
            TokenKind::Page => {
                self.next();
                Ok(Expr::Link(page_name(text)))
            }
            TokenKind::Text => {
                self.next();
                Ok(Expr::Contains(unquote(text)))
            }
            // A Filter Line Finds Numbers and Dates in Titles, Like Words.
            TokenKind::Number | TokenKind::Date if self.filter => {
                self.next();
                Ok(Expr::Contains(text.to_owned()))
            }
            TokenKind::Word => {
                let word = text.to_ascii_lowercase();
                if word == "contains" && self.peek_at(1).is_some_and(|next| next.kind == TokenKind::Open) {
                    self.next();
                    self.next();
                    let phrase = match self.next() {
                        Some(phrase) if matches!(phrase.kind, TokenKind::Text | TokenKind::Word) => unquote(self.text_of(&phrase)),
                        _ => return Err(Failure::new(token.span, "contains takes a quoted phrase: contains(\"follow up\").")),
                    };
                    return match self.close() {
                        true => Ok(Expr::Contains(phrase)),
                        false => Err(Failure::new(token.span, "contains(…) is missing its closing parenthesis.")),
                    };
                }
                if let Some(source) = source(&word) {
                    let comparing = self.peek_at(1).is_some_and(|next| matches!(next.kind, TokenKind::Operator))
                        || self.word_at(1).as_deref() == Some("in");
                    if from || !comparing {
                        self.next();
                        return Ok(Expr::Source(source));
                    }
                }
                if self.filter && !from {
                    let condition =
                        self.peek_at(1).is_some_and(|next| next.kind == TokenKind::Operator) || self.word_at(1).as_deref() == Some("in");
                    if !condition {
                        self.next();
                        return Ok(Expr::Contains(text.to_owned()));
                    }
                }
                if from {
                    let failure = Failure::new(token.span.clone(), format!("'{text}' is not a source."));
                    return Err(match closest(&word, SOURCES.iter().copied()) {
                        Some(near) => {
                            failure.hint(format!("Did you mean '{near}'? Sources are #tag, [[page]], journals, pages and blocks."))
                        }
                        None => failure.hint("Sources are #tag, [[page]], journals, pages and blocks; filter in where."),
                    });
                }
                self.condition()
            }
            _ => Err(Failure::new(token.span, format!("Expected a condition, found '{text}'."))),
        }
    }

    /// `field`, `field op value` or `field in (values)`.
    fn condition(&mut self) -> Result<Expr, Failure> {
        let field = self.field()?;
        let Some(next) = self.peek().cloned() else { return Ok(Expr::Exists(field)) };
        if next.kind == TokenKind::Operator {
            self.next();
            // `key:` With Nothing After It Asks Only That the Property Is Set.
            if self.text_of(&next) == ":" {
                let bare = match self.peek() {
                    None => true,
                    Some(token) => {
                        matches!(token.kind, TokenKind::Comma | TokenKind::Close)
                            || self.word().is_some_and(|word| CLAUSES.contains(&word.as_str()) || ["and", "or"].contains(&word.as_str()))
                    }
                };
                if bare {
                    return Ok(Expr::Exists(field));
                }
            }
            let op = match self.text_of(&next) {
                "=" | "==" | ":" => Op::Eq,
                "!=" | "<>" => Op::Ne,
                "<" => Op::Lt,
                "<=" => Op::Le,
                ">" => Op::Gt,
                _ => Op::Ge,
            };
            let value = self.ranged_value()?;
            return Ok(Expr::Compare { field, op, value });
        }
        if self.is_word("in") {
            self.next();
            if self.peek().is_some_and(|token| token.kind == TokenKind::Open) {
                let open = self.next().unwrap();
                let mut values = vec![self.ranged_value()?];
                while self.peek().is_some_and(|token| token.kind == TokenKind::Comma) {
                    self.next();
                    values.push(self.ranged_value()?);
                }
                return match self.close() {
                    true => Ok(Expr::In { field, values }),
                    false => Err(Failure::new(open.span, "This list is never closed; end it with ).")),
                };
            }
            let value = self.ranged_value()?;
            return Ok(Expr::In { field, values: vec![value] });
        }
        if next.kind == TokenKind::Word && self.word().is_some_and(|word| ["is", "has", "like", "equals"].contains(&word.as_str())) {
            return Err(Failure::new(next.span, format!("Use = to compare: {} = …", field.value.name())));
        }
        Ok(Expr::Exists(field))
    }

    /// A value, or `low..high`.
    fn ranged_value(&mut self) -> Result<Value, Failure> {
        let low = self.value()?;
        if self.peek().is_some_and(|token| token.kind == TokenKind::Range) {
            self.next();
            let high = self.value()?;
            return Ok(Value::Range(Box::new(low), Box::new(high)));
        }
        Ok(low)
    }

    fn value(&mut self) -> Result<Value, Failure> {
        let Some(token) = self.next() else {
            return Err(Failure::new(self.here(), "Expected a value, such as todo, 3 or today."));
        };
        let text = self.text_of(&token);
        let value = match token.kind {
            TokenKind::Text => Value::Text(unquote(text)),
            TokenKind::Number => Value::Number(text.parse().map_err(|_| Failure::new(token.span.clone(), "This is not a number."))?),
            TokenKind::Tag => Value::Tag(tag_name(text)),
            TokenKind::Page => Value::Page(page_name(text)),
            TokenKind::Date => {
                let day = Day::parse(text).ok_or_else(|| Failure::new(token.span.clone(), "This is not a date on the calendar."))?;
                self.shifted(Anchor::Day(day))?
            }
            TokenKind::Word => {
                let word = text.to_ascii_lowercase();
                match anchor(&word) {
                    Some(anchor) => self.shifted(anchor)?,
                    None if word == "this" => Value::This,
                    None if CLAUSES.contains(&word.as_str()) || ["and", "or"].contains(&word.as_str()) => {
                        return Err(Failure::new(token.span, format!("Expected a value before '{text}'.")));
                    }
                    None => Value::Text(text.to_owned()),
                }
            }
            TokenKind::Minus if self.peek().is_some_and(|next| next.kind == TokenKind::Number) => {
                let number = self.next().unwrap();
                Value::Number(-self.text_of(&number).parse::<f64>().unwrap_or_default())
            }
            _ => return Err(Failure::new(token.span, format!("Expected a value, found '{text}'."))),
        };
        Ok(value)
    }

    /// A date anchor followed by any `+ 7d` or `- 2w` shifts.
    fn shifted(&mut self, anchor: Anchor) -> Result<Value, Failure> {
        let mut date = DateExpr { anchor, shifts: Vec::new() };
        while let Some(sign) = self.peek().filter(|token| matches!(token.kind, TokenKind::Plus | TokenKind::Minus)).cloned() {
            self.next();
            let Some(amount) = self.next().filter(|token| token.kind == TokenKind::Duration) else {
                return Err(Failure::new(sign.span, "Expected a duration after the sign, such as 7d, 2w, 1m or 1y."));
            };
            let text = self.text_of(&amount);
            let (count, unit) = text.split_at(text.len() - 1);
            let count: i64 = count.parse().map_err(|_| Failure::new(amount.span.clone(), "This duration is too long."))?;
            let unit = match unit {
                "d" => Unit::Day,
                "w" => Unit::Week,
                "m" => Unit::Month,
                _ => Unit::Year,
            };
            date.shifts.push((if sign.kind == TokenKind::Minus { -count } else { count }, unit));
        }
        Ok(Value::Date(date))
    }
}

/* === Public Functions === */

/// Reads a query. The statement holds every clause that could be read; the problems say what could
/// not, each on its own span.
pub fn parse(text: &str) -> Parsed {
    Parser::new(text).parse()
}

/// Reads a one-line filter, as All Pages and the Tasks view take: a `where` condition without the
/// word, whose terms all must hold when set side by side or split by commas, where `key:` asks only
/// that a property is set and a bare word finds titles holding it. Clauses may follow, and a line
/// that starts with a view or clause word is a whole query.
///
/// `#book rating >= 4, "dune" sort rating desc`
pub fn filter(text: &str) -> Parsed {
    let mut parser = Parser::new(text);
    parser.filter = true;
    parser.parse()
}

/// The filter line `line` with `term` added, so that both must hold: beside the terms it has, or as
/// a `where` clause of its own after an `or` or another clause, which `term` would else join.
pub fn narrow(line: &str, term: &str) -> String {
    let line = line.trim();
    if line.is_empty() {
        return term.to_owned();
    }
    let tokens = tokens(line);
    let word = |token: &Token| (token.kind == TokenKind::Word).then(|| line[token.span.clone()].to_ascii_lowercase());
    let clauses = tokens.first().and_then(word).is_some_and(|first| VIEWS.contains(&first.as_str()))
        || tokens.iter().filter_map(word).any(|word| word == "or" || CLAUSES.contains(&word.as_str()));
    format!("{line}{} {term}", if clauses { " where" } else { "" })
}

/// A page title as a value of the language: `[[Title]]`, or quoted when the title holds `]]`.
pub fn page_value(title: &str) -> String {
    match title.contains("]]") {
        true => format!("\"{}\"", title.replace('\\', "\\\\").replace('"', "\\\"")),
        false => format!("[[{title}]]"),
    }
}

/// Splits a query's text into tokens, comments included, covering every non-space character.
pub fn tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let Some(c) = rest.chars().next() else { break };
        let start = at;
        let (kind, len) = if c.is_whitespace() {
            at += c.len_utf8();
            continue;
        } else if rest.starts_with("//") {
            (TokenKind::Comment, rest.find('\n').unwrap_or(rest.len()))
        } else if rest.starts_with("[[") {
            match rest.find("]]") {
                Some(end) => (TokenKind::Page, end + 2),
                None => (TokenKind::Unknown, rest.find('\n').unwrap_or(rest.len())),
            }
        } else if c == '#' {
            if rest[1..].starts_with("tag(") {
                match crate::markup::call(rest, 0) {
                    Some(call) => (TokenKind::Tag, call.end),
                    None => (TokenKind::Unknown, rest.find('\n').unwrap_or(rest.len())),
                }
            } else if rest[1..].starts_with("[[") {
                match rest.find("]]") {
                    Some(end) => (TokenKind::Tag, end + 2),
                    None => (TokenKind::Unknown, rest.find('\n').unwrap_or(rest.len())),
                }
            } else {
                let len =
                    1 + rest[1..].find(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_' || c == '/')).unwrap_or(rest.len() - 1);
                (if len > 1 { TokenKind::Tag } else { TokenKind::Unknown }, len)
            }
        } else if c == '"' || c == '\'' {
            let mut end = None;
            let mut escaped = false;
            for (index, ch) in rest.char_indices().skip(1) {
                match ch {
                    _ if escaped => escaped = false,
                    '\\' => escaped = true,
                    '\n' => break,
                    _ if ch == c => {
                        end = Some(index + 1);
                        break;
                    }
                    _ => {}
                }
            }
            match end {
                Some(end) => (TokenKind::Text, end),
                None => (TokenKind::Unknown, rest.find('\n').unwrap_or(rest.len())),
            }
        } else if c.is_ascii_digit() {
            number(rest)
        } else if c.is_alphabetic() || c == '_' {
            let mut len = 0;
            let mut chars = rest.char_indices().peekable();
            while let Some((index, ch)) = chars.next() {
                let joins = ch == '-' && chars.peek().is_some_and(|(_, next)| next.is_alphabetic());
                if ch.is_alphanumeric() || ch == '_' || joins {
                    len = index + ch.len_utf8();
                } else {
                    break;
                }
            }
            (TokenKind::Word, len)
        } else {
            let two = rest.get(..2).unwrap_or("");
            match two {
                "<=" | ">=" | "!=" | "<>" | "==" => (TokenKind::Operator, 2),
                ".." => (TokenKind::Range, 2),
                _ => match c {
                    '=' | '<' | '>' | ':' => (TokenKind::Operator, 1),
                    ',' => (TokenKind::Comma, 1),
                    '(' => (TokenKind::Open, 1),
                    ')' => (TokenKind::Close, 1),
                    '+' => (TokenKind::Plus, 1),
                    '-' => (TokenKind::Minus, 1),
                    _ => (TokenKind::Unknown, c.len_utf8()),
                },
            }
        };
        at = start + len.max(1);
        out.push(Token { kind, span: start..at });
    }
    out
}

/// How each span of `text` is highlighted, in order and without overlaps.
pub fn highlights(text: &str) -> Vec<(Range<usize>, Class)> {
    let all = tokens(text);
    let mut out = Vec::with_capacity(all.len());
    // The Word Before Decides Whether a Word Is a Field or a Value.
    let mut previous: Option<(TokenKind, String)> = None;
    for (index, token) in all.iter().enumerate() {
        let word = &text[token.span.clone()];
        let lower = word.to_ascii_lowercase();
        let class = match token.kind {
            TokenKind::Comment => Class::Comment,
            TokenKind::Number | TokenKind::Duration => Class::Number,
            TokenKind::Date => Class::Date,
            TokenKind::Text => Class::Value,
            TokenKind::Tag => Class::Tag,
            TokenKind::Page => Class::Page,
            TokenKind::Operator | TokenKind::Range | TokenKind::Plus | TokenKind::Minus => Class::Operator,
            TokenKind::Comma | TokenKind::Open | TokenKind::Close | TokenKind::Unknown => Class::Punctuation,
            TokenKind::Word => {
                let next = all[index + 1..].iter().find(|token| token.kind != TokenKind::Comment);
                let after_operator = previous.as_ref().is_some_and(|(kind, word)| {
                    matches!(kind, TokenKind::Operator | TokenKind::Range | TokenKind::Comma | TokenKind::Open) && word != "sort"
                });
                if lower == "contains" && next.is_some_and(|next| next.kind == TokenKind::Open) {
                    Class::Function
                } else if VIEWS.contains(&lower.as_str()) || CLAUSES.contains(&lower.as_str()) || KEYWORDS.contains(&lower.as_str()) {
                    Class::Keyword
                } else if anchor(&lower).is_some() || lower == "this" || SOURCES.contains(&lower.as_str()) {
                    Class::Date
                } else if after_operator && in_values(&all, index, text) {
                    Class::Value
                } else {
                    Class::Field
                }
            }
        };
        if token.kind != TokenKind::Comment {
            previous = Some((token.kind, lower));
        }
        out.push((token.span.clone(), class));
    }
    out
}

/// Problems a parse cannot see: fields no node has, with the closest key the graph does have.
pub fn check(statement: &Statement, keys: &[String]) -> Vec<Problem> {
    let mut problems = Vec::new();
    for field in statement.fields() {
        let Field::Property(key) = &field.value else { continue };
        if field.span.is_empty() || keys.iter().any(|known| known.eq_ignore_ascii_case(key)) {
            continue;
        }
        let near = closest(&key.to_ascii_lowercase(), keys.iter().map(String::as_str).chain(BUILT_IN));
        problems.push(Problem {
            span: field.span.clone(),
            message: format!("No page or block has a '{key}' property."),
            hint: near.map(|near| format!("Did you mean '{near}'?")),
            warning: true,
        });
    }
    problems
}

/// What the text before `offset` expects, for autocomplete.
pub fn expect(text: &str, offset: usize) -> Expect {
    let offset = offset.min(text.len());
    let before = &text[..offset];
    if let Some(open) = before.rfind("[[")
        && !before[open..].contains("]]")
        && !before[open..].contains('\n')
    {
        return Expect::Page(open + 2..offset);
    }
    let start = before
        .char_indices()
        .rev()
        .find(|(_, c)| !(c.is_alphanumeric() || *c == '-' || *c == '_'))
        .map_or(0, |(index, c)| index + c.len_utf8());
    if before[..start].ends_with('#') {
        return Expect::Tag(start..offset);
    }
    if start < offset && before[start..].starts_with(|c: char| c.is_alphabetic()) {
        // Inside a String or a Comment Nothing Is Completed.
        let quoted = before.matches('"').count() % 2 == 1;
        let line = &before[before.rfind('\n').map_or(0, |index| index + 1)..];
        if quoted || line.contains("//") {
            return Expect::Nothing;
        }
        return Expect::Word(start..offset);
    }
    Expect::Nothing
}

/// The words a query can use where a field or keyword goes, for autocomplete.
pub fn vocabulary() -> impl Iterator<Item = &'static str> {
    VIEWS
        .iter()
        .chain(&CLAUSES)
        .chain(&KEYWORDS)
        .chain(&SOURCES)
        .chain(&ANCHORS)
        .chain(&BUILT_IN)
        .copied()
        .filter(|word| !["now", "this-day", "text"].contains(word))
}

/// The day of the week of `day`, as days after Monday.
pub fn weekday(day: Day) -> u8 {
    // 1970-01-01 Was a Thursday, Three Days After Monday.
    u8::try_from((day.ordinal_days() + 3).rem_euclid(7)).unwrap_or(0)
}

/* === Private Functions === */

fn and(previous: Option<Expr>, expr: Expr) -> Expr {
    match previous {
        Some(Expr::And(mut all)) => {
            all.push(expr);
            Expr::And(all)
        }
        Some(previous) => Expr::And(vec![previous, expr]),
        None => expr,
    }
}

/// Whether the word at `index` sits where values go: after an operator, `in (` or a comma inside
/// such a list, not in a list of columns or sort keys.
fn in_values(all: &[Token], index: usize, text: &str) -> bool {
    let mut depth = 0usize;
    for token in all[..index].iter().rev() {
        match token.kind {
            TokenKind::Operator | TokenKind::Range => return depth == 0 || depth == 1,
            TokenKind::Close => depth += 1,
            TokenKind::Open => {
                if depth == 0 {
                    return true;
                }
                depth -= 1;
            }
            TokenKind::Word => {
                let word = text[token.span.clone()].to_ascii_lowercase();
                if CLAUSES.contains(&word.as_str()) || VIEWS.contains(&word.as_str()) || word == "by" {
                    return false;
                }
                if word == "in" && depth == 0 {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn number(rest: &str) -> (TokenKind, usize) {
    let digits = |from: usize| rest[from..].find(|c: char| !c.is_ascii_digit()).map_or(rest.len(), |end| from + end);
    let end = digits(0);
    // YYYY-MM-DD
    if end == 4 && rest[end..].starts_with('-') {
        let month = digits(5);
        if month == 7 && rest[month..].starts_with('-') {
            let day = digits(8);
            if day == 10 {
                return (TokenKind::Date, 10);
            }
        }
    }
    let mut end = end;
    if rest[end..].starts_with('.') && rest[end + 1..].starts_with(|c: char| c.is_ascii_digit()) {
        end = digits(end + 1);
    }
    if let Some(unit) = rest[end..].chars().next()
        && "dwmy".contains(unit)
        && !rest[end + 1..].starts_with(|c: char| c.is_alphanumeric())
    {
        return (TokenKind::Duration, end + 1);
    }
    (TokenKind::Number, end)
}

fn source(word: &str) -> Option<Source> {
    Some(match word {
        "journals" | "journal" => Source::Journals,
        "pages" => Source::Pages,
        "blocks" => Source::Blocks,
        "tasks" => Source::Tasks,
        _ => return None,
    })
}

fn anchor(word: &str) -> Option<Anchor> {
    Some(match word {
        "today" | "now" | "this-day" => Anchor::Today(0),
        "yesterday" => Anchor::Today(-1),
        "tomorrow" => Anchor::Today(1),
        "this-week" => Anchor::Week(0),
        "last-week" => Anchor::Week(-1),
        "next-week" => Anchor::Week(1),
        "this-month" => Anchor::Month(0),
        "last-month" => Anchor::Month(-1),
        "next-month" => Anchor::Month(1),
        "this-year" => Anchor::Year(0),
        "last-year" => Anchor::Year(-1),
        "next-year" => Anchor::Year(1),
        _ => return None,
    })
}

/// A tag token's tag, normalized without `#`, brackets or the `tag` call around it.
fn tag_name(text: &str) -> String {
    if let Some(title) = crate::markup::call(text, 0).and_then(|call| call.args.and_then(unquote_typst)) {
        return crate::metadata::tag_key(&title);
    }
    let inner = text.trim_start_matches('#');
    let inner = inner.strip_prefix("[[").and_then(|inner| inner.strip_suffix("]]")).unwrap_or(inner);
    crate::metadata::tag_key(inner)
}

/// A link token's page title, as written.
fn page_name(text: &str) -> String {
    text.trim_start_matches("[[").trim_end_matches("]]").trim().to_owned()
}

/// The text of a Typst string literal that is the whole of `args`.
fn unquote_typst(args: &str) -> Option<String> {
    let args = args.trim();
    (args.len() >= 2 && args.starts_with('"') && args.ends_with('"')).then(|| unquote(args))
}

fn unquote(text: &str) -> String {
    let Some(quote) = text.chars().next().filter(|c| *c == '"' || *c == '\'') else { return text.to_owned() };
    let inner = text.strip_prefix(quote).and_then(|inner| inner.strip_suffix(quote)).unwrap_or(&text[1..]);
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.extend(chars.next()),
            _ => out.push(c),
        }
    }
    out
}

/// The candidate closest to `word` by edit distance, when it is close enough to be a typo.
fn closest<'a>(word: &str, candidates: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let limit = match word.chars().count() {
        0..=2 => 0,
        3..=5 => 1,
        _ => 2,
    };
    candidates
        .filter(|candidate| *candidate != word)
        .map(|candidate| (distance(word, &candidate.to_ascii_lowercase()), candidate))
        .filter(|(distance, _)| *distance <= limit)
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, candidate)| candidate)
}

/// The Damerau-Levenshtein distance (with adjacent swaps) between two words.
fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut rows = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in rows.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in rows[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (rows[i - 1][j] + 1).min(rows[i][j - 1] + 1).min(rows[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = best;
        }
    }
    rows[a.len()][b.len()]
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> Day {
        Day::parse(text).unwrap()
    }

    fn context() -> Context {
        // 2026-12-20 Is a Sunday.
        Context::new(day("2026-12-20"))
    }

    const EXAMPLE: &str = "table title, status, deadline, priority\n\
        from #project and [[Acme]]\n\
        where status in (todo, doing)\n  and deadline <= today + 7d\n  and not #archived\n\
        group by page\nsort deadline asc, priority desc\nlimit 50\n";

    #[test]
    fn the_example_query_reads_every_clause() {
        let parsed = parse(EXAMPLE);
        assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
        let statement = parsed.statement;
        assert_eq!(statement.view, View::Table);
        let names: Vec<&str> = statement.columns.iter().map(|column| column.field.value.name()).collect();
        assert_eq!(names, ["title", "status", "deadline", "priority"]);
        assert_eq!(statement.from, Some(Expr::And(vec![Expr::Tag("project".into()), Expr::Link("Acme".into())])));
        let Some(Expr::And(filter)) = &statement.filter else { panic!("{:?}", statement.filter) };
        assert_eq!(filter.len(), 3);
        assert!(matches!(&filter[0], Expr::In { values, .. } if values == &[Value::Text("todo".into()), Value::Text("doing".into())]));
        assert!(matches!(&filter[1], Expr::Compare { op: Op::Le, value: Value::Date(date), .. } if date.shifts == [(7, Unit::Day)]));
        assert_eq!(filter[2], Expr::Not(Box::new(Expr::Tag("archived".into()))));
        assert_eq!(statement.group.clone().map(|group| group.value), Some(Field::Page));
        assert_eq!(statement.sort.len(), 2);
        assert!(statement.sort[1].descending);
        assert_eq!(statement.limit, Some(50));
        assert!(statement.includes_pages());
    }

    #[test]
    fn other_shapes_read_too() {
        let list = parse("list\nfrom journals\nwhere created >= this-week and contains(\"follow up\")");
        assert!(list.problems.is_empty(), "{:?}", list.problems);
        assert_eq!(list.statement.from, Some(Expr::Source(Source::Journals)));
        assert!(!list.statement.includes_pages());
        let tasks = parse("tasks\nwhere status = doing");
        assert!(tasks.problems.is_empty());
        assert_eq!(tasks.statement.view, View::Tasks);
        let bare = parse("#project \"follow up\"");
        assert!(!bare.problems.is_empty(), "a bare condition needs where");
        let filter = parse("where #project or (\"follow up\" and kind = page)");
        assert!(filter.problems.is_empty(), "{:?}", filter.problems);
        assert_eq!(filter.statement.view, View::List);
    }

    #[test]
    fn a_bad_clause_is_a_problem_on_its_line_and_the_rest_still_reads() {
        let text = "table title\nfrom #a\nwhere status in (todo\nsort deadline\nlimit ten";
        let parsed = parse(text);
        assert_eq!(parsed.problems.len(), 2, "{:?}", parsed.problems);
        assert_eq!(&text[parsed.problems[0].span.clone()], "(");
        assert_eq!(&text[parsed.problems[1].span.clone()], "ten");
        assert_eq!(parsed.statement.from, Some(Expr::Tag("a".into())));
        assert_eq!(parsed.statement.sort.len(), 1);
        assert!(parsed.statement.filter.is_none());
    }

    #[test]
    fn typos_get_hints() {
        let parsed = parse("list\nwher status = todo");
        assert_eq!(parsed.problems[0].hint.as_deref(), Some("Did you mean 'where'?"));
        let parsed = parse("list from jornals");
        assert!(parsed.problems[0].hint.as_deref().unwrap().starts_with("Did you mean 'journals'?"));
        let statement = parse("table statsu where statsu = todo").statement;
        let problems = check(&statement, &["status".into(), "deadline".into()]);
        assert_eq!(problems.len(), 2);
        assert_eq!(problems[0].message, "No page or block has a 'statsu' property.");
        assert_eq!(problems[0].hint.as_deref(), Some("Did you mean 'status'?"));
        assert!(problems[0].warning);
        assert!(check(&parse("table title, page where status").statement, &["status".into()]).is_empty());
    }

    #[test]
    fn relative_dates_resolve_against_today() {
        let context = context();
        let date = |text: &str| match parse(&format!("where deadline = {text}")).statement.filter {
            Some(Expr::Compare { value: Value::Date(date), .. }) => date.resolve(&context),
            other => panic!("{other:?}"),
        };
        assert_eq!(date("today"), (day("2026-12-20"), day("2026-12-20")));
        assert_eq!(date("today + 7d"), (day("2026-12-27"), day("2026-12-27")));
        assert_eq!(date("today-1w"), (day("2026-12-13"), day("2026-12-13")));
        assert_eq!(date("yesterday"), (day("2026-12-19"), day("2026-12-19")));
        assert_eq!(date("this-week"), (day("2026-12-14"), day("2026-12-20")));
        assert_eq!(date("next-week"), (day("2026-12-21"), day("2026-12-27")));
        assert_eq!(date("last-month"), (day("2026-11-01"), day("2026-11-30")));
        assert_eq!(date("this-year"), (day("2026-01-01"), day("2026-12-31")));
        assert_eq!(date("2026-02-01 + 1m"), (day("2026-03-01"), day("2026-03-01")));
        assert_eq!(weekday(day("2026-12-21")), 0);
    }

    #[test]
    fn ranges_and_lists_read_as_values() {
        let parsed = parse("where deadline in today..today+7d and priority in (high, urgent) and estimate > -2.5");
        assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
        let Some(Expr::And(all)) = parsed.statement.filter else { panic!() };
        assert!(matches!(&all[0], Expr::In { values, .. } if matches!(values[0], Value::Range(..))));
        assert!(matches!(&all[2], Expr::Compare { value: Value::Number(n), .. } if *n == -2.5));
    }

    #[test]
    fn tokens_cover_the_text() {
        let text = "where #tag(\"Big Tag\") and [[Acme Corp]] != \"a \\\" b\" // done\n";
        let kinds: Vec<TokenKind> = tokens(text).into_iter().map(|token| token.kind).collect();
        assert_eq!(
            kinds,
            [TokenKind::Word, TokenKind::Tag, TokenKind::Word, TokenKind::Page, TokenKind::Operator, TokenKind::Text, TokenKind::Comment]
        );
        assert_eq!(parse("where #tag(\"Big Tag\")").statement.filter, Some(Expr::Tag("big tag".into())));
        assert_eq!(parse("where #[[Big Tag]]").statement.filter, Some(Expr::Tag("big tag".into())), "as older text writes it");
    }

    #[test]
    fn highlights_tell_fields_from_values() {
        let text = "table title, status\nwhere status in (todo, doing) and due < today\nsort due desc";
        let classes: Vec<(&str, Class)> = highlights(text).into_iter().map(|(span, class)| (&text[span], class)).collect();
        let class = |word: &str, nth: usize| classes.iter().filter(|(text, _)| *text == word).nth(nth).unwrap().1;
        assert_eq!(class("table", 0), Class::Keyword);
        assert_eq!(class("title", 0), Class::Field);
        assert_eq!(class("status", 1), Class::Field);
        assert_eq!(class("todo", 0), Class::Value);
        assert_eq!(class("doing", 0), Class::Value);
        assert_eq!(class("due", 1), Class::Field);
        assert_eq!(class("today", 0), Class::Date);
    }

    #[test]
    fn autocomplete_knows_what_comes_next() {
        assert_eq!(expect("from #pro", 9), Expect::Tag(6..9));
        assert_eq!(expect("from [[Ac", 9), Expect::Page(7..9));
        assert_eq!(expect("where sta", 9), Expect::Word(6..9));
        assert_eq!(expect("where x = \"sta", 14), Expect::Nothing);
        assert_eq!(expect("where ", 6), Expect::Nothing);
    }

    #[test]
    fn labels_are_title_case() {
        assert_eq!(Field::named("due-date").label(), "Due Date");
        assert_eq!(Field::named("Created").label(), "Created");
        assert_eq!(Field::named("text"), Field::Title);
    }

    #[test]
    fn default_table_columns_follow_the_filter() {
        let statement = parse("table where status = todo and deadline < today").statement;
        let names: Vec<String> = statement.table_columns().into_iter().map(|column| column.field.value.name().to_owned()).collect();
        assert_eq!(names, ["title", "page", "status", "deadline"]);
    }

    #[test]
    fn nothing_typed_is_a_list_of_everything() {
        let parsed = parse("  // just a comment\n");
        assert!(parsed.problems.is_empty());
        assert_eq!(parsed.statement, Statement::default());
    }

    #[test]
    fn filter_lines_read_side_by_side_terms() {
        let parsed = filter("#book Rating: 5, status:, dune  messiah sort rating desc");
        assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
        let property = |key: &str| Spanned {
            value: Field::Property(key.into()),
            span: 0..0,
        };
        let Some(Expr::And(terms)) = &parsed.statement.filter else { panic!("{:?}", parsed.statement.filter) };
        assert_eq!(terms.len(), 5);
        assert_eq!(terms[0], Expr::Tag("book".into()));
        assert!(
            matches!(&terms[1], Expr::Compare { field, op: Op::Eq, value: Value::Number(_) } if field.value == property("rating").value)
        );
        assert!(matches!(&terms[2], Expr::Exists(field) if field.value == property("status").value));
        assert_eq!(terms[3..], [Expr::Contains("dune".into()), Expr::Contains("messiah".into())]);
        assert_eq!(parsed.statement.sort.len(), 1);
        assert_eq!(filter("  ").statement, Statement::default());
        let whole = filter("from journals where status = todo");
        assert!(whole.problems.is_empty(), "{:?}", whole.problems);
        assert_eq!(whole.statement.from, Some(Expr::Source(Source::Journals)));
        assert!(matches!(&filter("Page 0999").statement.filter, Some(Expr::And(terms)) if terms[1] == Expr::Contains("0999".into())));
        let either = filter("status in (todo, doing) or #urgent");
        assert!(matches!(either.statement.filter, Some(Expr::Or(_))), "{:?}", either.statement.filter);
    }

    #[test]
    fn a_term_added_to_a_filter_line_must_hold_too() {
        let hide = format!("not namespace = {}", page_value("Projects/Acme"));
        assert_eq!(narrow("  ", &hide), "not namespace = [[Projects/Acme]]");
        assert_eq!(narrow("#book dune", &hide), "#book dune not namespace = [[Projects/Acme]]");
        for line in ["#book dune", "#book or #film", "#book sort title", "from #book", "list", "#book or #film where not #seen"] {
            let parsed = filter(&narrow(line, &hide));
            assert!(parsed.problems.is_empty(), "{line}: {:?}", parsed.problems);
            let last = match parsed.statement.filter {
                Some(Expr::And(terms)) => terms.last().cloned(),
                only => only,
            };
            let Some(Expr::Not(inner)) = last else { panic!("{line}: {last:?}") };
            assert!(matches!(*inner, Expr::Compare { ref field, op: Op::Eq, .. } if field.value == Field::Namespace), "{line}");
        }
        let odd = filter(&format!("page = {}", page_value("a \"b\" [[c]]")));
        assert!(matches!(&odd.statement.filter, Some(Expr::Compare { value: Value::Text(title), .. }) if title == "a \"b\" [[c]]"));
    }

    #[test]
    fn a_colon_compares_like_equals() {
        let parsed = parse("where status: todo");
        assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
        assert!(matches!(parsed.statement.filter, Some(Expr::Compare { op: Op::Eq, .. })));
    }
}
