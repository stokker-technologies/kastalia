/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! The JSON shapes tools take and return. Results keep node ids, so an agent can edit what it read;
//! empty fields are left out to save the agent's context.

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, HashMap};

// Third Party Imports
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};

// Local Imports
use kastalia::{Date, Outline, Position, PropertyValue, Value, proto};

/* === Structs === */

/// A page with its properties and block tree.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PageView {
    pub id: String,
    pub title: String,
    /// The day, as `YYYY-MM-DD`, for a journal page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, Json>,
    pub blocks: Vec<BlockView>,
}

/// A block and its children.
#[derive(Debug, Serialize, JsonSchema)]
pub struct BlockView {
    pub id: String,
    pub content: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub collapsed: bool,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, Json>,
    /// Names of attached files.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<BlockView>,
}

/// A page without its blocks.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PageSummary {
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal: Option<String>,
    /// Top-level blocks.
    pub blocks: u32,
}

/// One block with where it sits.
#[derive(Debug, Serialize, JsonSchema)]
pub struct BlockDetail {
    pub id: String,
    pub content: String,
    pub page: String,
    /// The parent block, or the page for a top-level block.
    pub parent: String,
    /// Position among its siblings, from 0.
    pub index: u32,
    pub children: u32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub collapsed: bool,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, Json>,
}

/// A block's id and text, as a reference or tag hit lists it.
#[derive(Debug, Serialize, JsonSchema)]
pub struct BlockLine {
    pub id: String,
    pub page: String,
    pub content: String,
}

/// A task: a block with a status, its planning and its time log.
#[derive(Debug, Serialize, JsonSchema)]
pub struct TaskView {
    pub id: String,
    pub page: String,
    pub content: String,
    /// `todo`, `doing`, `done` or `canceled`.
    pub status: String,
    /// `urgent`, `high`, `medium` or `low`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    /// `YYYY-MM-DD`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scheduled: Option<String>,
    /// `YYYY-MM-DD`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deadline: Option<String>,
    /// Time logged so far, the running entry included, in seconds.
    pub logged_seconds: i64,
    /// Whether a time log entry is running.
    pub running: bool,
    /// Time log entries, oldest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub log: Vec<ClockView>,
}

/// One time log entry; times are Unix milliseconds.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ClockView {
    pub start: i64,
    /// Missing while the entry runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<i64>,
    /// Who logged it, such as `local` or `agent:mcp`.
    pub principal: String,
}

/// A search hit.
#[derive(Debug, Serialize, JsonSchema)]
pub struct HitView {
    pub id: String,
    /// `page` or `block`.
    pub kind: &'static str,
    /// The page holding the hit, or the page itself.
    pub page: String,
    pub text: String,
}

/// Blocks on one page that refer to another.
#[derive(Debug, Serialize, JsonSchema)]
pub struct BacklinkGroup {
    pub page: String,
    pub title: String,
    pub blocks: Vec<BlockLine>,
}

/// A tag and how many blocks carry it.
#[derive(Debug, Serialize, JsonSchema)]
pub struct TagView {
    pub name: String,
    pub count: u32,
}

/// A block of an outline to write.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct OutlineInput {
    /// Block text in Kastalia markup: `*strong*`, `_emph_`, `` `raw` ``, `$math$`, `[[Page]]`, `#tag`.
    pub content: String,
    #[serde(default)]
    pub collapsed: bool,
    /// Typed properties; see `set_property` for value forms.
    #[serde(default)]
    pub properties: Map<String, Json>,
    #[serde(default)]
    pub children: Vec<OutlineInput>,
}

/// Where a block goes among its new siblings: one of `index`, `before`, `after` or `first`; the
/// end when none is given.
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct PositionInput {
    /// Position from 0 among the siblings.
    #[serde(default)]
    pub index: Option<u32>,
    /// Put it just before this sibling block id.
    #[serde(default)]
    pub before: Option<String>,
    /// Put it just after this sibling block id.
    #[serde(default)]
    pub after: Option<String>,
    /// Put it first.
    #[serde(default)]
    pub first: bool,
}

/* === Implementations === */

impl PageView {
    pub fn from_message(page: proto::Page) -> Self {
        let info = page.info.unwrap_or_default();
        Self {
            id: info.id,
            title: info.title,
            journal: info.journal.as_ref().map(day),
            properties: properties(&info.properties),
            blocks: page.blocks.into_iter().map(BlockView::from_message).collect(),
        }
    }
}

impl BlockView {
    fn from_message(block: proto::Block) -> Self {
        Self {
            id: block.id,
            content: block.content,
            collapsed: block.collapsed,
            properties: properties(&block.properties),
            files: block.files.into_iter().map(|file| file.name).collect(),
            children: block.children.into_iter().map(Self::from_message).collect(),
        }
    }
}

impl From<proto::PageInfo> for PageSummary {
    fn from(page: proto::PageInfo) -> Self {
        Self {
            journal: page.journal.as_ref().map(day),
            id: page.id,
            title: page.title,
            blocks: page.block_count,
        }
    }
}

impl From<proto::BlockInfo> for BlockDetail {
    fn from(block: proto::BlockInfo) -> Self {
        Self {
            properties: properties(&block.properties),
            id: block.id,
            content: block.content,
            page: block.page,
            parent: block.parent,
            index: block.index,
            children: block.child_count,
            collapsed: block.collapsed,
        }
    }
}

impl From<proto::BlockInfo> for BlockLine {
    fn from(block: proto::BlockInfo) -> Self {
        Self {
            id: block.id,
            page: block.page,
            content: block.content,
        }
    }
}

impl TaskView {
    /// The task a block is, as of `now` in Unix milliseconds; `None` for a block without a status.
    pub fn of(block: proto::BlockInfo, now: i64) -> Option<Self> {
        let values = kastalia::properties(&block.properties);
        let text = |key: &str| match values.get(key) {
            Some(Value::Text(text)) => Some(text.clone()),
            Some(Value::Date(date)) => Some(day(date)),
            _ => None,
        };
        let status = text("status")?;
        let mut log: Vec<ClockView> = values
            .iter()
            .filter(|(key, _)| key.starts_with("logbook/"))
            .filter_map(|(_, value)| match value {
                Value::Clock(clock) => Some(ClockView {
                    start: clock.start_ms,
                    end: (clock.end_ms != 0).then_some(clock.end_ms),
                    principal: clock.principal.clone(),
                }),
                _ => None,
            })
            .collect();
        log.sort_by_key(|clock| clock.start);
        let logged: i64 = log.iter().map(|clock| (clock.end.unwrap_or(now) - clock.start).max(0)).sum();
        Some(Self {
            id: block.id,
            page: block.page,
            content: block.content,
            status,
            priority: text("priority"),
            scheduled: text("scheduled"),
            deadline: text("deadline"),
            logged_seconds: logged / 1000,
            running: log.iter().any(|clock| clock.end.is_none()),
            log,
        })
    }
}

impl From<proto::Hit> for HitView {
    fn from(hit: proto::Hit) -> Self {
        Self {
            kind: match hit.kind() {
                proto::NodeKind::Page => "page",
                _ => "block",
            },
            id: hit.id,
            page: hit.page,
            text: hit.text,
        }
    }
}

impl From<proto::Backlinks> for BacklinkGroup {
    fn from(group: proto::Backlinks) -> Self {
        Self {
            page: group.page,
            title: group.title,
            blocks: group.blocks.into_iter().map(BlockLine::from).collect(),
        }
    }
}

impl From<proto::Tag> for TagView {
    fn from(tag: proto::Tag) -> Self {
        Self { name: tag.name, count: tag.count }
    }
}

impl OutlineInput {
    pub fn outline(&self) -> Result<Outline, String> {
        let mut outline = Outline::new(self.content.clone()).collapsed(self.collapsed);
        for (key, value) in &self.properties {
            let value = value_from_json(value)?.ok_or_else(|| format!("property {key:?} needs a value"))?;
            outline = outline.property(key.clone(), value);
        }
        for child in &self.children {
            outline = outline.child(child.outline()?);
        }
        Ok(outline)
    }
}

impl PositionInput {
    pub fn position(&self) -> Result<Position, String> {
        let given = [self.index.is_some(), self.before.is_some(), self.after.is_some(), self.first];
        if given.iter().filter(|given| **given).count() > 1 {
            return Err("give at most one of index, before, after and first".into());
        }
        Ok(match (self.index, &self.before, &self.after) {
            (Some(index), _, _) => Position::Index(index),
            (_, Some(sibling), _) => Position::Before(sibling.clone()),
            (_, _, Some(sibling)) => Position::After(sibling.clone()),
            _ if self.first => Position::First,
            _ => Position::Last,
        })
    }
}

/* === Public Functions === */

/// A date as `YYYY-MM-DD`.
pub fn day(date: &Date) -> String {
    format!("{:04}-{:02}-{:02}", date.year, date.month, date.day)
}

/// Parses `YYYY-MM-DD`.
pub fn parse_day(text: &str) -> Result<Date, String> {
    let invalid = || format!("{text:?} is not a date like 2026-12-24");
    let mut parts = text.trim().splitn(3, '-');
    let mut next = || parts.next().and_then(|part| part.parse::<i64>().ok()).ok_or_else(invalid);
    let (year, month, day) = (next()?, next()?, next()?);
    let month = u32::try_from(month).ok().filter(|month| (1..=12).contains(month)).ok_or_else(invalid)?;
    let day = u32::try_from(day).ok().filter(|day| (1..=31).contains(day)).ok_or_else(invalid)?;
    let year = i32::try_from(year).map_err(|_| invalid())?;
    Ok(Date { year, month, day })
}

/// A property value as JSON: strings, numbers, booleans, `{"date": "YYYY-MM-DD"}` and
/// `{"node": "<id>"}`.
pub fn value_to_json(value: &Value) -> Json {
    match value {
        Value::Text(text) => Json::String(text.clone()),
        Value::Number(number) => serde_json::Number::from_f64(*number).map_or(Json::Null, Json::Number),
        Value::Checkbox(checked) => Json::Bool(*checked),
        Value::Date(date) => serde_json::json!({ "date": day(date) }),
        Value::Node(id) => serde_json::json!({ "node": id }),
        Value::Clock(clock) => serde_json::json!({
            "clock": { "start": clock.start_ms, "end": (clock.end_ms != 0).then_some(clock.end_ms), "principal": clock.principal }
        }),
    }
}

/// A JSON property value as a typed one; `null` means no value, which removes the property.
pub fn value_from_json(json: &Json) -> Result<Option<Value>, String> {
    Ok(Some(match json {
        Json::Null => return Ok(None),
        Json::String(text) => Value::Text(text.clone()),
        Json::Bool(checked) => Value::Checkbox(*checked),
        Json::Number(number) => Value::Number(number.as_f64().ok_or("the number is out of range")?),
        Json::Object(object) => match (object.get("date"), object.get("node")) {
            (Some(Json::String(date)), None) if object.len() == 1 => Value::Date(parse_day(date)?),
            (None, Some(Json::String(node))) if object.len() == 1 => Value::Node(node.clone()),
            _ => return Err(r#"an object value must be {"date": "YYYY-MM-DD"} or {"node": "<id>"}"#.into()),
        },
        Json::Array(_) => return Err("lists are not property values yet".into()),
    }))
}

/// A properties map as JSON values, by key.
pub fn properties(properties: &HashMap<String, PropertyValue>) -> BTreeMap<String, Json> {
    kastalia::properties(properties).iter().map(|(key, value)| (key.clone(), value_to_json(value))).collect()
}

/// A page as a Markdown outline: the title, its properties as `key:: value` lines, then the blocks
/// as a nested list, each ending in its id as `<!-- id -->` so an agent can edit what it read.
pub fn markdown(page: &PageView) -> String {
    let mut text = format!("# {}\n", page.title);
    if !page.properties.is_empty() {
        text.push('\n');
        for (key, value) in &page.properties {
            text.push_str(&format!("{key}:: {}\n", inline(value)));
        }
    }
    text.push('\n');
    for block in &page.blocks {
        write_block(&mut text, block, 0);
    }
    text
}

/* === Private Functions === */

fn write_block(text: &mut String, block: &BlockView, depth: usize) {
    let indent = "  ".repeat(depth);
    let mut lines = block.content.lines();
    text.push_str(&format!("{indent}- {} <!-- {} -->\n", lines.next().unwrap_or(""), block.id));
    for line in lines {
        text.push_str(&format!("{indent}  {line}\n"));
    }
    for (key, value) in &block.properties {
        text.push_str(&format!("{indent}  {key}:: {}\n", inline(value)));
    }
    for child in &block.children {
        write_block(text, child, depth + 1);
    }
}

/// A property value as it reads inline.
fn inline(value: &Json) -> String {
    match value {
        Json::String(text) => text.clone(),
        Json::Object(object) => match (object.get("date"), object.get("node")) {
            (Some(Json::String(date)), _) => date.clone(),
            (_, Some(Json::String(node))) => format!("(({node}))"),
            _ => value.to_string(),
        },
        other => other.to_string(),
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn property_values_round_trip_through_json() {
        for json in [
            serde_json::json!("text"),
            serde_json::json!(2.5),
            serde_json::json!(true),
            serde_json::json!({ "date": "2026-12-24" }),
            serde_json::json!({ "node": "019b-id" }),
        ] {
            let value = value_from_json(&json).unwrap().unwrap();
            assert_eq!(value_to_json(&value), json);
        }
        assert_eq!(value_from_json(&Json::Null).unwrap(), None);
        assert!(value_from_json(&serde_json::json!({ "date": "24.12.2026" })).is_err());
        assert!(value_from_json(&serde_json::json!([1])).is_err());
    }

    #[test]
    fn pages_read_as_markdown_outlines() {
        let page = PageView {
            id: "p".into(),
            title: "Reading".into(),
            journal: None,
            properties: BTreeMap::from([("due".into(), serde_json::json!({ "date": "2026-12-24" }))]),
            blocks: vec![BlockView {
                id: "a".into(),
                content: "Books\nsecond line".into(),
                collapsed: false,
                properties: BTreeMap::new(),
                files: Vec::new(),
                children: vec![BlockView {
                    id: "b".into(),
                    content: "The Odyssey".into(),
                    collapsed: false,
                    properties: BTreeMap::from([("rating".into(), serde_json::json!(5.0))]),
                    files: Vec::new(),
                    children: Vec::new(),
                }],
            }],
        };
        assert_eq!(
            markdown(&page),
            "# Reading\n\ndue:: 2026-12-24\n\n- Books <!-- a -->\n  second line\n  - The Odyssey <!-- b -->\n    rating:: 5.0\n"
        );
    }

    #[test]
    fn positions_take_one_place() {
        assert_eq!(PositionInput::default().position().unwrap(), Position::Last);
        let first = PositionInput { first: true, ..Default::default() };
        assert_eq!(first.position().unwrap(), Position::First);
        let both = PositionInput {
            index: Some(1),
            first: true,
            ..Default::default()
        };
        assert!(both.position().is_err());
    }
}
