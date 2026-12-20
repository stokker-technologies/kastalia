/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Plugin commands and host capabilities, shared by the desktop host and guests.

/* === Modules === */

#[rustfmt::skip]
#[allow(clippy::all, clippy::pedantic)]
pub mod v1;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports

/* === Constants === */

/// Protobuf descriptors for both Harmos executors.
pub const DESCRIPTORS: &[u8] = include_bytes!("plugin/v1.bin");

/* === Macros === */

#[cfg(any(feature = "plugin-sdk", feature = "plugin-host"))]
macro_rules! message {
    ($name:ident, $wire:literal) => {
        #[cfg(feature = "plugin-host")]
        impl prost_reflect::ReflectMessage for v1::$name {
            fn descriptor(&self) -> prost_reflect::MessageDescriptor {
                pool().get_message_by_name($wire).expect("generated plugin message")
            }
        }

        #[cfg(feature = "plugin-sdk")]
        impl harmos::Message for v1::$name {
            fn name() -> String {
                $wire.into()
            }
            fn types() -> harmos::encoding::FileDescriptorSet {
                prost::Message::decode(DESCRIPTORS).expect("generated plugin descriptors")
            }
        }
    };
}

#[cfg(any(feature = "plugin-sdk", feature = "plugin-host"))]
macro_rules! operation {
    ($request:ident, $response:ident, $id:literal) => {
        #[cfg(feature = "plugin-sdk")]
        impl harmos::OperationRequest for v1::$request {
            type Response = v1::$response;
            const ID: &'static str = $id;
        }
    };
}

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

#[cfg(any(feature = "plugin-sdk", feature = "plugin-host"))]
include!("plugin/sdk.rs");

/* === Public Functions === */

/* === Private Functions === */

#[cfg(feature = "plugin-host")]
fn pool() -> &'static prost_reflect::DescriptorPool {
    use harmos_protocol::model::Callers;
    use prost_reflect::prost_types::FileDescriptorSet;

    static POOL: std::sync::OnceLock<prost_reflect::DescriptorPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        let types: FileDescriptorSet = prost::Message::decode(DESCRIPTORS).expect("generated plugin descriptors");
        let mut callers = std::collections::BTreeMap::new();
        for file in types.file.iter().filter(|file| file.package() == "kastalia.host.v1") {
            for service in &file.service {
                for method in &service.method {
                    let id = format!("{}.{}/{}", file.package(), service.name(), method.name());
                    callers.insert(id, Callers::Plugins);
                }
            }
        }
        harmos_protocol::schema::with_method_callers(types, &callers).expect("plugin host caller options")
    })
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::v1::{GetOwnPropertiesResponse, Property, SetOwnPropertiesRequest};
    use prost::Message;

    #[cfg(feature = "plugin-host")]
    #[test]
    fn host_method_callers() {
        use prost_reflect::ReflectMessage;

        let descriptor = super::v1::HttpPostJsonRequest::default().descriptor();
        let service = descriptor.parent_pool().get_service_by_name("kastalia.host.v1.HostService").unwrap();
        assert_eq!(service.methods().len(), 8);
        for method in service.methods() {
            assert_eq!(harmos_protocol::schema::method_callers(&method).unwrap(), harmos_protocol::model::Callers::Plugins);
        }
    }

    #[test]
    fn device_entries_and_empty_values_survive_the_wire() {
        let local = Property {
            block: "block".into(),
            device_key: "0123456789abcdef0123456789abcdef".into(),
            card_key: "front".into(),
            value: Some(String::new()),
        };
        let remote = Property {
            device_key: "fedcba9876543210fedcba9876543210".into(),
            value: Some("remote".into()),
            ..local.clone()
        };
        let snapshot = GetOwnPropertiesResponse {
            device_key: local.device_key.clone(),
            entries: vec![local.clone(), remote],
            revision: 42,
        };
        assert_eq!(GetOwnPropertiesResponse::decode(snapshot.encode_to_vec().as_slice()).unwrap(), snapshot);
        let delete = SetOwnPropertiesRequest {
            expected_revision: snapshot.revision,
            changes: vec![Property { value: None, ..local }],
        };
        assert_eq!(SetOwnPropertiesRequest::decode(delete.encode_to_vec().as_slice()).unwrap(), delete);
    }
}
