/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Anki Bridge guest. All I/O goes through declared Kastalia operations.

/* === Modules === */

mod anki;
mod cards;
mod command;
mod media;
mod properties;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use kastalia_plugin::{
    Dependency, Error, EvaluateAnkiNotesRequest, GetOwnPropertiesRequest, GetSettingsRequest, Host, HttpPostJsonRequest,
    InvokeCommandResponse, ReadAttachmentRequest, Registration, SetBadgeRequest, SetOwnPropertiesRequest, ShowMessageRequest, graph,
    register,
};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

type Outcome<T> = Result<T, String>;

/* === Structs === */

/* === Enums === */

/* === Traits === */

trait BridgeHost:
    Host<HttpPostJsonRequest>
    + Host<EvaluateAnkiNotesRequest>
    + Host<GetOwnPropertiesRequest>
    + Host<SetOwnPropertiesRequest>
    + Host<GetSettingsRequest>
    + Host<SetBadgeRequest>
    + Host<ShowMessageRequest>
    + Host<graph::ListChildrenRequest>
    + Host<graph::GetBlockRequest>
    + Host<ReadAttachmentRequest>
{
}

/* === Implementations === */

impl BridgeHost for kastalia_plugin::Context {}

/* === Public Functions === */

#[allow(unsafe_code, reason = "Harmos links the guest by this registration symbol")]
#[cfg_attr(target_arch = "wasm32", unsafe(no_mangle))]
pub fn harmos_register() -> Registration {
    register(
        "kastalia_anki",
        "0.1.0",
        |ctx| {
            ctx.register(Dependency::<HttpPostJsonRequest>::new())?;
            ctx.register(Dependency::<EvaluateAnkiNotesRequest>::new())?;
            ctx.register(Dependency::<GetOwnPropertiesRequest>::new())?;
            ctx.register(Dependency::<SetOwnPropertiesRequest>::new())?;
            ctx.register(Dependency::<GetSettingsRequest>::new())?;
            ctx.register(Dependency::<SetBadgeRequest>::new())?;
            ctx.register(Dependency::<ShowMessageRequest>::new())?;
            ctx.register(Dependency::<graph::ListChildrenRequest>::new())?;
            ctx.register(Dependency::<graph::GetBlockRequest>::new())?;
            ctx.register(Dependency::<ReadAttachmentRequest>::new())?;
            ctx.register(harmos::SettingsDeclarations {
                values: vec![harmos::SettingDeclaration {
                    name: "sync".into(),
                    title: "Sync After Sending".into(),
                    default: Some(harmos::SettingValue {
                        value: Some(harmos::setting_value::Value::Flag(false)),
                    }),
                    ..Default::default()
                }],
            })
        },
        async |host, request| {
            if request.command != "send" {
                return Err(Error::Invalid("unknown command".into()));
            }
            command::send(host, request).await?;
            Ok(InvokeCommandResponse {})
        },
    )
    .expect("valid Anki Bridge declarations")
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests;
