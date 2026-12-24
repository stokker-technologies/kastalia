/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Reserved block properties and graph settings owned by a plugin package.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashSet;

// Third Party Imports

// Local Imports
use crate::{CreateNode, Error, Graph, Kind, Node, NodeId, Op, Patch, Property, PropertyKind, SetValue};

/* === Constants === */

pub const MAX_VALUE_BYTES: usize = 4096;

// Conservative v1 wire budget. Allow for the local device and revision once,
// then the block UUID and protobuf tags and lengths on every entry.
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const RESPONSE_OVERHEAD: usize = 64;
const ENTRY_OVERHEAD: usize = 64;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A graph preference cannot collide with a device/card member or address another node.
pub struct SettingKey(String);

/// Identity supplied by the host, never taken from a guest request.
#[derive(Clone, Copy, Debug)]
pub struct Scope<'a> {
    package: &'a str,
    device: &'a str,
}

/// One member of a package's block properties. Absence deletes the member.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub block: NodeId,
    pub device: String,
    pub card: String,
    pub value: Option<String>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl SettingKey {
    pub fn new(package: &str, schema: u32, field: &str) -> Result<Self, Error> {
        if !package.contains('.')
            || !package.split('.').all(segment)
            || schema == 0
            || !field.starts_with(|c: char| c.is_ascii_lowercase())
            || !field.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err(Error::PluginProperty("invalid setting key"));
        }
        Ok(Self(format!("plugin/settings/{package}/{schema}/{field}")))
    }

    pub fn read<'a>(&self, graph: &'a Graph, graph_id: NodeId) -> Result<Option<&'a str>, Error> {
        let owner = NodeId::project(graph_id);
        let Some(node) = graph.node(owner).or_else(|| graph.tombstone(owner)) else { return Ok(None) };
        if node.kind != Kind::Page {
            return Err(Error::PluginProperty("invalid settings carrier"));
        }
        match node.properties.get(&self.0) {
            None => Ok(None),
            Some(p) if p.kind == PropertyKind::Text && valid_value(&p.value) => Ok(Some(&p.value)),
            Some(_) => Err(Error::PluginProperty("invalid setting value")),
        }
    }

    pub fn patch(&self, graph: &Graph, graph_id: NodeId, value: Option<String>) -> Result<Patch, Error> {
        if value.as_deref().is_some_and(|s| !valid_value(s)) {
            return Err(Error::PluginProperty("invalid setting value"));
        }
        let mut ops = carrier(graph, graph_id)?;
        ops.push(Op::Value(SetValue {
            node: NodeId::project(graph_id),
            key: self.0.clone(),
            value: value.map(|value| Property { kind: PropertyKind::Text, value }),
        }));
        Ok(Patch { ops })
    }
}

impl Node {
    /// Properties available to ordinary readers and copies, including multi-valued members.
    pub fn visible_properties(&self) -> impl Iterator<Item = (&String, &Property)> {
        self.properties.iter().filter(|(key, _)| !reserved(key))
    }
}

impl<'a> Scope<'a> {
    pub fn new(package: &'a str, device: &'a str) -> Result<Self, Error> {
        if !package.contains('.') || !package.split('.').all(segment) || !valid_device(device) {
            return Err(Error::PluginProperty("invalid package or device key"));
        }
        Ok(Self { package, device })
    }

    pub fn principal(self) -> String {
        format!("plugin:{}", self.package)
    }

    /// Ignore malformed peer data. Splitting from the right prevents package prefix collisions.
    pub fn read(self, graph: &Graph, blocks: &[NodeId]) -> Result<Vec<Entry>, Error> {
        let mut entries = Vec::new();
        let mut seen = HashSet::new();
        let mut remaining = MAX_RESPONSE_BYTES - RESPONSE_OVERHEAD;
        for &block in blocks {
            if !seen.insert(block) {
                continue;
            }
            let node = live_block(graph, block)?;
            for (key, property) in &node.properties {
                let Some((owner, card)) = key.strip_prefix("plugin/").and_then(|member| member.rsplit_once('.')) else { continue };
                let Some((package, device)) = owner.rsplit_once('.') else { continue };
                if package == self.package
                    && valid_device(device)
                    && valid_card(card)
                    && property.kind == PropertyKind::Text
                    && valid_value(&property.value)
                {
                    let bytes = ENTRY_OVERHEAD + device.len() + card.len() + property.value.len();
                    remaining = remaining.checked_sub(bytes).ok_or(Error::PluginProperty("property response too large"))?;
                    entries.push(Entry {
                        block,
                        device: device.to_owned(),
                        card: card.to_owned(),
                        value: Some(property.value.clone()),
                    });
                }
            }
        }
        Ok(entries)
    }

    /// Validate the whole batch before handing any operations to the workspace.
    pub fn patch(self, graph: &Graph, changes: &[Entry]) -> Result<Patch, Error> {
        if changes.is_empty() {
            return Err(Error::PluginProperty("empty batch"));
        }
        let mut seen = HashSet::new();
        let mut ops = Vec::with_capacity(changes.len());
        for entry in changes {
            live_block(graph, entry.block)?;
            if entry.device != self.device || !valid_card(&entry.card) {
                return Err(Error::PluginProperty("invalid local device or card key"));
            }
            if !seen.insert((entry.block, &entry.card)) {
                return Err(Error::PluginProperty("duplicate member"));
            }
            if entry.value.as_deref().is_some_and(|value| !valid_value(value)) {
                return Err(Error::PluginProperty("invalid text or value too large"));
            }
            ops.push(Op::Value(SetValue {
                node: entry.block,
                key: format!("plugin/{}.{}.{}", self.package, self.device, entry.card),
                value: entry.value.as_ref().map(|value| Property {
                    kind: PropertyKind::Text,
                    value: value.clone(),
                }),
            }));
        }
        Ok(Patch { ops })
    }
}

/* === Public Functions === */

/// Reserve the base key and every member, even malformed or legacy entries.
pub fn reserved(key: &str) -> bool {
    key.split_once('/').map_or(key, |(base, _)| base).trim().eq_ignore_ascii_case("plugin")
}

/// What creates the hidden project page that holds a graph's settings, or nothing when it exists.
pub(crate) fn carrier(graph: &Graph, graph_id: NodeId) -> Result<Vec<Op>, Error> {
    let owner = NodeId::project(graph_id);
    match graph.node(owner).or_else(|| graph.tombstone(owner)) {
        Some(node) if node.kind != Kind::Page => Err(Error::PluginProperty("invalid settings carrier")),
        Some(_) => Ok(Vec::new()),
        None => Ok(vec![Op::Create(CreateNode::project(graph_id))]),
    }
}

/* === Private Functions === */

fn live_block(graph: &Graph, block: NodeId) -> Result<&Node, Error> {
    if graph.is_project(block) {
        return Err(Error::Project);
    }
    graph.require_block(block)
}

// Dotted kebab-case, as in the package manifest.
fn segment(value: &str) -> bool {
    value.starts_with(|c: char| c.is_ascii_lowercase())
        && value.split('-').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

fn valid_device(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn valid_card(value: &str) -> bool {
    (1..=128).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn valid_value(value: &str) -> bool {
    value.len() <= MAX_VALUE_BYTES && !value.contains(['\0', '\r'])
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn member_grammar() {
        let device = "0123456789abcdef0123456789abcdef";
        for package in ["org", "Org.notes", "org..notes", "org.bad-", "org.a/b", "org.3"] {
            assert!(Scope::new(package, device).is_err());
        }
        for key in ["", "too.short", &"F".repeat(32), &"0".repeat(33)] {
            assert!(Scope::new("org.notes", key).is_err());
        }
        let scope = Scope::new("org.example.my-notes", device).unwrap();
        let block = NodeId(2);
        let mut node = Node::block(NodeId(1), "card");
        let text = |s: &str| Property {
            kind: PropertyKind::Text,
            value: s.into(),
        };
        let key = format!("plugin/org.example.my-notes.{device}");
        node.properties.insert(format!("{key}.ok"), text(""));
        node.properties.insert(format!("{key}.bad!"), text("invalid"));
        node.properties.insert(format!("{key}.large"), text(&"x".repeat(MAX_VALUE_BYTES + 1)));
        node.properties.insert(
            format!("{key}.typed"),
            Property {
                kind: PropertyKind::Number,
                value: "1".into(),
            },
        );
        node.properties.insert(format!("{key}.extra.{device}.ok"), text("nested package"));
        node.properties.insert("plugin/invalid".into(), text("hidden"));
        assert!(node.visible_properties().next().is_none());
        let mut graph = Graph::default();
        graph.nodes.insert(block, node);
        let mut entry = Entry {
            block,
            device: device.into(),
            card: "ok".into(),
            value: Some(String::new()),
        };
        assert_eq!(scope.read(&graph, &[block; 100]).unwrap(), [entry.clone()]);
        for key in ["", ".", "bad/key", "☃", &"a".repeat(129)] {
            entry.card = key.into();
            assert!(scope.patch(&graph, std::slice::from_ref(&entry)).is_err());
        }
        entry.card = "Ab-_".repeat(32);
        entry.value = Some("é".repeat(MAX_VALUE_BYTES / 2));
        assert!(scope.patch(&graph, std::slice::from_ref(&entry)).is_ok());
        for value in ["bad\r\n", "\0", &"é".repeat(MAX_VALUE_BYTES / 2 + 1)] {
            entry.value = Some(value.into());
            assert!(scope.patch(&graph, std::slice::from_ref(&entry)).is_err());
        }
    }

    #[test]
    fn aggregate_read_limit() {
        let device = "0123456789abcdef0123456789abcdef";
        let scope = Scope::new("org.notes", device).unwrap();
        let mut graph = Graph::default();
        let blocks = [NodeId(2), NodeId(3)];
        for block in blocks {
            let mut node = Node::block(NodeId(1), "card");
            for i in 0..128 {
                node.properties.insert(
                    format!("plugin/org.notes.{device}.card{i}"),
                    Property {
                        kind: PropertyKind::Text,
                        value: "é".repeat(MAX_VALUE_BYTES / 2),
                    },
                );
            }
            graph.nodes.insert(block, node);
            assert_eq!(scope.read(&graph, &[block]).unwrap().len(), 128);
        }
        assert!(matches!(scope.read(&graph, &blocks), Err(Error::PluginProperty(_))));
    }
}
