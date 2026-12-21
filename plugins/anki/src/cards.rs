/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet};

// Third Party Imports
use serde::Deserialize;
use serde_json::json;

// Local Imports
use crate::{
    BridgeHost, Outcome,
    anki::{self, Action, Catalog, Note, call},
    command::badge,
    media,
    properties::{self, Receipt, hash},
};
use kastalia_plugin::{AnkiNote, BadgeState, GetOwnPropertiesResponse};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

type Fields = BTreeMap<String, String>;
type Tags = BTreeSet<String>;

/* === Structs === */

#[derive(Deserialize)]
struct Eligibility {
    #[serde(rename = "canAdd")]
    can_add: bool,

    error: Option<String>,
}

/* === Enums === */

pub enum Change {
    New,
    Updated { conflict: bool },
    Unchanged,
    Edited,
}

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

pub async fn send(
    host: &impl BridgeHost, catalog: &mut Catalog, claimed: &mut BTreeSet<i64>, card: &AnkiNote, group: &[AnkiNote], revision: &mut u64,
) -> Outcome<Change> {
    if card.fields.is_empty()
        || card.fields.len() > 200
        || card.tags.len() > 100
        || card.tags.iter().any(|t| t.is_empty() || t.contains(char::is_whitespace))
    {
        return Err("Invalid Anki fields or tags. Use one word per tag.".into());
    }
    let model = catalog.validate(host, card).await?;
    let props = properties::read(host, card).await?;
    let mut fields: Fields = card.fields.clone().into_iter().collect();
    let tags: Tags = card.tags.iter().cloned().collect();
    let source = hash((&card.model, &fields, &tags))?;
    // Protobuf maps have no order. Match the first supplied field in model order.
    let (name, value) = model.iter().find_map(|name| card.fields.get_key_value(name)).ok_or("No Anki fields.")?;
    if value.trim().is_empty() {
        return Err(format!("Cannot match an empty {name} field."));
    }
    let first = hash((&card.model, name, value))?;
    let existing = locate(host, card, name, &props, &source, (group.len() > 1).then_some(first.as_str())).await?;
    if let Some((note, _)) = &existing {
        if note.model != card.model || model.iter().any(|key| !note.fields.contains_key(key)) {
            return Err("Anki note does not match the expected model.".into());
        }
        claim(claimed, note.id)?;
    } else {
        badge(host, &card.block, BadgeState::New, "New Anki note").await?;
        check_add(host, card, &fields, &tags).await?;
    }
    if let Some(key) = model.iter().find(|key| key.eq_ignore_ascii_case("Audio"))
        && !fields.contains_key(key)
        && existing.as_ref().is_none_or(|(note, _)| note.fields[key].is_empty())
        && let Some(sound) = media::audio(host, &card.block).await?
    {
        fields.insert(key.clone(), sound);
    }
    let (note, change) = match existing {
        Some((mut note, conflict)) => {
            if fields.iter().any(|(key, value)| key.eq_ignore_ascii_case("Audio") && !value.is_empty() && note.fields[key].is_empty()) {
                let fresh = anki::info(host, note.id).await?.ok_or("Matched Anki note disappeared.")?;
                if fresh.model != note.model
                    || fresh.fields.get(name) != note.fields.get(name)
                    || model.iter().any(|key| !fresh.fields.contains_key(key))
                {
                    return Err("Anki note changed while sending.".into());
                }
                note = fresh;
            }
            let change = update(host, &mut note, fields, tags, conflict).await?;
            (note, change)
        }
        None => {
            let [id]: [i64; 1] = call(host, Action::AddNotes, params(card, &fields, &tags)).await?;
            if id <= 0 {
                return Err("Anki did not return a valid note ID.".into());
            }
            claim(claimed, id)?;
            for name in model {
                fields.entry(name.clone()).or_default();
            }
            (
                Note {
                    id,
                    model: card.model.clone(),
                    fields,
                    tags,
                },
                Change::New,
            )
        }
    };
    let receipt = Receipt {
        v: 2,
        note: note.id,
        snapshot: hash((&note.model, &note.fields))?,
        first: hash((&note.model, name, &note.fields[name]))?,
        hash: source,
    };
    if properties::save(host, card, group, revision, &props, receipt).await? { Ok(change) } else { Ok(Change::Edited) }
}

/* === Private Functions === */

fn claim(claimed: &mut BTreeSet<i64>, id: i64) -> Outcome<()> {
    if !claimed.insert(id) {
        return Err("Another card in this send matches the same Anki note".into());
    }
    Ok(())
}

async fn locate(
    host: &impl BridgeHost, card: &AnkiNote, name: &str, props: &GetOwnPropertiesResponse, source: &str, required_first: Option<&str>,
) -> Outcome<Option<(Note, bool)>> {
    for local in [true, false] {
        for entry in props.entries.iter().filter(|p| (p.device_key == props.device_key) == local) {
            let Some(receipt) = Receipt::parse(entry) else { continue };
            if required_first.is_some_and(|first| first != receipt.first) {
                continue;
            }
            let Some(note) = anki::info(host, receipt.note).await? else { continue };
            if note.model != card.model {
                continue;
            }
            let matches = receipt.snapshot == hash((&note.model, &note.fields))?;
            if matches || (note.fields.contains_key(name) && receipt.first == hash((&note.model, name, &note.fields[name]))?) {
                return Ok(Some((note, !matches && receipt.hash != source)));
            }
        }
    }

    let value = &card.fields[name];
    let query = anki::query(&card.model, &card.deck, name, value);
    let ids: Vec<i64> = call(host, Action::FindNotes, json!({"query":query})).await?;
    match ids.as_slice() {
        [] => Ok(None),
        [id] if *id > 0 => {
            let note = anki::info(host, *id).await?.ok_or("Matched Anki note disappeared.")?;
            if note.fields.get(name) != Some(value) {
                return Err(format!("Matched Anki note has a different {name}. Check the first field."));
            }
            Ok(Some((note, false)))
        }
        [_] => Err("Invalid Anki note ID.".into()),
        _ => Err("Several Anki notes match; make the first field unique.".into()),
    }
}

fn params(card: &AnkiNote, fields: &Fields, tags: &Tags) -> serde_json::Value {
    json!({"notes":[{
        "modelName":card.model, "deckName":card.deck, "fields":fields, "tags":tags,
    }]})
}

async fn check_add(host: &impl BridgeHost, card: &AnkiNote, fields: &Fields, tags: &Tags) -> Outcome<()> {
    let params = params(card, fields, tags);
    let [check]: [Eligibility; 1] = call(host, Action::CanAddNotesWithErrorDetail, &params).await?;
    if !check.can_add || check.error.is_some_and(|s| !s.is_empty()) {
        return Err("Anki cannot add this note. Check for duplicates or empty fields.".into());
    }
    Ok(())
}

async fn update(host: &impl BridgeHost, note: &mut Note, fields: Fields, tags: Tags, conflict: bool) -> Outcome<Change> {
    let changes: Fields = fields
        .into_iter()
        .filter(|(name, value)| {
            let current = &note.fields[name];
            current != value && (current.is_empty() || !name.eq_ignore_ascii_case("Audio"))
        })
        .collect();
    let missing: Vec<_> = tags.difference(&note.tags).cloned().collect();
    if changes.is_empty() && missing.is_empty() {
        return Ok(Change::Unchanged);
    }
    if !changes.is_empty() {
        call::<()>(host, Action::UpdateNoteFields, json!({"note":{"id":note.id,"fields":changes}})).await?;
        note.fields.extend(changes);
    }
    if !missing.is_empty() {
        call::<()>(host, Action::AddTags, json!({"notes":[note.id],"tags":missing.join(" ")})).await?;
        note.tags.extend(missing);
    }
    Ok(Change::Updated { conflict })
}

/* === Tests === */
