/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Typed values the client sends: property values, positions and outlines, with conversions to the
// service's messages.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, HashMap};

// Third Party Imports
use kastalia_protocol::graph::v1 as pb;
use kastalia_protocol::model::v1::property_value::Value as Variant;
use kastalia_protocol::model::v1::{Clock, Date, PropertyValue};

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// One block of an outline to create: its text, properties and children.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outline {
    pub content: String,
    pub collapsed: bool,
    pub properties: BTreeMap<String, Value>,
    pub children: Vec<Outline>,
}

/* === Enums === */

/// A typed property value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Text(String),
    Number(f64),
    Checkbox(bool),
    Date(Date),

    /// The id of a page or block.
    Node(String),

    /// One time log entry of a task, a member of its `logbook` property.
    Clock(Clock),
}

/// Where a block goes among a parent's children.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Position {
    /// Before every child.
    First,

    /// After every child.
    #[default]
    Last,

    /// At this index, counted without a moving block; past the end means last.
    Index(u32),

    /// Just before this sibling.
    Before(String),

    /// Just after this sibling.
    After(String),
}

/* === Traits === */

/* === Implementations === */

impl Outline {
    /// A block with `content` and nothing else.
    pub fn new(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            ..Self::default()
        }
    }

    pub fn child(mut self, child: Outline) -> Self {
        self.children.push(child);
        self
    }

    pub fn property(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        self.properties.insert(key.into(), value.into());
        self
    }

    pub fn collapsed(mut self, collapsed: bool) -> Self {
        self.collapsed = collapsed;
        self
    }

    pub(crate) fn message(&self) -> pb::OutlineBlock {
        pb::OutlineBlock {
            content: self.content.clone(),
            collapsed: self.collapsed,
            properties: self.properties.iter().map(|(key, value)| (key.clone(), value.message())).collect(),
            children: self.children.iter().map(Outline::message).collect(),
        }
    }
}

impl Value {
    /// The value of a received property; `None` for a variant this client does not know.
    pub fn from_message(value: &PropertyValue) -> Option<Self> {
        Some(match value.value.as_ref()? {
            Variant::Text(text) => Self::Text(text.clone()),
            Variant::Number(number) => Self::Number(*number),
            Variant::Checkbox(checked) => Self::Checkbox(*checked),
            Variant::Date(date) => Self::Date(*date),
            Variant::Node(id) => Self::Node(id.clone()),
            Variant::Clock(clock) => Self::Clock(clock.clone()),
        })
    }

    pub fn message(&self) -> PropertyValue {
        let value = match self {
            Self::Text(text) => Variant::Text(text.clone()),
            Self::Number(number) => Variant::Number(*number),
            Self::Checkbox(checked) => Variant::Checkbox(*checked),
            Self::Date(date) => Variant::Date(*date),
            Self::Node(id) => Variant::Node(id.clone()),
            Self::Clock(clock) => Variant::Clock(clock.clone()),
        };
        PropertyValue { value: Some(value) }
    }

    /// A date value.
    pub fn date(year: i32, month: u32, day: u32) -> Self {
        Self::Date(Date { year, month, day })
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Self::Number(value)
    }
}

impl From<i32> for Value {
    fn from(value: i32) -> Self {
        Self::Number(f64::from(value))
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Checkbox(value)
    }
}

impl From<Date> for Value {
    fn from(value: Date) -> Self {
        Self::Date(value)
    }
}

impl From<&str> for Outline {
    fn from(content: &str) -> Self {
        Self::new(content)
    }
}

impl Position {
    pub(crate) fn message(&self) -> pb::Position {
        use pb::position::Place;
        let place = match self {
            Self::First => Place::First(true),
            Self::Last => Place::Last(true),
            Self::Index(index) => Place::Index(*index),
            Self::Before(sibling) => Place::Before(sibling.clone()),
            Self::After(sibling) => Place::After(sibling.clone()),
        };
        pb::Position { place: Some(place) }
    }
}

/* === Public Functions === */

/// A received properties map as typed values, by key; unknown variants are left out.
pub fn properties(properties: &HashMap<String, PropertyValue>) -> BTreeMap<String, Value> {
    properties.iter().filter_map(|(key, value)| Some((key.clone(), Value::from_message(value)?))).collect()
}

/* === Private Functions === */

/* === Tests === */
