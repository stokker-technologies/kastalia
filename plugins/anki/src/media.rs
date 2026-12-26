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

// Third Party Imports
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Serialize;

// Local Imports
use crate::{
    BridgeHost, Outcome,
    anki::{Action, call},
};
use kastalia_plugin::{ReadAttachmentRequest, graph};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Serialize)]
struct Upload<'a> {
    filename: &'a str,
    data: String,
    #[serde(rename = "deleteExisting")]
    delete_existing: bool,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

pub async fn audio(host: &impl BridgeHost, id: &str) -> Outcome<Option<String>> {
    let block = host
        .call(graph::GetBlockRequest { block: id.into() })
        .await
        .map_err(|_| "Cannot inspect audio attachments.")?
        .block
        .ok_or("Audio source block missing.")?;
    if let Some(file) = recording(&block) {
        return upload(host, id, file).await.map(Some);
    }
    if block.child_count > 0 {
        let children =
            host.call(graph::ListChildrenRequest { parent: id.into() }).await.map_err(|_| "Cannot inspect child attachments.")?;
        if children.blocks.len() > 100 {
            return Err("Too many children.".into());
        }
        for child in &children.blocks {
            if let Some(file) = recording(child) {
                return upload(host, &child.id, file).await.map(Some);
            }
        }
    }
    Ok(None)
}

/* === Private Functions === */

fn recording(block: &graph::BlockInfo) -> Option<&graph::File> {
    block.files.iter().find(|file| file.mime.starts_with("audio/") && file.name.starts_with("kastalia-") && safe_name(&file.name))
}

fn safe_name(name: &str) -> bool {
    name.ends_with(".mp3")
        && name.len() <= 255
        && !name.contains(['/', '\\', ':', '[', ']', '<', '>', '"', '|', '?', '*'])
        && !name.contains(char::is_control)
}

async fn upload(host: &impl BridgeHost, block: &str, file: &graph::File) -> Outcome<String> {
    let attachment = host
        .call(ReadAttachmentRequest {
            block: block.into(),
            file_id: file.id.clone(),
        })
        .await
        .map_err(|_| "Cannot read audio attachment.")?;
    if attachment.name != file.name
        || attachment.sha256 != file.hash
        || !attachment.media_type.starts_with("audio/")
        || attachment.data.len() > 8 * 1024 * 1024
        || attachment.data.is_empty()
    {
        return Err("Invalid or changed audio attachment.".into());
    }
    let data = STANDARD.encode(&attachment.data);
    drop(attachment);
    let stored: String = call(
        host,
        Action::StoreMediaFile,
        Upload {
            filename: &file.name,
            data,
            delete_existing: false,
        },
    )
    .await?;
    if !safe_name(&stored) {
        return Err("Anki did not store the expected audio file.".into());
    }
    Ok(format!("[sound:{stored}]"))
}

/* === Tests === */
