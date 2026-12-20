/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Conversions between the engine's values and the graph service's protobuf messages.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;

// Third Party Imports
use kastalia_protocol::graph::v1 as pb;
use kastalia_protocol::model::v1 as model_pb;

// Local Imports
use crate::error::{Error, Result};
use crate::graph::Outline;
use crate::model::{
    Backlinks, Block, BlockInfo, Bounds, Cause, Change, Condition, Date, File, Hit, Metadata, Month, NodeId, NodeKind, OpKind, Page,
    PageInfo, Position, Properties, Query, Sort, Status, Tag, Value,
};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Parses a page, block or file id sent by a client.
/// A query's results as the graph service sends them.
pub fn query_results(results: &kastalia_runtime::QueryResults) -> pb::RunQueryResponse {
    pb::RunQueryResponse {
        columns: results
            .columns
            .iter()
            .map(|column| pb::QueryColumn {
                field: column.field.value.name().to_owned(),
                label: column.label.clone().unwrap_or_else(|| column.field.value.label()),
            })
            .collect(),
        rows: results
            .rows
            .iter()
            .map(|row| pb::QueryRow {
                id: row.id.to_string(),
                kind: match row.kind {
                    kastalia_domain::Kind::Page => pb::NodeKind::Page,
                    kastalia_domain::Kind::Block => pb::NodeKind::Block,
                } as i32,
                page: row.page.map(|page| page.to_string()).unwrap_or_default(),
                group: row.group.clone(),
                cells: row.values.iter().map(|text| pb::QueryCell { text: text.clone() }).collect(),
            })
            .collect(),
        more: results.more,
    }
}

pub fn id(text: &str) -> Result<NodeId> {
    NodeId::parse(text.trim()).ok_or_else(|| Error::Invalid(format!("{text:?} is not an id")))
}

pub fn value(value: &Value) -> model_pb::PropertyValue {
    kastalia_storage::store::encode_property(&value.to_property())
}

/// A value sent by a client; `None` for a variant this build does not know.
pub fn value_from(value: &model_pb::PropertyValue) -> Result<Value> {
    kastalia_storage::store::decode_property(value)
        .map(|property| Value::from_property(&property))
        .ok_or_else(|| Error::Invalid("the property value has no known variant".into()))
}

/// A task status as the protocol names it.
pub fn status(status: Option<Status>) -> pb::TaskStatus {
    match status {
        None => pb::TaskStatus::Unspecified,
        Some(Status::Todo) => pb::TaskStatus::Todo,
        Some(Status::Doing) => pb::TaskStatus::Doing,
        Some(Status::Done) => pb::TaskStatus::Done,
        Some(Status::Canceled) => pb::TaskStatus::Canceled,
    }
}

/// A task status sent by a client; `None` for no status.
pub fn status_from(status: pb::TaskStatus) -> Option<Status> {
    match status {
        pb::TaskStatus::Unspecified => None,
        pb::TaskStatus::Todo => Some(Status::Todo),
        pb::TaskStatus::Doing => Some(Status::Doing),
        pb::TaskStatus::Done => Some(Status::Done),
        pb::TaskStatus::Canceled => Some(Status::Canceled),
    }
}

pub fn date(date: Date) -> model_pb::Date {
    model_pb::Date {
        year: date.year(),
        month: u32::from(u8::from(date.month())),
        day: u32::from(date.day()),
    }
}

pub fn date_from(date: &model_pb::Date) -> Result<Date> {
    let invalid = || Error::Invalid(format!("{}-{}-{} is not a date", date.year, date.month, date.day));
    let month = u8::try_from(date.month).ok().and_then(|month| Month::try_from(month).ok()).ok_or_else(invalid)?;
    let day = u8::try_from(date.day).map_err(|_| invalid())?;
    Date::from_calendar_date(date.year, month, day).map_err(|_| invalid())
}

pub fn properties(properties: &Properties) -> HashMap<String, model_pb::PropertyValue> {
    properties.iter().map(|(key, property)| (key.clone(), value(property))).collect()
}

pub fn metadata(metadata: &Metadata) -> pb::Metadata {
    pb::Metadata {
        identifier: metadata.identifier.clone(),
        label: metadata.label.clone(),
        description: metadata.description.clone(),
        tags: metadata.tags.clone(),
        attributes: properties(&metadata.attributes),
        created_at_ms: metadata.created_at,
        updated_at_ms: metadata.updated_at,
    }
}

/// A query sent by a client.
pub fn query(query: Option<&pb::NodeQuery>) -> Result<Query> {
    let Some(query) = query else { return Ok(Query::default()) };
    let sort = match query.sort() {
        pb::QuerySort::Unspecified => Sort::Default,
        pb::QuerySort::Label => Sort::Label,
        pb::QuerySort::CreatedAt => Sort::CreatedAt,
        pb::QuerySort::UpdatedAt => Sort::UpdatedAt,
        pb::QuerySort::Attribute if query.sort_attribute.trim().is_empty() => {
            return Err(Error::Invalid("sorting by an attribute needs sort_attribute".into()));
        }
        pb::QuerySort::Attribute => Sort::Attribute(query.sort_attribute.trim().to_owned()),
    };
    Ok(Query {
        kind: None,
        tags: query.tags.clone(),
        attributes: query
            .attributes
            .iter()
            .map(|condition| Condition {
                key: condition.key.clone(),
                value: condition.value.clone(),
            })
            .collect(),
        created: Bounds {
            after: query.created_after_ms,
            before: query.created_before_ms,
        },
        updated: Bounds {
            after: query.updated_after_ms,
            before: query.updated_before_ms,
        },
        sort,
        descending: query.descending,
        limit: (query.limit > 0).then(|| usize::try_from(query.limit).unwrap_or(usize::MAX)),
    })
}

pub fn file(file: &File) -> pb::File {
    pb::File {
        id: file.id.to_string(),
        hash: file.hash.clone(),
        name: file.name.clone(),
        mime: file.mime.clone(),
        size: file.size,
    }
}

pub fn page_info(page: &PageInfo) -> pb::PageInfo {
    pb::PageInfo {
        id: page.id.to_string(),
        title: page.title.clone(),
        journal: page.journal.map(date),
        properties: properties(&page.properties),
        block_count: count(page.block_count),
        metadata: Some(metadata(&page.metadata)),
    }
}

pub fn block(block: &Block) -> pb::Block {
    pb::Block {
        id: block.id.to_string(),
        content: block.content.clone(),
        collapsed: block.collapsed,
        properties: properties(&block.properties),
        files: block.files.iter().map(file).collect(),
        children: block.children.iter().map(self::block).collect(),
        metadata: Some(metadata(&block.metadata)),
    }
}

pub fn page(page: &Page) -> pb::Page {
    pb::Page {
        info: Some(page_info(&page.info)),
        blocks: page.blocks.iter().map(block).collect(),
    }
}

pub fn block_info(block: &BlockInfo) -> pb::BlockInfo {
    pb::BlockInfo {
        id: block.id.to_string(),
        content: block.content.clone(),
        page: block.page.to_string(),
        parent: block.parent.to_string(),
        index: count(block.index),
        collapsed: block.collapsed,
        properties: properties(&block.properties),
        files: block.files.iter().map(file).collect(),
        child_count: count(block.child_count),
        metadata: Some(metadata(&block.metadata)),
    }
}

pub fn backlinks(group: &Backlinks) -> pb::Backlinks {
    pb::Backlinks {
        page: group.page.to_string(),
        title: group.title.clone(),
        blocks: group.blocks.iter().map(block_info).collect(),
    }
}

pub fn tag(tag: &Tag) -> pb::Tag {
    pb::Tag {
        name: tag.name.clone(),
        count: count(tag.count),
    }
}

pub fn hit(hit: &Hit) -> pb::Hit {
    let kind = match hit.kind {
        NodeKind::Page => pb::NodeKind::Page,
        NodeKind::Block => pb::NodeKind::Block,
    };
    pb::Hit {
        id: hit.id.to_string(),
        page: hit.page.to_string(),
        kind: kind as i32,
        text: hit.text.clone(),
    }
}

pub fn change(change: &Change) -> pb::Change {
    let cause = match change.cause {
        Cause::Edit => pb::ChangeCause::Edit,
        Cause::Undo => pb::ChangeCause::Undo,
        Cause::Redo => pb::ChangeCause::Redo,
    };
    let op = match change.op {
        OpKind::Create => pb::OpKind::Create,
        OpKind::Place => pb::OpKind::Place,
        OpKind::Text => pb::OpKind::Text,
        OpKind::Title => pb::OpKind::Title,
        OpKind::Fold => pb::OpKind::Fold,
        OpKind::Value => pb::OpKind::Value,
        OpKind::Delete => pb::OpKind::Delete,
        OpKind::Undelete => pb::OpKind::Undelete,
        OpKind::File => pb::OpKind::File,
        OpKind::Unknown => pb::OpKind::Unspecified,
    };
    pb::Change {
        seq: change.seq,
        at_ms: change.at_ms,
        actor: change.actor.clone(),
        cause: cause as i32,
        edit: change.edit.clone(),
        batch: change.batch,
        op: op as i32,
        node: change.node.map(|node| node.to_string()).unwrap_or_default(),
    }
}

/// A position sent by a client; unset means last.
pub fn position(position: Option<&pb::Position>) -> Result<Position> {
    use pb::position::Place;
    Ok(match position.and_then(|position| position.place.as_ref()) {
        None | Some(Place::Last(_)) => Position::Last,
        Some(Place::First(_)) => Position::First,
        Some(Place::Index(index)) => Position::Index(usize::try_from(*index).unwrap_or(usize::MAX)),
        Some(Place::Before(sibling)) => Position::Before(id(sibling)?),
        Some(Place::After(sibling)) => Position::After(id(sibling)?),
    })
}

/// An outline sent by a client.
pub fn outline(blocks: &[pb::OutlineBlock]) -> Result<Vec<Outline>> {
    blocks
        .iter()
        .map(|block| {
            let mut properties: Vec<(String, Value)> =
                block.properties.iter().map(|(key, property)| Ok((key.clone(), value_from(property)?))).collect::<Result<_>>()?;
            // A Map Arrives in No Order; Sorting Keeps Imports and Their Change Log Reproducible.
            properties.sort_by(|left, right| left.0.cmp(&right.0));
            Ok(Outline {
                content: block.content.clone(),
                collapsed: block.collapsed,
                properties,
                children: outline(&block.children)?,
            })
        })
        .collect()
}

/* === Private Functions === */

fn count(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/* === Tests === */
