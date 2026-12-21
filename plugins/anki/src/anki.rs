/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! The only path to AnkiConnect. Decode each result directly into its expected shape.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet};

// Third Party Imports
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;

// Local Imports
use crate::Outcome;
use kastalia_plugin::{Host, HttpPostJsonRequest};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Deserialize)]
struct Reply<T> {
    result: T,
    // A missing error or anything other than JSON null fails closed.
    error: (),
}

#[derive(Serialize)]
struct Request<P> {
    action: Action,
    version: u8,
    params: P,
}

#[derive(Default)]
pub struct Catalog {
    models: Option<Outcome<BTreeSet<String>>>,
    decks: Option<Outcome<BTreeSet<String>>>,
    fields: BTreeMap<String, Outcome<Vec<String>>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Field {
    value: String,
    #[serde(rename = "order")]
    _order: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Info {
    note_id: i64,
    model_name: String,

    #[serde(deserialize_with = "unique_fields")]
    fields: BTreeMap<String, Field>,

    tags: Vec<String>,
}

pub struct Note {
    pub id: i64,
    pub model: String,
    pub fields: BTreeMap<String, String>,
    pub tags: BTreeSet<String>,
}

/* === Enums === */

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Version,
    ModelNames,
    DeckNames,
    ModelFieldNames,
    NotesInfo,
    FindNotes,
    CanAddNotesWithErrorDetail,
    AddNotes,
    UpdateNoteFields,
    AddTags,
    StoreMediaFile,
    Sync,
}

/* === Traits === */

/* === Implementations === */

impl Catalog {
    pub async fn validate(&mut self, host: &impl Host<HttpPostJsonRequest>, card: &kastalia_plugin::AnkiNote) -> Outcome<&[String]> {
        if !contains(host, &mut self.models, Action::ModelNames, &card.model).await? {
            return Err(format!("Missing Anki model {}", card.model));
        }
        if !contains(host, &mut self.decks, Action::DeckNames, &card.deck).await? {
            return Err(format!("Missing Anki deck {}", card.deck));
        }
        if !self.fields.contains_key(&card.model) {
            if self.fields.len() >= 100 {
                return Err("Too many note types in one command.".into());
            }
            let fields: Outcome<Vec<String>> = call(host, Action::ModelFieldNames, json!({"modelName":card.model})).await;
            self.fields.insert(
                card.model.clone(),
                fields.and_then(|fields| {
                    if fields.is_empty()
                        || fields.len() > 200
                        || fields.iter().any(|f| f.is_empty() || f.len() > 512)
                        || fields.iter().collect::<BTreeSet<_>>().len() != fields.len()
                    {
                        return Err("Invalid Anki model fields.".into());
                    }
                    Ok(fields)
                }),
            );
        }
        let fields = self.fields[&card.model].as_ref().map_err(Clone::clone)?;
        for name in card.fields.keys() {
            if !fields.contains(name) {
                return Err(format!("Anki model {} has no field {name}", card.model));
            }
        }
        Ok(fields)
    }
}

/* === Public Functions === */

pub async fn call<T: DeserializeOwned>(host: &impl Host<HttpPostJsonRequest>, action: Action, params: impl Serialize) -> Outcome<T> {
    let json = serde_json::to_vec(&Request { action, version: 6, params }).map_err(|_| "Cannot encode Anki request.")?;
    if json.len() > 12 * 1024 * 1024 {
        return Err("Anki request too large.".into());
    }
    let response = host
        .call(HttpPostJsonRequest {
            scheme: "http".into(),
            host: "127.0.0.1".into(),
            port: 8765,
            json,
        })
        .await
        .map_err(|_| "AnkiConnect unavailable.")?;
    if response.status != 200 || response.json.len() > 4 * 1024 * 1024 {
        return Err("AnkiConnect returned an HTTP error or an oversized response.".into());
    }
    if response.json.trim_ascii_start().first() != Some(&b'{') {
        return Err("Expected an AnkiConnect response object.".into());
    }
    let Reply { result, error: () } = serde_json::from_slice(&response.json)
        .map_err(|_| "AnkiConnect reported an error or returned an invalid response. API keys are unsupported.")?;
    Ok(result)
}

pub async fn info(host: &impl Host<HttpPostJsonRequest>, id: i64) -> Outcome<Option<Note>> {
    // A missing ID is represented by an empty object. A partial record is an error.
    let [raw]: [Box<serde_json::value::RawValue>; 1] = call(host, Action::NotesInfo, json!({"notes":[id]})).await?;
    let object = raw.get().strip_prefix('{').and_then(|s| s.strip_suffix('}')).ok_or("Expected an Anki note object.")?;
    if object.trim().is_empty() {
        return Ok(None);
    }
    let info: Info = serde_json::from_str(raw.get()).map_err(|_| "Invalid Anki note.")?;
    if info.note_id != id || info.model_name.is_empty() || info.fields.is_empty() || info.tags.len() > 1000 {
        return Err("Invalid Anki note.".into());
    }
    Ok(Some(Note {
        id,
        model: info.model_name,
        fields: info.fields.into_iter().map(|(name, field)| (name, field.value)).collect(),
        tags: info.tags.into_iter().collect(),
    }))
}

pub fn query(model: &str, deck: &str, name: &str, value: &str) -> String {
    fn literal(text: &str) -> String {
        let mut escaped = String::new();
        for ch in text.chars() {
            if matches!(ch, '"' | '\\' | '*' | '_' | ':') {
                escaped.push('\\');
            }
            escaped.push(ch);
        }
        escaped
    }
    let deck = literal(deck);
    format!(r#""note:{}" "deck:{deck}" -"deck:{deck}::*" "{}:{}""#, literal(model), literal(name), literal(value))
}

/* === Private Functions === */

async fn names(host: &impl Host<HttpPostJsonRequest>, action: Action) -> Outcome<BTreeSet<String>> {
    let list: Vec<String> = call(host, action, json!({})).await?;
    if list.len() > 10000 || list.iter().any(|name| name.is_empty() || name.len() > 4096) {
        return Err("Invalid Anki catalog.".into());
    }
    Ok(list.into_iter().collect())
}

async fn contains(
    host: &impl Host<HttpPostJsonRequest>, cache: &mut Option<Outcome<BTreeSet<String>>>, action: Action, item: &str,
) -> Outcome<bool> {
    let names = match cache {
        Some(names) => names,
        None => cache.insert(names(host, action).await),
    };
    Ok(names.as_ref().map_err(Clone::clone)?.contains(item))
}

// Reject repeated keys before a second value can mask a non-empty Audio field.
fn unique_fields<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<BTreeMap<String, Field>, D::Error> {
    struct Fields;
    impl<'de> serde::de::Visitor<'de> for Fields {
        type Value = BTreeMap<String, Field>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a map of at most 200 unique Anki fields")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut fields = BTreeMap::new();
            while let Some((name, raw)) = map.next_entry::<String, &serde_json::value::RawValue>()? {
                // Serde also accepts positional arrays for structs. Require a JSON object.
                if !raw.get().starts_with('{') {
                    return Err(serde::de::Error::custom("expected an Anki field object"));
                }
                let field = serde_json::from_str(raw.get()).map_err(serde::de::Error::custom)?;
                if fields.len() >= 200 || fields.insert(name, field).is_some() {
                    return Err(serde::de::Error::custom("invalid Anki fields"));
                }
            }
            Ok(fields)
        }
    }
    deserializer.deserialize_map(Fields)
}

/* === Tests === */
