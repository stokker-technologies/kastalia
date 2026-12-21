/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Harmos supplies the caller scope. Only the host can insert the local activation into a call.

/* === Imports === */

use std::sync::{Arc, Mutex};

use harmos_protocol::model;
use harmos_runtime::guest::{PluginGeneration, PluginScope};
use harmos_runtime::operations::{ExecutionContext, Lane, ProtobufOperation, Registration, ServingError, Visibility};
use kastalia_protocol::plugin::{DESCRIPTORS, v1};
use prost::Message;
use tokio::sync::{Notify, mpsc};

use crate::Manifest;
use crate::runtime::{Error, Notice, Result};

/* === Constants === */

pub(crate) const COMMAND: &str = "kastalia.plugin.v1.PluginService/InvokeCommand";
const HOST: &str = "kastalia.host.v1.HostService/";

/* === Macros === */

macro_rules! operations {
    ($($name:ident($request:ident, $response:ident, $handler:ident)),+ $(,)?) => {
        $(
            struct $name;

            impl ProtobufOperation for $name {
                type Request = v1::$request;
                type Response = v1::$response;
                type Endpoints = ();
                const ID: &'static str = concat!("kastalia.host.v1.HostService/", stringify!($name));
                const POLICY: harmos_runtime::OperationPolicy = harmos_operations::host::POLICY;
                const VISIBILITY: Visibility = Visibility::Public;

                async fn run(context: ExecutionContext, request: Self::Request, _: &()) -> std::result::Result<Self::Response,ServingError> {
                    authorize(&context, Self::ID)
                        .and_then(|command| $handler(command, Self::ID, request))
                        .map_err(|e| ServingError::Native(Arc::new(e)))
                }
            }
        )+
        pub(crate) fn registration(lane: Lane) -> Result<Registration> {
            Ok(Registration::new(lane)$(.protobuf::<$name>()?)+)
        }
    }
}

operations! {
    HttpPostJson(HttpPostJsonRequest,HttpPostJsonResponse, unavailable),
    ReadAttachment(ReadAttachmentRequest,ReadAttachmentResponse, unavailable),
    EvaluateAnkiNotes(EvaluateAnkiNotesRequest,EvaluateAnkiNotesResponse, unavailable),
    GetOwnProperties(GetOwnPropertiesRequest,GetOwnPropertiesResponse, unavailable),
    SetOwnProperties(SetOwnPropertiesRequest,SetOwnPropertiesResponse, unavailable),
    GetSettings(GetSettingsRequest,GetSettingsResponse, get_settings),
    SetBadge(SetBadgeRequest,SetBadgeResponse, unavailable),
    ShowMessage(ShowMessageRequest,ShowMessageResponse, show_message),
}

/* === Structs === */

/// A command's settings travel with its authenticated activation. No guest request selects a package.
pub(crate) struct Invocation {
    pub active: Arc<Activation>,
    pub settings: v1::GetSettingsResponse,
}

pub(crate) struct Activation {
    pub manifest: Manifest,
    pub generation: PluginGeneration,
    pub notices: Mutex<Option<mpsc::Sender<Notice>>>,
    pub cancelled: Notify,
}

/* === Implementations === */

impl Activation {
    pub fn revoke(&self) {
        self.notices.lock().expect("notice sender").take();
        // One command slot. Keep a permit even if the task hasn't started waiting yet.
        self.cancelled.notify_one();
    }
    pub fn live(&self) -> bool {
        self.notices.lock().expect("notice sender").is_some()
    }
}

/* === Private Functions === */

fn authorize<'a>(context: &'a ExecutionContext, id: &str) -> Result<&'a Invocation> {
    let scope = context.resource::<PluginScope>().map_err(|_| Error::Denied("missing caller scope"))?;
    let command = context.call.get::<Invocation>().ok_or(Error::Denied("missing activation"))?;
    let active = &command.active;
    if !scope.is_ready()
        || scope.owner() != active.manifest.guest
        || scope.generation() != active.generation
        || !allowed(&active.manifest, id)
    {
        return Err(Error::Denied("unauthorized caller"));
    }
    if !active.live() {
        return Err(Error::Denied("revoked activation"));
    }
    Ok(command)
}

fn unavailable<Q, R>(_: &Invocation, id: &str, _: Q) -> Result<R> {
    Err(Error::Unavailable(id.to_owned()))
}

fn get_settings(command: &Invocation, _: &str, _: v1::GetSettingsRequest) -> Result<v1::GetSettingsResponse> {
    Ok(command.settings.clone())
}

fn show_message(command: &Invocation, _: &str, message: v1::ShowMessageRequest) -> Result<v1::ShowMessageResponse> {
    let active = &command.active;
    let sender = active.notices.lock().expect("notice sender");
    let sender = sender.as_ref().ok_or(Error::Denied("revoked activation"))?;
    if message.text.len() > 4096 || message.text.contains(char::is_control) || message.severity() == v1::Severity::Unspecified {
        return Err(Error::Denied("invalid message"));
    }
    sender
        .try_send(Notice {
            package: active.manifest.id.clone(),
            guest: active.manifest.guest.clone(),
            generation: active.generation.get(),
            message,
        })
        .map_err(|_| Error::Denied("notice channel unavailable"))?;
    Ok(v1::ShowMessageResponse {})
}

fn allowed(manifest: &Manifest, id: &str) -> bool {
    let p = &manifest.permissions;
    match id {
        HttpPostJson::ID => !p.network.is_empty(),
        ReadAttachment::ID => p.attachments.is_some(),
        EvaluateAnkiNotes::ID => p.evaluated_anki_notes,
        GetOwnProperties::ID | SetOwnProperties::ID => p.properties.is_some(),
        SetBadge::ID => !manifest.contributes.badges.is_empty(),
        GetSettings::ID | ShowMessage::ID => true,
        _ => false,
    }
}

pub(crate) fn verify(manifest: &Manifest, guest: &harmos_protocol::plugin::GuestRegistration) -> Result<()> {
    let declarations = guest.declarations.as_ref().ok_or(Error::Invalid("missing declarations"))?;
    if guest.id != manifest.guest
        || guest.version != manifest.version.to_string()
        || !declarations.streams.is_empty()
        || !declarations.lanes.is_empty()
        || declarations.digest != harmos_protocol::schema::declarations_digest(declarations)
    {
        return Err(Error::Invalid("guest identity, version or declarations differ"));
    }
    let [command] = declarations.operations.as_slice() else {
        return Err(Error::Invalid("expected one command entry point"));
    };
    if command.id != COMMAND
        || command.visibility() != model::Visibility::Public
        || command.fingerprint != fingerprint(COMMAND, "InvokeCommand")?
        || !command.lane.is_empty()
    {
        return Err(Error::Invalid("invalid command contract"));
    }
    if guest.requirements.len() > 8 || guest.requirements.len() != declarations.requires.len() {
        return Err(Error::Invalid("inconsistent dependencies"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for requirement in &guest.requirements {
        let id = &requirement.id;
        if !seen.insert(id)
            || !allowed(manifest, id)
            || requirement.fingerprint != fingerprint(id, &id[HOST.len()..])?
            || !declarations.requires.iter().any(|d| d.id == *id && d.fingerprint == requirement.fingerprint)
        {
            return Err(Error::Denied("unknown, mismatched or unapproved dependency"));
        }
    }
    match (&manifest.contributes.settings, declarations.sections.as_slice()) {
        (None, []) => Ok(()),
        (Some(settings), [section]) if section.r#type == "harmos.model.v1.SettingsDeclarations" => {
            let actual =
                model::SettingsDeclarations::decode(section.payload.as_slice()).map_err(|_| Error::Invalid("invalid guest settings"))?;
            let expected: Vec<_> = settings
                .fields
                .iter()
                .map(|field| model::SettingDeclaration {
                    name: field.id.clone(),
                    title: field.title.clone(),
                    default: Some(field.default.harmos()),
                    ..Default::default()
                })
                .collect();
            if actual.values != expected {
                return Err(Error::Invalid("guest settings differ"));
            }
            Ok(())
        }
        _ => Err(Error::Invalid("undeclared or missing guest sections")),
    }
}

fn fingerprint(id: &str, method: &str) -> Result<Vec<u8>> {
    let contract = model::Protobuf {
        descriptors: DESCRIPTORS.to_vec(),
        request: format!("kastalia.plugin.v1.{method}Request"),
        response: format!("kastalia.plugin.v1.{method}Response"),
        ..Default::default()
    };
    harmos_protocol::schema::host_fingerprint(id, &contract).map_err(Error::host)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use harmos_runtime::operations::{CallContext, ResourceSet};

    #[test]
    fn scope_required() {
        let mut forged = CallContext::default();
        forged.insert(String::from("fixture")).unwrap();
        let context = ExecutionContext::new(ResourceSet::new(), forged);
        for id in [ShowMessage::ID, GetSettings::ID] {
            assert!(matches!(authorize(&context, id), Err(Error::Denied("missing caller scope"))));
        }
    }

    #[test]
    fn limited_dependencies() {
        let manifest = Manifest::parse(include_str!("../../../sdk/plugin-rust/examples/plugin.toml")).unwrap();
        assert!(allowed(&manifest, HttpPostJson::ID));
        for id in [
            ReadAttachment::ID,
            GetOwnProperties::ID,
            SetOwnProperties::ID,
            SetBadge::ID,
            EvaluateAnkiNotes::ID,
            COMMAND,
            "other.plugin.v1.Plugin/Run",
        ] {
            assert!(!allowed(&manifest, id));
        }
    }
}
