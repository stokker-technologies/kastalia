/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Test oracle. Discover identities first, then interpret the entire accepted set in version order.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet};

// Third Party Imports
use kastalia_domain::merge::{Field, Ledger, Projection, Version};
use kastalia_domain::{Kind, Node, NodeId, Op, PropertyKind, Stamp, order};

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

pub fn fold(ops: &BTreeMap<Version, Op>) -> (Ledger, Projection) {
    let mut fields = Ledger::new();
    let mut nodes = BTreeMap::new();
    let mut owners = BTreeMap::new();
    for (&v, op) in ops {
        let id = op.node();
        match op {
            Op::Create(c) if !nodes.contains_key(&id) => {
                let mut node = Node::default();
                if c.kind == Kind::Page {
                    node = Node::page(&c.title, c.journal);
                    if c.journal.is_none() {
                        fields.insert(Field::Title(id), v);
                    }
                } else {
                    node.content.clone_from(&c.content);
                    fields.insert(Field::Text(id), v);
                    fields.insert(Field::Fold(id), v);
                }
                fields.insert(Field::Birth(id), v);
                fields.insert(Field::Deleted(id), v);
                nodes.insert(id, node);
            }
            Op::File(f) if f.entry.is_some() => {
                owners.entry(f.file).or_insert(id);
                fields.entry(Field::Owner(f.file)).or_insert(v);
            }
            _ => {}
        }
    }

    let mut deleted = BTreeSet::new();
    let mut namespace = BTreeMap::new();
    for (&v, op) in ops {
        let id = op.node();
        let Some(node) = nodes.get(&id) else { continue };
        let birth = fields[&Field::Birth(id)];
        let block = node.kind == Kind::Block;
        let named = |id| nodes.get(&id).is_some_and(|n| n.kind == Kind::Page && n.journal.is_none());
        match op {
            Op::Create(_) | Op::Place(_) if block => {
                let (parent, key) = match op {
                    Op::Create(c) if v == birth => (c.parent, &c.order),
                    Op::Place(p) => (Some(p.parent), &p.order),
                    _ => continue,
                };
                let Some(parent) = parent.filter(|p| nodes.contains_key(p)) else { continue };
                let mut ancestors = std::iter::successors(Some(parent), |p| nodes[p].parent);
                if order::is_valid(key) && !ancestors.any(|p| p == id) {
                    let node = nodes.get_mut(&id).unwrap();
                    node.parent = Some(parent);
                    node.order.clone_from(key);
                    fields.insert(Field::Place(id), v);
                }
            }
            Op::Value(write) => {
                let mut parts = write.key.splitn(2, '/');
                let key = parts.next().unwrap();
                let member = parts.next().unwrap_or_default();
                if key == "parent" && member.is_empty() {
                    if !named(id) {
                        continue;
                    }
                    if let Some(value) = &write.value {
                        let Some(parent) = NodeId::parse(&value.value) else { continue };
                        if value.kind != PropertyKind::Node || !named(parent) {
                            continue;
                        }
                        let mut path = BTreeSet::from([id]);
                        let mut cursor = Some(parent);
                        while let Some(page) = cursor {
                            if !path.insert(page) {
                                break;
                            }
                            cursor = namespace.get(&page).copied();
                        }
                        if cursor.is_some() {
                            continue;
                        }
                        namespace.insert(id, parent);
                    } else {
                        namespace.remove(&id);
                    }
                }
                fields.insert(Field::Value(id, key.into(), member.into()), v);
                let name = if member.is_empty() { key } else { &write.key };
                let properties = &mut nodes.get_mut(&id).unwrap().properties;
                if let Some(property) = &write.value {
                    properties.insert(name.into(), property.clone());
                } else {
                    properties.remove(name);
                }
            }
            Op::Delete(_) | Op::Undelete(_) => {
                fields.insert(Field::Deleted(id), v);
                if matches!(op, Op::Delete(_)) {
                    deleted.insert(id);
                } else {
                    deleted.remove(&id);
                }
            }
            Op::Text(text) if block && v > birth => {
                fields.insert(Field::Text(id), v);
                nodes.get_mut(&id).unwrap().content.clone_from(&text.text);
            }
            Op::Title(title) if named(id) && v > birth => {
                fields.insert(Field::Title(id), v);
                nodes.get_mut(&id).unwrap().name.clone_from(&title.title);
            }
            Op::Fold(fold) if block && v > birth => {
                fields.insert(Field::Fold(id), v);
                nodes.get_mut(&id).unwrap().collapsed = fold.collapsed;
            }
            Op::File(file) if owners.get(&file.file) == Some(&id) => {
                fields.insert(Field::File(file.file), v);
                let files = &mut nodes.get_mut(&id).unwrap().files;
                files.retain(|entry| entry.id != file.file);
                if let Some(mut entry) = file.entry.clone() {
                    entry.id = file.file;
                    files.push(entry);
                    files.sort_by_key(|entry| entry.id);
                }
            }
            _ => {}
        }
    }

    let mut view = Projection::default();
    for &id in nodes.keys() {
        let created_at = fields[&Field::Birth(id)].hlc.physical_ms();
        view.stamps.insert(id, Stamp { created_at, updated_at: created_at });
    }
    for (field, version) in &fields {
        if !matches!(field, Field::Owner(_)) {
            let stamp = view.stamps.get_mut(&ops[version].node()).unwrap();
            stamp.updated_at = stamp.updated_at.max(version.hlc.physical_ms());
        }
    }
    for (&id, node) in &nodes {
        let mut row = node.clone();
        row.children =
            nodes.iter().filter(|(child, n)| n.parent == Some(id) && !deleted.contains(child)).map(|(&child, _)| child).collect();
        row.children.sort_by_key(|child| (&nodes[child].order, *child));
        let path: Vec<_> = std::iter::successors(Some(id), |p| nodes[p].parent).collect();
        let root = *path.last().unwrap();
        let placed = nodes[&root].kind == Kind::Page;
        if placed {
            let updated = view.stamps[&id].updated_at;
            let page = view.stamps.get_mut(&root).unwrap();
            page.updated_at = page.updated_at.max(updated);
        }
        if let Some(&ancestor) = path.iter().find(|p| deleted.contains(p)) {
            view.deleted_with.insert(id, ancestor);
            view.graph.tombstones.insert(id, row);
        } else if placed {
            view.graph.nodes.insert(id, row);
        } else {
            view.waiting.insert(id, row);
        }
    }
    (fields, view)
}

/* === Private Functions === */

/* === Tests === */
