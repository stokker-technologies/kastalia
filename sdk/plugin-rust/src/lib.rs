/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Typed Harmos guest bindings. Register only the dependencies the command needs.
//! Use `Context::operation` directly or accept a `Host<Request>` to test against a mock.
//!
//! The README's example is compiled as a doctest, so it stays true.

/* === Modules === */

/// The README's example, compiled by `cargo test --doc`.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeExample;

/* === Re-Exports === */

pub use harmos::plugin::{Context, Dependency, Registrar};
pub use harmos::wasm::Registration;
pub use harmos::{Error, OperationRequest, Result};
pub use kastalia_protocol::plugin::{graph, v1::*};

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use harmos::Visibility;
use harmos::plugin::{Operation, Plugin};

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/// One typed child operation. A mock need only implement the calls used by its command.
pub trait Host<Q: OperationRequest> {
    fn call(&self, request: Q) -> impl Future<Output = Result<Q::Response>>;
}

/* === Implementations === */

impl<Q: OperationRequest> Host<Q> for Context {
    async fn call(&self, request: Q) -> Result<Q::Response> {
        self.operation(request).await
    }
}

/* === Public Functions === */

/// Declare the command entry point and its typed dependencies for Harmos component registration.
pub fn register(
    guest: &str, version: &str, dependencies: impl FnOnce(&mut Registrar<'_>) -> Result<()>,
    invoke: impl AsyncFn(&Context, InvokeCommandRequest) -> Result<InvokeCommandResponse> + Send + Sync + 'static,
) -> Result<Registration> {
    if !guest.starts_with(|c: char| c.is_ascii_lowercase())
        || !guest.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err(Error::Invalid("expected a Harmos guest id matching [a-z][a-z0-9_]*".into()));
    }
    let plugin = Plugin::new(guest, version).register(|ctx| {
        dependencies(ctx)?;
        ctx.register(Operation::new(InvokeCommandRequest::ID, invoke).visibility(Visibility::Public))
    })?;
    Ok(Registration::new(plugin))
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use prost_reflect::ReflectMessage;

    fn check_fingerprint(id: &str, fingerprint: &[u8]) {
        let descriptor = InvokeCommandRequest::default().descriptor();
        let pool = descriptor.parent_pool();
        let (service, method) = id.split_once('/').unwrap();
        let service = pool.get_service_by_name(service).unwrap();
        let method = service.methods().find(|m| m.name() == method).unwrap();
        let contract = harmos_protocol::model::Protobuf {
            descriptors: kastalia_protocol::plugin::DESCRIPTORS.to_vec(),
            request: method.input().full_name().into(),
            response: method.output().full_name().into(),
            ..Default::default()
        };
        assert_eq!(harmos_protocol::schema::host_fingerprint(id, &contract).unwrap(), fingerprint);
    }

    #[test]
    fn invalid_guest_ids() {
        for guest in ["org.example", "1anki"] {
            let result = register(
                guest,
                "1.0.0",
                |_| panic!("invalid guest reached dependency registration"),
                async |_, _| Ok(InvokeCommandResponse {}),
            );
            assert!(matches!(result, Err(Error::Invalid(_))), "{guest}");
        }
    }

    #[test]
    fn command_and_all_dependencies_have_distinct_contracts() {
        let registration = register(
            "probe",
            "1.0.0",
            |ctx| {
                ctx.register(Dependency::<graph::GetBlockRequest>::new())?;
                ctx.register(Dependency::<graph::GetPageRequest>::new())?;
                ctx.register(Dependency::<graph::GetTreeRequest>::new())?;
                ctx.register(Dependency::<graph::ListChildrenRequest>::new())?;
                ctx.register(Dependency::<graph::SearchRequest>::new())?;
                ctx.register(Dependency::<graph::QueryBlocksRequest>::new())?;
                ctx.register(Dependency::<graph::SetContentRequest>::new())?;
                ctx.register(Dependency::<graph::CreatePageRequest>::new())?;
                ctx.register(Dependency::<graph::RunQueryRequest>::new())?;
                ctx.register(Dependency::<HttpPostJsonRequest>::new())?;
                ctx.register(Dependency::<ReadAttachmentRequest>::new())?;
                ctx.register(Dependency::<EvaluateAnkiNotesRequest>::new())?;
                ctx.register(Dependency::<GetOwnPropertiesRequest>::new())?;
                ctx.register(Dependency::<SetOwnPropertiesRequest>::new())?;
                ctx.register(Dependency::<GetSettingsRequest>::new())?;
                ctx.register(Dependency::<SetBadgeRequest>::new())?;
                ctx.register(Dependency::<ShowMessageRequest>::new())
            },
            async |_, _| Ok(InvokeCommandResponse {}),
        )
        .unwrap();
        let metadata = registration.metadata().unwrap();
        let declarations = metadata.declarations.unwrap();
        assert_eq!(declarations.operations.len(), 1);
        let command = &declarations.operations[0];
        assert_eq!(command.id, "kastalia.plugin.v1.PluginService/InvokeCommand");
        harmos_protocol::schema::plugin_operation_identity(&command.id).unwrap();
        check_fingerprint(&command.id, &command.fingerprint);
        let mut fingerprints = std::collections::HashSet::from([command.fingerprint.as_slice()]);
        assert_eq!(metadata.requirements.len(), 17);
        for required in &metadata.requirements {
            assert_eq!(harmos_protocol::schema::operation_identity(&required.id).unwrap(), harmos_protocol::schema::Executor::Host);
            check_fingerprint(&required.id, &required.fingerprint);
            assert!(fingerprints.insert(&required.fingerprint));
        }
    }
}
