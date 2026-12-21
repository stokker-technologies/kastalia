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
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

// Third Party Imports
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

// Local Imports
use crate::{BridgeHost, Outcome};
use kastalia_plugin::{AnkiNote, GetOwnPropertiesRequest, GetOwnPropertiesResponse, Property, SetOwnPropertiesRequest};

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

    // Full Anki state includes preserved fields, audio and additional tags.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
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
        (receipt.v == 1 && receipt.note > 0 && digest(&receipt.hash) && receipt.snapshot.as_ref().is_none_or(digest)).then_some(receipt)
    }

    pub fn matches(&self, current: &str) -> bool {
        self.snapshot.as_ref().unwrap_or(&self.hash) == current
    }
}

/* === Public Functions === */

pub fn hash(card: &AnkiNote, fields: &BTreeMap<String, String>, tags: &BTreeSet<String>) -> Outcome<String> {
    let bytes = serde_json::to_vec(&(&card.model, &card.deck, fields, tags)).map_err(|_| "Cannot fingerprint card.")?;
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

pub async fn save(host: &impl BridgeHost, card: &AnkiNote, props: &GetOwnPropertiesResponse, receipt: Receipt) -> Outcome<()> {
    let value = serde_json::to_string(&receipt).map_err(|_| "Cannot encode Anki link.")?;
    if local(props).and_then(|p| p.value.as_ref()) == Some(&value) {
        return Ok(());
    }
    let mut request = SetOwnPropertiesRequest {
        expected_revision: props.revision,
        changes: vec![Property {
            block: card.block.clone(),
            card_key: card.card_key.clone(),
            device_key: props.device_key.clone(),
            value: Some(value),
        }],
    };
    let result = host.call(request.clone()).await;
    if result.as_ref().is_err_and(|e| e.code() == "stale") {
        let fresh = read(host, card).await?;
        if fresh.device_key != props.device_key || local(&fresh) != local(props) {
            return Err("Anki link changed during send. Check the card before retrying.".into());
        }
        request.expected_revision = fresh.revision;
        host.call(request).await.map_err(|_| "Could not save Anki link after retry.")?;
    } else {
        result.map_err(|_| "Could not save Anki link.")?;
    }
    Ok(())
}

/* === Private Functions === */

fn local(props: &GetOwnPropertiesResponse) -> Option<&Property> {
    props.entries.iter().find(|p| p.device_key == props.device_key)
}

/* === Tests === */
