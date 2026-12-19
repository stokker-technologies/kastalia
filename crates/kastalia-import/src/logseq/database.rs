/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Reads a Logseq DB graph (`db.sqlite`) into an outline. The file holds a Datascript database: the
// `kvs` table stores B-tree nodes as transit, the row at address 0 names the root of the entity index,
// and the row at address 1 holds datoms added since the tree was last written. Written from the stored
// data, not from Logseq's or Datascript's code.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

// Third Party Imports
use rusqlite::{Connection, OpenFlags, OptionalExtension};

// Local Imports
use crate::error::{Error, Result};
use crate::markup;
use crate::outline::{Block, Outline, Page};
use crate::task;
use crate::transit::{self, Value};
use kastalia_domain::graph::FAVORITE;
use kastalia_domain::task::{STATUS, Status};
use kastalia_domain::{Entry, Property, PropertyKind};

/* === Constants === */

/// The schema majors this reader understands, as `logseq.kv/schema-version` gives them.
const SUPPORTED: &[i64] = &[65];

/// The file a Logseq DB graph keeps in its folder.
const FILE: &str = "db.sqlite";

const ROOT: i64 = 0;
const TAIL: i64 = 1;

/// Class tags that make an entity a page.
const PAGE_CLASSES: &[&str] = &["logseq.class/Page", "logseq.class/Journal"];

/// Built-in properties carried over as Kastalia properties, with the key they get.
const PROPERTIES: &[(&str, &str)] = &[
    ("logseq.property/status", "status"),
    ("logseq.property/priority", "priority"),
    ("logseq.property/deadline", "deadline"),
    ("logseq.property/scheduled", "scheduled"),
];

/// Built-in properties people see in Logseq that Kastalia does not have yet, with how the report names them.
const UNSUPPORTED: &[(&str, &str)] = &[
    ("logseq.property/icon", "page icons"),
    ("logseq.property/query", "queries"),
    ("logseq.property.asset/type", "assets"),
    ("logseq.property.pdf/hl-page", "PDF highlights"),
];

/// The hidden page whose blocks link the pages Logseq shows as favorites.
const FAVORITES: &str = "$$$favorites";

/// The most pages a namespaced title is read through, so a loop of parents still ends.
const MAX_NAMESPACE_DEPTH: usize = 64;

/// Blocks Logseq makes for its own views and property values, which are not notes.
const INTERNAL_BLOCKS: &[&str] =
    &["logseq.property/view-for", "logseq.property.view/feature-type", "logseq.property/created-from-property"];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// One stored fact: entity, attribute, value and the transaction that added it.
struct Datom {
    entity: i64,
    attribute: String,
    value: Value,
    tx: i64,
}

/// The current facts, by entity and attribute.
struct Database {
    entities: HashMap<i64, HashMap<String, Vec<(Value, i64)>>>,
    by_uuid: HashMap<u128, i64>,
    by_ident: HashMap<String, i64>,
    skipped: BTreeMap<String, usize>,
    /// Status changes by block, gathered on first use.
    history: Option<HashMap<i64, Vec<(i64, Status)>>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Database {
    fn new(datoms: Vec<Datom>) -> Self {
        let mut entities: HashMap<i64, HashMap<String, Vec<(Value, i64)>>> = HashMap::new();
        for datom in datoms {
            let values = entities.entry(datom.entity).or_default().entry(datom.attribute).or_default();
            if datom.tx < 0 {
                values.retain(|(value, _)| *value != datom.value);
            } else if !values.iter().any(|(value, _)| *value == datom.value) {
                values.push((datom.value, datom.tx));
            }
        }
        let mut by_uuid = HashMap::new();
        let mut by_ident = HashMap::new();
        for (entity, attributes) in &entities {
            if let Some(Value::Uuid(uuid)) = latest(attributes, "block/uuid") {
                by_uuid.insert(*uuid, *entity);
            }
            if let Some(Value::Keyword(ident)) = latest(attributes, "db/ident") {
                by_ident.insert(ident.clone(), *entity);
            }
        }
        Self {
            entities,
            by_uuid,
            by_ident,
            skipped: BTreeMap::new(),
            history: None,
        }
    }

    /// The newest value of a single-valued attribute.
    fn one(&self, entity: i64, attribute: &str) -> Option<&Value> {
        latest(self.entities.get(&entity)?, attribute)
    }

    fn many(&self, entity: i64, attribute: &str) -> impl Iterator<Item = &Value> {
        self.entities.get(&entity).and_then(|attributes| attributes.get(attribute)).into_iter().flatten().map(|(value, _)| value)
    }

    fn has(&self, entity: i64, attribute: &str) -> bool {
        self.many(entity, attribute).next().is_some()
    }

    fn title(&self, entity: i64) -> Option<&str> {
        self.one(entity, "block/title").and_then(Value::as_str)
    }

    /// A page's title with the pages it is filed under, as `Projects/Acme` for `Acme` under
    /// `Projects`. Logseq links a namespaced page to its parent page with `block/parent`; a block's
    /// parent is never a page this way, since a block also has `block/page`.
    fn page_title(&self, entity: i64) -> Option<String> {
        let mut parts = vec![self.title(entity)?.trim().to_owned()];
        let mut current = entity;
        while parts.len() <= MAX_NAMESPACE_DEPTH && !self.has(current, "block/page") {
            let Some(parent) = self.one(current, "block/parent").and_then(Value::as_int) else { break };
            // Logseq Files Top-Level Namespaces Under Its Built-In Library Page, Which Is No Namespace.
            let built_in = self.one(parent, "logseq.property/built-in?").and_then(Value::as_bool) == Some(true);
            if parent == entity || built_in || self.has(parent, "block/page") {
                break;
            }
            let Some(title) = self.title(parent).map(str::trim).filter(|title| !title.is_empty()) else { break };
            parts.push(title.to_owned());
            current = parent;
        }
        parts.reverse();
        Some(parts.join("/"))
    }

    fn ident(&self, entity: i64) -> Option<&str> {
        self.one(entity, "db/ident").and_then(Value::as_keyword)
    }

    fn skip(&mut self, kind: &str) {
        *self.skipped.entry(kind.to_owned()).or_default() += 1;
    }

    /// Refuses a schema this reader was not written against.
    fn check_schema(&self) -> Result<()> {
        let version = self.by_ident.get("logseq.kv/schema-version").and_then(|entity| self.one(*entity, "kv/value"));
        let (major, found) = match version {
            Some(Value::Map(_)) => {
                let version = version.unwrap_or(&Value::Null);
                let major = version.get("major").and_then(Value::as_int);
                let minor = version.get("minor").and_then(Value::as_int);
                (major, format!("{}.{}", major.unwrap_or_default(), minor.unwrap_or_default()))
            }
            Some(Value::Int(major)) => (Some(*major), major.to_string()),
            Some(Value::String(text)) => (text.split('.').next().and_then(|major| major.parse().ok()), text.clone()),
            _ => (None, "unknown".to_owned()),
        };
        match major {
            Some(major) if SUPPORTED.contains(&major) => Ok(()),
            _ => Err(Error::UnsupportedSchema { found, supported: "65" }),
        }
    }

    fn outline(mut self) -> Outline {
        let mut children: HashMap<i64, Vec<(String, i64)>> = HashMap::new();
        for (entity, attributes) in &self.entities {
            let parent = latest(attributes, "block/parent").and_then(Value::as_int);
            let order = latest(attributes, "block/order").and_then(Value::as_str);
            if let (Some(parent), Some(order)) = (parent, order)
                && attributes.contains_key("block/page")
            {
                children.entry(parent).or_default().push((order.to_owned(), *entity));
            }
        }
        for siblings in children.values_mut() {
            // Logseq's Order Keys Compare as Strings, as Kastalia's Do.
            siblings.sort();
        }
        let favorites: HashSet<i64> = self
            .entities
            .keys()
            .copied()
            .filter(|entity| self.title(*entity) == Some(FAVORITES))
            .flat_map(|page| children.get(&page).into_iter().flatten().map(|(_, block)| *block))
            .filter_map(|block| self.one(block, "block/link").and_then(Value::as_int))
            .collect();
        let mut pages: Vec<i64> = self
            .entities
            .keys()
            .copied()
            .filter(|entity| self.title(*entity).is_some_and(|title| !title.trim().is_empty()))
            .filter(|entity| self.one(*entity, "logseq.property/hide?").and_then(Value::as_bool) != Some(true))
            .filter(|entity| {
                self.many(*entity, "block/tags")
                    .any(|tag| tag.as_int().and_then(|tag| self.ident(tag)).is_some_and(|ident| PAGE_CLASSES.contains(&ident)))
            })
            .collect();
        pages
            .sort_by_key(|entity| (self.one(*entity, "block/journal-day").and_then(Value::as_int), self.title(*entity).map(str::to_owned)));
        let mut outline = Outline::default();
        for entity in pages {
            let blocks = self.blocks(entity, &children);
            let built_in = self.one(entity, "logseq.property/built-in?").and_then(Value::as_bool) == Some(true);
            if built_in && blocks.is_empty() {
                continue;
            }
            let journal = self.one(entity, "block/journal-day").and_then(Value::as_int).and_then(|day| u32::try_from(day).ok());
            let title = match journal.and_then(journal_title) {
                Some(title) => title,
                None => self.page_title(entity).unwrap_or_default(),
            };
            let mut properties = self.properties(entity);
            if favorites.contains(&entity) {
                properties.push(Entry {
                    key: FAVORITE.to_owned(),
                    value: Property {
                        kind: PropertyKind::Checkbox,
                        value: "true".to_owned(),
                    },
                });
            }
            outline.pages.push(Page {
                source: self.source(entity),
                title,
                journal,
                properties,
                blocks,
            });
        }
        outline.skipped = std::mem::take(&mut self.skipped);
        outline
    }

    fn blocks(&mut self, parent: i64, children: &HashMap<i64, Vec<(String, i64)>>) -> Vec<Block> {
        let mut blocks = Vec::new();
        for (_, entity) in children.get(&parent).into_iter().flatten() {
            let entity = *entity;
            if INTERNAL_BLOCKS.iter().any(|attribute| self.has(entity, attribute)) {
                continue;
            }
            let source = self.source(entity);
            let (content, planned) = self.content(entity, &source);
            let collapsed = self.one(entity, "block/collapsed?").and_then(Value::as_bool) == Some(true);
            let properties = self.task_properties(entity, &source, planned);
            let children = self.blocks(entity, children);
            blocks.push(Block {
                source,
                content,
                collapsed,
                properties,
                children,
                files: Vec::new(),
            });
        }
        blocks
    }

    /// The block's text in Kastalia markup, with references to other blocks and pages resolved to
    /// titles and its tags written after it.
    /// The block's text in Kastalia markup, and the task properties its Markdown task syntax gave.
    fn content(&mut self, entity: i64, source: &str) -> (String, Vec<Entry>) {
        // An Embed Is a Block Linking to What It Embeds, With No Text of Its Own.
        if let Some(link) = self.one(entity, "block/link").and_then(Value::as_int)
            && self.title(entity).is_none_or(|title| title.trim().is_empty())
        {
            let embed = match self.one(link, "block/uuid") {
                Some(Value::Uuid(uuid)) if self.has(link, "block/page") => Some(markup_embed_block(*uuid)),
                _ => self.page_title(link).map(|title| kastalia_domain::markup::page_embed(&title)),
            };
            if let Some(embed) = embed {
                return (embed, Vec::new());
            }
        }
        let title = self.title(entity).unwrap_or_default().to_owned();
        let parsed = task::from_markdown(&self.resolve(&title), source);
        let mut text = markup::from_markdown(&parsed.text);
        // A Bare Tag Is Letters and Digits Only; Logseq's Looser Ones Such as `#to-do` Keep Their Title in Brackets.
        if let Some(bracketed) = kastalia_domain::markup::bracket_loose_tags(&text) {
            text = bracketed;
        }
        // Built-in Classes Such as Task or Query Are Logseq Features, Not Tags People Wrote.
        let tags: Vec<String> = self
            .many(entity, "block/tags")
            .filter_map(|tag| tag.as_int())
            .filter(|tag| self.one(*tag, "logseq.property/built-in?").and_then(Value::as_bool) != Some(true))
            .filter_map(|tag| self.title(tag).map(str::to_owned))
            .collect();
        for tag in tags {
            text.push(' ');
            text.push_str(&kastalia_domain::markup::tag_markup(&tag));
        }
        // Logseq Keeps Headings and Numbered Lists as Properties; Kastalia Writes Them as Typst Block Markup.
        let heading = self.one(entity, "logseq.property/heading").and_then(|value| match value.as_int() {
            Some(level) => usize::try_from(level).ok().filter(|level| (1..=6).contains(level)),
            None => (value.as_bool() == Some(true)).then_some(2),
        });
        if let Some(level) = heading {
            text = format!("{} {text}", "=".repeat(level));
        } else if self.has(entity, "logseq.property/order-list-type") {
            text = format!("+ {text}");
        }
        (text, parsed.properties)
    }

    /// The block's properties with Logseq's status and priority in Kastalia's values, the task syntax
    /// its text held where the database has no value, and time log entries from its status history.
    fn task_properties(&mut self, entity: i64, source: &str, planned: Vec<Entry>) -> Vec<Entry> {
        let mut properties: Vec<Entry> = self.properties(entity).into_iter().map(task::normalize).collect();
        for entry in planned {
            if !properties.iter().any(|existing| existing.key == entry.key) {
                properties.push(entry);
            }
        }
        let current = properties.iter().find(|entry| entry.key == STATUS).and_then(|entry| Status::parse(&entry.value.value));
        if current.is_some() && !properties.iter().any(|entry| entry.key.starts_with("logbook/")) {
            let history = self.status_history(entity);
            properties.extend(task::clocks_from_history(source, history, current));
        }
        properties.sort_by(|left, right| left.key.cmp(&right.key));
        properties
    }

    /// The status changes Logseq recorded for a block, as `(Unix milliseconds, status)`.
    fn status_history(&mut self, entity: i64) -> Vec<(i64, Status)> {
        if self.history.is_none() {
            let mut history: HashMap<i64, Vec<(i64, Status)>> = HashMap::new();
            let status_property = self.by_ident.get("logseq.property/status").copied();
            for attributes in self.entities.values() {
                let (Some(Value::Int(block)), Some(Value::Int(property))) =
                    (latest(attributes, "logseq.property.history/block"), latest(attributes, "logseq.property.history/property"))
                else {
                    continue;
                };
                if Some(*property) != status_property {
                    continue;
                }
                let Some(Value::Int(at)) = latest(attributes, "block/created-at") else { continue };
                let Some(Value::Int(value)) = latest(attributes, "logseq.property.history/ref-value") else { continue };
                let status = self
                    .title(*value)
                    .and_then(Status::parse)
                    .or_else(|| self.ident(*value).and_then(|ident| ident.rsplit('.').next()).and_then(Status::parse));
                if let Some(status) = status {
                    history.entry(*block).or_default().push((*at, status));
                }
            }
            self.history = Some(history);
        }
        self.history.as_ref().and_then(|history| history.get(&entity)).cloned().unwrap_or_default()
    }

    /// Replaces `[[uuid]]` references to pages with `[[Title]]`, and to blocks with `((uuid))`.
    fn resolve(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find("[[") {
            out.push_str(&rest[..start]);
            let after = &rest[start + 2..];
            let uuid = after.get(..36).filter(|_| after[36..].starts_with("]]"));
            let parsed = uuid.and_then(|uuid| u128::from_str_radix(&uuid.replace('-', ""), 16).ok());
            let entity = parsed.and_then(|uuid| self.by_uuid.get(&uuid));
            // A Block Is Referenced by Its Id, Which the Import Rewrites to the Imported Block's.
            if let (Some(uuid), Some(entity)) = (parsed, entity)
                && self.has(*entity, "block/page")
            {
                out.push_str(&kastalia_domain::markup::block_ref(kastalia_domain::NodeId(uuid)));
                rest = &after[38..];
                continue;
            }
            let title = entity.and_then(|entity| self.page_title(*entity));
            match title {
                Some(title) => {
                    out.push_str("[[");
                    out.push_str(&title);
                    out.push_str("]]");
                    rest = &after[38..];
                }
                None => {
                    out.push_str("[[");
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        out
    }

    /// The entity's user properties and the built-in ones Kastalia carries, as Kastalia properties.
    fn properties(&mut self, entity: i64) -> Vec<Entry> {
        let attributes: Vec<String> = self.entities.get(&entity).map(|attributes| attributes.keys().cloned().collect()).unwrap_or_default();
        let mut entries = Vec::new();
        for attribute in attributes {
            if let Some((_, kind)) = UNSUPPORTED.iter().find(|(name, _)| *name == attribute) {
                self.skip(kind);
                continue;
            }
            let key = match PROPERTIES.iter().find(|(name, _)| *name == attribute) {
                Some((_, key)) => (*key).to_owned(),
                None if attribute.starts_with("user.property/") => self
                    .by_ident
                    .get(&attribute)
                    .and_then(|property| self.title(*property))
                    .map_or_else(|| attribute.trim_start_matches("user.property/").to_owned(), str::to_owned),
                None => continue,
            };
            if let Some(value) = self.value(&attribute, entity) {
                entries.push(Entry { key, value });
            }
        }
        entries.sort_by(|left, right| left.key.cmp(&right.key));
        entries
    }

    /// One property's value. References read as the referenced title and datetimes as dates; several
    /// values join into one text.
    fn value(&self, attribute: &str, entity: i64) -> Option<Property> {
        let property = self.by_ident.get(attribute).copied();
        let kind =
            property.and_then(|property| self.one(property, "logseq.property/type")).and_then(Value::as_keyword).unwrap_or("default");
        let reference = property.and_then(|property| self.one(property, "db/valueType")).and_then(Value::as_keyword) == Some("db.type/ref");
        let values: Vec<&Value> = self.many(entity, attribute).collect();
        if let [single] = values.as_slice() {
            match (kind, single) {
                ("datetime", Value::Int(millis)) => return date(*millis).map(|value| Property { kind: PropertyKind::Date, value }),
                ("number", Value::Int(number)) if !reference => {
                    return Some(Property {
                        kind: PropertyKind::Number,
                        value: number.to_string(),
                    });
                }
                ("checkbox", Value::Bool(checked)) => {
                    return Some(Property {
                        kind: PropertyKind::Checkbox,
                        value: checked.to_string(),
                    });
                }
                _ => {}
            }
        }
        let texts: Vec<String> = values
            .iter()
            .filter_map(|value| match value {
                Value::Int(target) if reference => self.title(*target).map(|title| markup::from_markdown(&self.resolve(title))),
                Value::Int(number) => Some(number.to_string()),
                Value::Float(number) => Some(number.to_string()),
                Value::String(text) => Some(text.clone()),
                Value::Bool(checked) => Some(checked.to_string()),
                Value::Keyword(name) => Some(name.clone()),
                _ => None,
            })
            .collect();
        (!texts.is_empty()).then(|| Property {
            kind: PropertyKind::Text,
            value: texts.join(", "),
        })
    }

    fn source(&self, entity: i64) -> String {
        match self.one(entity, "block/uuid") {
            Some(Value::Uuid(uuid)) => format!("{uuid:032x}"),
            _ => format!("entity/{entity}"),
        }
    }
}

/* === Public Functions === */

/// Reads the Logseq DB graph at `path`: its `db.sqlite`, or the graph folder holding it. The file is
/// opened read-only, so Logseq may keep it open.
pub fn read(path: &Path) -> Result<Outline> {
    let file = locate(path)?;
    let connection = Connection::open_with_flags(&file, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    let database = Database::new(datoms(&connection)?);
    database.check_schema()?;
    Ok(database.outline())
}

/// The DB graph file at or inside `path`.
pub fn locate(path: &Path) -> Result<PathBuf> {
    let file = if path.is_dir() { path.join(FILE) } else { path.to_owned() };
    if file.is_file() && file.file_name().is_some_and(|name| name == FILE) { Ok(file) } else { Err(Error::NotAGraph(path.to_owned())) }
}

/// The Logseq DB graphs in `folder`, as Logseq keeps them in `~/logseq/graphs`: name and file.
pub fn graphs(folder: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut graphs: Vec<(String, PathBuf)> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry.path().join(FILE)))
        .filter(|(_, file)| file.is_file())
        .collect();
    graphs.sort();
    graphs
}

/* === Private Functions === */

/// Every current datom: the entity index walked from its root, then the datoms added since.
fn datoms(connection: &Connection) -> Result<Vec<Datom>> {
    let read = |address: i64| -> Result<Option<(String, Option<String>)>> {
        Ok(connection
            .query_row("SELECT content, addresses FROM kvs WHERE addr = ?1", [address], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?)
    };
    let (root, _) = read(ROOT)?.ok_or_else(|| Error::Corrupt("no root record".into()))?;
    let root = transit::decode(&root)?;
    let mut stack = vec![root.get("eavt").and_then(Value::as_int).ok_or_else(|| Error::Corrupt("the root names no entity index".into()))?];
    let mut seen = HashSet::new();
    let mut datoms = Vec::new();
    while let Some(address) = stack.pop() {
        if !seen.insert(address) {
            return Err(Error::Corrupt(format!("node {address} is reached twice")));
        }
        let (content, addresses) = read(address)?.ok_or_else(|| Error::Corrupt(format!("node {address} is missing")))?;
        match addresses {
            Some(addresses) => {
                let addresses: Vec<i64> = serde_json::from_str(&addresses)?;
                stack.extend(addresses.into_iter().rev());
            }
            None => {
                let node = transit::decode(&content)?;
                let keys =
                    node.get("keys").and_then(Value::as_array).ok_or_else(|| Error::Corrupt(format!("node {address} has no datoms")))?;
                for datom in keys {
                    datoms.push(datom_of(datom)?);
                }
            }
        }
    }
    if let Some((tail, _)) = read(TAIL)? {
        for batch in transit::decode(&tail)?.as_array().unwrap_or_default() {
            for datom in batch.as_array().unwrap_or_default() {
                datoms.push(datom_of(datom)?);
            }
        }
    }
    Ok(datoms)
}

fn datom_of(value: &Value) -> Result<Datom> {
    match value.as_array() {
        Some([Value::Int(entity), Value::Keyword(attribute), value, Value::Int(tx), ..]) => Ok(Datom {
            entity: *entity,
            attribute: attribute.clone(),
            value: value.clone(),
            tx: *tx,
        }),
        _ => Err(Error::Corrupt(format!("unexpected datom {value:?}"))),
    }
}

/// The value with the newest transaction.
fn latest<'a>(attributes: &'a HashMap<String, Vec<(Value, i64)>>, attribute: &str) -> Option<&'a Value> {
    attributes.get(attribute)?.iter().max_by_key(|(_, tx)| *tx).map(|(value, _)| value)
}

/// The Kastalia journal title for a `YYYYMMDD` day, so imported days match the days Kastalia opens.
pub(crate) fn journal_title(day: u32) -> Option<String> {
    let month = time::Month::try_from(u8::try_from(day / 100 % 100).ok()?).ok()?;
    let date = time::Date::from_calendar_date(i32::try_from(day / 10_000).ok()?, month, u8::try_from(day % 100).ok()?).ok()?;
    Some(kastalia_runtime::journal::title(date))
}

/// A Unix-millisecond time as a `YYYY-MM-DD` date.
fn date(millis: i64) -> Option<String> {
    let time = time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000).ok()?;
    Some(format!("{:04}-{:02}-{:02}", time.year(), u8::from(time.month()), time.day()))
}

/// How an embed of the Logseq block `uuid` is written before the import rewrites its id.
fn markup_embed_block(uuid: u128) -> String {
    kastalia_domain::markup::block_embed(kastalia_domain::NodeId(uuid))
}

/* === Tests === */
