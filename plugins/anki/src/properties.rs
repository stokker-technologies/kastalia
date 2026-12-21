/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Per-card receipts, scoped to this installation by the host.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fmt::Write;

// Third Party Imports
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

// Local Imports
use crate::{BridgeHost, Outcome};
use kastalia_plugin::{
    AnkiNote, EvaluateAnkiNotesRequest, GetOwnPropertiesRequest, GetOwnPropertiesResponse, Property, SetOwnPropertiesRequest,
};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Deserialize, Serialize)]
pub struct Receipt {
    pub v: u8,
    pub note: i64,
    // Source fields and tags, in canonical order.
    pub hash: String,

    // The Anki model and all fields, including preserved values.
    pub snapshot: String,
    pub first: String,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Receipt {
    pub fn parse(property: &Property) -> Option<Self> {
        let value = property.value.as_deref()?;
        if value.len() > 4096 {
            return None;
        }
        let receipt: Self = serde_json::from_str(value).ok()?;
        let digest = |s: &String| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        (receipt.v == 2 && receipt.note > 0 && digest(&receipt.hash) && digest(&receipt.snapshot) && digest(&receipt.first))
            .then_some(receipt)
    }
}

/* === Public Functions === */

pub fn hash(value: impl Serialize) -> Outcome<String> {
    let bytes = serde_json::to_vec(&value).map_err(|_| "Cannot fingerprint card.")?;
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(hex, "{byte:02x}").map_err(|_| "Cannot encode card digest.")?;
    }
    Ok(hex)
}

pub async fn read(host: &impl BridgeHost, card: &AnkiNote) -> Outcome<GetOwnPropertiesResponse> {
    let mut props = host.call(GetOwnPropertiesRequest { blocks: vec![card.block.clone()] }).await.map_err(|_| "Cannot read Anki links.")?;
    props.entries.retain(|p| p.block == card.block && p.card_key == card.card_key);
    if props.entries.len() > 32 {
        return Err("Too many device links for this card.".into());
    }
    Ok(props)
}

/// Only a successful write against the original batch advances its revision.
/// A retry verifies just this block and cannot rebase the rest of the batch.
pub async fn save(
    host: &impl BridgeHost, card: &AnkiNote, group: &[AnkiNote], revision: &mut u64, props: &GetOwnPropertiesResponse, receipt: Receipt,
) -> Outcome<bool> {
    let value = serde_json::to_string(&receipt).map_err(|_| "Cannot encode Anki link.")?;
    let unchanged = local(props).and_then(|p| p.value.as_ref()) == Some(&value);
    if unchanged && props.revision == *revision {
        return Ok(true);
    }
    let mut request = SetOwnPropertiesRequest {
        expected_revision: *revision,
        changes: vec![Property {
            block: card.block.clone(),
            card_key: card.card_key.clone(),
            device_key: props.device_key.clone(),
            value: Some(value),
        }],
    };
    if !unchanged {
        match host.call(request.clone()).await {
            Ok(saved) => {
                *revision = saved.revision;
                return Ok(true);
            }
            Err(error) if error.code() == "stale" => {}
            Err(_) => return Err("Could not save Anki link.".into()),
        }
    }

    let evaluated =
        host.call(EvaluateAnkiNotesRequest { blocks: vec![card.block.clone()] }).await.map_err(|_| "Cannot recheck Anki notes.")?;
    if evaluated.notes.len() != group.len()
        || evaluated.notes.iter().zip(group).any(|(new, old)| {
            new.typst_error.is_some() || new.block != old.block || new.card_key != old.card_key || new.fingerprint != old.fingerprint
        })
    {
        return Ok(false);
    }
    let fresh = read(host, card).await?;
    if fresh.device_key != props.device_key || local(&fresh) != local(props) {
        return Err("Anki link changed during send. Check the card before retrying.".into());
    }
    if unchanged {
        return Ok(fresh.revision == evaluated.revision);
    }
    request.expected_revision = evaluated.revision;
    match host.call(request).await {
        Ok(_) => Ok(true),
        Err(error) if error.code() == "stale" => Ok(false),
        Err(_) => Err("Could not save Anki link after retry.".into()),
    }
}

/* === Private Functions === */

fn local(props: &GetOwnPropertiesResponse) -> Option<&Property> {
    props.entries.iter().find(|p| p.device_key == props.device_key)
}

/* === Tests === */
