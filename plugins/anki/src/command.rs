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
use std::collections::BTreeSet;

// Third Party Imports
use serde_json::json;

// Local Imports
use crate::{
    BridgeHost, Outcome,
    anki::{Action, Catalog, call},
    cards::{self, Change},
};
use kastalia_plugin::{
    BadgeState, EvaluateAnkiNotesRequest, GetSettingsRequest, InvokeCommandRequest, SetBadgeRequest, Severity, ShowMessageRequest, Surface,
    graph, typed_setting,
};

/* === Constants === */

const OFFLINE: &str = "Open Anki with AnkiConnect, then run Send to Anki again. Anki Bridge v1 does not support API keys.";
const OLD: &str = "AnkiConnect version 6 or later is required.";
const LIMIT: usize = 1000;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Default)]
struct Summary {
    new: usize,
    updated: usize,
    unchanged: usize,
    conflicts: usize,
    errors: usize,
    waiting: usize,
    message: String,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Summary {
    fn notice(self) -> ShowMessageRequest {
        let sent = self.new + self.updated + self.unchanged;
        let severity = if self.errors > 0 && sent == 0 {
            Severity::Error
        } else if self.waiting + self.errors + self.conflicts > 0 || !self.message.is_empty() {
            Severity::Warning
        } else {
            Severity::Info
        };
        let mut text = format!(
            "Sent {sent} {} to Anki: {} new, {} updated, {} unchanged.",
            if sent == 1 { "card" } else { "cards" },
            self.new,
            self.updated,
            self.unchanged
        );
        if self.conflicts > 0 {
            text.push_str(&format!(" {} updated, overwriting edits made in Anki.", self.conflicts));
        }
        if self.errors + self.waiting > 0 {
            let label = if self.errors == 1 { "error" } else { "errors" };
            text.push_str(&format!(" {} {label}, {} waiting.", self.errors, self.waiting));
        }
        if !self.message.is_empty() {
            text.push(' ');
            text.push_str(&self.message);
        }
        ShowMessageRequest { severity: severity as i32, text }
    }
}

/* === Public Functions === */

pub async fn badge(host: &impl BridgeHost, block: &str, state: BadgeState, hover: &str) -> Outcome<()> {
    let mut hover = hover.replace(char::is_control, " ");
    hover.truncate(hover.floor_char_boundary(512));
    match host
        .call(SetBadgeRequest {
            block: block.into(),
            badge: "sync".into(),
            state: state as i32,
            hover,
        })
        .await
    {
        Ok(_) => Ok(()),
        Err(error) if error.code() == "stale" => Ok(()),
        Err(_) => Err("Cannot set Anki badge.".into()),
    }
}

pub async fn send(host: &impl BridgeHost, request: InvokeCommandRequest) -> kastalia_plugin::Result<()> {
    let mut summary = Summary::default();
    if let Err(reason) = run(host, request, &mut summary).await {
        summary.errors += 1;
        summary.message = reason;
    }
    host.call(summary.notice()).await?;
    Ok(())
}

/* === Private Functions === */

async fn targets(host: &impl BridgeHost, request: InvokeCommandRequest) -> Outcome<Vec<String>> {
    if !request.selection.is_empty() {
        if request.selection.len() > 100 {
            return Err("Select at most 100 blocks.".into());
        }
        return Ok(request.selection);
    }
    if let Some(block) = request.block {
        return Ok(vec![block]);
    }
    if request.surface() != Surface::Page {
        return Err("Select a block to send.".into());
    }
    let page = request.page.ok_or("No page to send.")?;
    // GetTree refuses whole pages above 100 blocks. Walk only non-leaf parents.
    let mut stack = vec![(page.clone(), true)];
    let mut seen = BTreeSet::new();
    let mut blocks = Vec::new();
    while let Some((id, branch)) = stack.pop() {
        if !seen.insert(id.clone()) {
            return Err("Page changed during traversal.".into());
        }
        if branch {
            let list = host
                .call(graph::ListChildrenRequest { parent: id.clone() })
                .await
                .map_err(|_| "Cannot list page. Select fewer blocks or check for more than 100 siblings.")?;
            if list.blocks.len() > 100 || blocks.len() + stack.len() + list.blocks.len() + usize::from(id != page) > LIMIT {
                return Err("Page too large. Send a selection instead.".into());
            }
            stack.extend(list.blocks.into_iter().rev().map(|child| (child.id, child.child_count > 0)));
        }
        if id != page {
            blocks.push(id);
        }
    }
    Ok(blocks)
}

async fn run(host: &impl BridgeHost, request: InvokeCommandRequest, summary: &mut Summary) -> Outcome<()> {
    let unavailable = match call::<u32>(host, Action::Version, json!({})).await {
        Ok(6..) => None,
        Ok(_) => Some((BadgeState::Error, OLD)),
        Err(_) => Some((BadgeState::Waiting, OFFLINE)),
    };
    if let Some((_, reason)) = unavailable {
        summary.message = reason.into();
    }
    let blocks = targets(host, request).await?;
    let mut catalog = Catalog::default();
    let mut claimed = BTreeSet::new();
    let mut remaining = LIMIT;
    for batch in blocks.chunks(100) {
        let evaluated = host.call(EvaluateAnkiNotesRequest { blocks: batch.to_vec() }).await.map_err(|_| "Cannot evaluate Anki notes.")?;
        remaining = remaining.checked_sub(evaluated.notes.len()).ok_or("Too many notes. Send a smaller selection.")?;
        let mut revision = evaluated.revision;
        for block in batch {
            if !evaluated.notes.iter().any(|note| note.block == *block) {
                badge(host, block, BadgeState::Clear, "").await?;
            }
        }
        for group in evaluated.notes.chunk_by(|a, b| a.block == b.block) {
            let mut error = None;
            let mut conflict = false;
            let mut edited = false;
            for card in group {
                if let Some(message) = &card.typst_error {
                    summary.errors += 1;
                    error.get_or_insert(message.clone());
                    continue;
                }
                if let Some((state, _)) = unavailable {
                    if state == BadgeState::Waiting {
                        summary.waiting += 1;
                    } else {
                        summary.errors += 1;
                    }
                    continue;
                }
                match cards::send(host, &mut catalog, &mut claimed, card, group, &mut revision).await {
                    Ok(Change::Edited) => {
                        summary.waiting += 1;
                        edited = true;
                        break;
                    }
                    Ok(Change::New) => summary.new += 1,
                    Ok(Change::Updated { conflict: overwritten }) => {
                        summary.updated += 1;
                        summary.conflicts += usize::from(overwritten);
                        conflict |= overwritten;
                    }
                    Ok(Change::Unchanged) => summary.unchanged += 1,
                    Err(reason) => {
                        summary.errors += 1;
                        error.get_or_insert(reason);
                    }
                }
            }
            // Only one badge fits on a block. A later success must not hide an earlier failure.
            let (state, hover) = if let Some(reason) = error.as_deref() {
                (BadgeState::Error, reason)
            } else if edited {
                (BadgeState::Changed, "Edited while sending; send again")
            } else if let Some(status) = unavailable {
                status
            } else if conflict {
                (BadgeState::Sent, "Updated, overwriting edits made in Anki")
            } else {
                (BadgeState::Sent, "Sent to Anki")
            };
            badge(host, &group[0].block, state, hover).await?;
        }
    }
    if unavailable.is_none() {
        let settings = host.call(GetSettingsRequest {}).await.map_err(|_| "Cannot read sync preference.")?;
        if settings.schema == 1 && settings.values.iter().any(|s| s.id == "sync" && s.value == Some(typed_setting::Value::Flag(true))) {
            call::<()>(host, Action::Sync, json!({})).await.map_err(|_| "Anki sync failed.")?;
        }
    }
    Ok(())
}

/* === Tests === */
