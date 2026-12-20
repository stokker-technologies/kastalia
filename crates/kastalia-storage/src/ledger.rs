/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Durable field winners and ordered structural history.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeSet;

// Third Party Imports
use rusqlite::{Connection, Transaction, params};

// Local Imports
use crate::store::parse_id;
use crate::{Error, Result, decode_op};
use kastalia_domain::merge::{Delta, Field, Hlc, Merge, Movement, Tree, Version};
use kastalia_domain::{FileId, NodeId, Op};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

pub(crate) fn originals(db: &Connection, provisional: bool) -> Result<Vec<(Version, Op)>> {
    let mut statement = db.prepare("SELECT hlc,device,counter,payload FROM changes WHERE provisional<=?1 ORDER BY hlc,device,counter")?;
    let mut rows = statement.query([provisional])?;
    let mut ops = Vec::new();
    while let Some(row) = rows.next()? {
        if let Some(op) = decode_op(&kastalia_protocol::decode(&row.get::<_, Vec<u8>>(3)?)?) {
            ops.push((version(row, 0)?, op));
        }
    }
    Ok(ops)
}

/// Visit the version index backwards. Only the newest explicit scalar can ever win,
/// even when a late birth changes the defaults or the node's kind. Keep this candidate
/// even if masked or waiting. Files, members and both trees retain their full inputs.
/// SQLite remains authoritative for duplicate identities, export and relay.
fn candidates(db: &Connection) -> Result<Vec<(Version, Op)>> {
    let mut statement = db.prepare("SELECT hlc,device,counter,op,node,payload FROM changes ORDER BY hlc DESC,device DESC,counter DESC")?;
    let mut rows = statement.query([])?;
    let mut ops = Vec::new();
    let mut seen = BTreeSet::new();
    while let Some(row) = rows.next()? {
        let scalar: Option<fn(NodeId) -> Field> = match text(row, 3)? {
            "text" => Some(Field::Text),
            "fold" => Some(Field::Fold),
            "title" => Some(Field::Title),
            "delete" | "undelete" => Some(Field::Deleted),
            _ => None,
        };
        if let Some(field) = scalar
            && !seen.insert(field(parse_id(text(row, 4)?)?))
        {
            continue;
        }
        let payload = row.get_ref(5)?.as_blob().map_err(rusqlite::Error::from)?;
        if let Some(op) = decode_op(&kastalia_protocol::decode(payload)?) {
            ops.push((version(row, 0)?, op));
        }
    }
    ops.reverse();
    Ok(ops)
}

/// Reads the ledger, the movements and their tail in one snapshot: another connection can commit
/// between separate statements, and a tail row missing from the history would not restore. A
/// savepoint opens a read transaction on its own and nests inside one the caller already holds.
pub(crate) fn restore(db: &Connection, clock: Hlc, now: i64) -> Result<Merge> {
    db.execute_batch("SAVEPOINT restore_merge")?;
    let merge = read_merge(db, clock, now);
    db.execute_batch("RELEASE restore_merge")?;
    merge
}

fn read_merge(db: &Connection, clock: Hlc, now: i64) -> Result<Merge> {
    let mut fields = Vec::new();
    let mut statement = db.prepare("SELECT entity,field,key,member,hlc,device,counter FROM ledger")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let id = parse_id(text(row, 0)?)?;
        let field = match text(row, 1)? {
            "birth" => Field::Birth(id),
            "place" => Field::Place(id),
            "text" => Field::Text(id),
            "title" => Field::Title(id),
            "fold" => Field::Fold(id),
            "deleted" => Field::Deleted(id),
            "value" => Field::Value(id, row.get(2)?, row.get(3)?),
            "owner" => Field::Owner(FileId(id.0)),
            "file" => Field::File(FileId(id.0)),
            other => {
                return Err(Error::Corrupt {
                    id: id.to_string(),
                    field: "ledger",
                    value: other.into(),
                });
            }
        };
        fields.push((field, version(row, 4)?));
    }
    let mut history = Vec::new();
    let mut statement = db.prepare("SELECT tree,hlc,device,counter,node,parent,order_key FROM movements")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let tree = if row.get::<_, i64>(0)? == 0 { Tree::Outline } else { Tree::Namespace };
        history.push((
            (tree, version(row, 1)?),
            Movement {
                node: parse_id(text(row, 4)?)?,
                parent: row.get::<_, Option<String>>(5)?.as_deref().map(parse_id).transpose()?,
                order: row.get(6)?,
            },
        ));
    }
    let mut merge = Merge::restore(clock, now, candidates(db)?, fields, history)?;
    let mut tail = db.prepare(
        "SELECT hlc,device,counter,applied,old_hlc,old_device,old_counter FROM movements
        WHERE tree=?1 ORDER BY hlc DESC,device DESC,counter DESC LIMIT ?2",
    )?;
    for tree in [Tree::Outline, Tree::Namespace] {
        let mut rows = tail.query(params![tree as i64, kastalia_domain::merge::WINDOW as i64])?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next()? {
            let previous = if row.get::<_, Option<i64>>(4)?.is_some() { Some(version(row, 4)?) } else { None };
            entries.push((version(row, 0)?, row.get::<_, bool>(3)?.then_some(previous)));
        }
        entries.reverse();
        merge.warm(tree, entries);
    }
    Ok(merge)
}

pub(crate) fn save(tx: &Transaction<'_>, delta: &Delta) -> Result<()> {
    let mut write = tx.prepare("INSERT OR REPLACE INTO ledger VALUES(?1,?2,?3,?4,?5,?6,?7)")?;
    for (field, winner) in &delta.fields {
        let (entity, name) = match field {
            Field::Birth(id) => (*id, "birth"),
            Field::Title(id) => (*id, "title"),
            Field::Text(id) => (*id, "text"),
            Field::Deleted(id) => (*id, "deleted"),
            Field::Fold(id) => (*id, "fold"),
            Field::Place(id) => (*id, "place"),
            Field::Value(id, ..) => (*id, "value"),
            Field::Owner(file) => (NodeId(file.0), "owner"),
            Field::File(file) => (NodeId(file.0), "file"),
        };
        let (key, member) = match field {
            Field::Value(_, key, member) => (key.as_str(), member.as_str()),
            _ => ("", ""),
        };
        if let Some(v) = winner {
            write.execute(params![entity.to_string(), name, key, member, v.hlc.packed(), v.device.to_string(), v.counter])?;
        } else {
            tx.execute(
                "DELETE FROM ledger WHERE entity=?1 AND field=?2 AND key=?3 AND member=?4",
                params![entity.to_string(), name, key, member],
            )?;
        }
    }
    if delta.history.is_empty() && delta.inverses.is_empty() {
        return Ok(());
    }
    let mut write =
        tx.prepare("INSERT OR REPLACE INTO movements(tree,hlc,device,counter,node,parent,order_key,applied,old_hlc,old_device,old_counter) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)")?;
    for ((tree, v), movement) in &delta.history {
        if let Some(m) = movement {
            let inverse = delta.inverses.get(&(*tree, *v));
            let old = inverse.copied().flatten().flatten();
            write.execute(params![
                *tree as i64,
                v.hlc.packed(),
                v.device.to_string(),
                v.counter,
                m.node.to_string(),
                m.parent.map(|id| id.to_string()),
                m.order,
                inverse.is_some_and(Option::is_some),
                old.map(|v| v.hlc.packed()),
                old.map(|v| v.device.to_string()),
                old.map(|v| v.counter)
            ])?;
        } else {
            tx.execute(
                "DELETE FROM movements WHERE tree=?1 AND hlc=?2 AND device=?3 AND counter=?4",
                params![*tree as i64, v.hlc.packed(), v.device.to_string(), v.counter],
            )?;
        }
    }
    // Only pre-existing moves replayed after a late insertion need a second write.
    let mut updates = delta.inverses.iter().filter(|(k, _)| !delta.history.contains_key(k)).peekable();
    if updates.peek().is_none() {
        return Ok(());
    }
    let mut save = tx.prepare(
        "UPDATE movements SET applied=?5,old_hlc=?6,old_device=?7,old_counter=?8
        WHERE tree=?1 AND hlc=?2 AND device=?3 AND counter=?4",
    )?;
    for (&(tree, v), &inverse) in updates {
        let old = inverse.flatten();
        save.execute(params![
            tree as i64,
            v.hlc.packed(),
            v.device.to_string(),
            v.counter,
            inverse.is_some(),
            old.map(|v| v.hlc.packed()),
            old.map(|v| v.device.to_string()),
            old.map(|v| v.counter)
        ])?;
    }
    Ok(())
}

/* === Private Functions === */

fn text<'a>(row: &'a rusqlite::Row<'_>, index: usize) -> Result<&'a str> {
    Ok(row.get_ref(index)?.as_str().map_err(rusqlite::Error::from)?)
}

fn version(row: &rusqlite::Row<'_>, index: usize) -> Result<Version> {
    Ok(Version {
        hlc: Hlc::from_packed(row.get(index)?)?,
        device: parse_id(text(row, index + 1)?)?,
        counter: row.get(index + 2)?,
    })
}

/* === Tests === */
