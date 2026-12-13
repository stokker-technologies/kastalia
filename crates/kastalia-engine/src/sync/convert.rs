/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Between the change log's envelopes and roles and their `kastalia.sync.v1` messages.

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use kastalia_protocol::sync::v1 as pb;

// Local Imports
use kastalia_domain::{NodeId, Op};
use kastalia_storage::{Envelope, Role, store::encode_op};

/* === Public Functions === */

pub fn envelope_to_pb(envelope: &Envelope) -> pb::Envelope {
    pb::Envelope {
        device: envelope.device.to_string(),
        counter: envelope.counter,
        hlc: envelope.hlc,
        at: envelope.at,
        actor: envelope.actor.clone(),
        cause: envelope.cause.clone(),
        edit: envelope.edit.clone(),
        batch: envelope.batch,
        op: Some(envelope.op.clone()),
        seq: envelope.server_seq.unwrap_or(0),
    }
}

/// The envelope a message carries; `None` for a malformed device id or a missing operation.
pub fn envelope_from_pb(envelope: pb::Envelope) -> Option<Envelope> {
    Some(Envelope {
        device: NodeId::parse(&envelope.device)?,
        counter: envelope.counter,
        hlc: envelope.hlc,
        at: envelope.at,
        actor: envelope.actor,
        cause: envelope.cause,
        edit: envelope.edit,
        batch: envelope.batch,
        op: envelope.op?,
        server_seq: (envelope.seq > 0).then_some(envelope.seq),
    })
}

pub fn role_to_pb(role: Option<Role>) -> pb::Role {
    match role {
        None => pb::Role::Unspecified,
        Some(Role::Viewer) => pb::Role::Viewer,
        Some(Role::Editor) => pb::Role::Editor,
        Some(Role::Owner) => pb::Role::Owner,
    }
}

pub fn role_from_pb(role: i32) -> Option<Role> {
    match pb::Role::try_from(role).ok()? {
        pb::Role::Unspecified => None,
        pb::Role::Viewer => Some(Role::Viewer),
        pb::Role::Editor => Some(Role::Editor),
        pb::Role::Owner => Some(Role::Owner),
    }
}

/// Envelopes for a snapshot's operations, logged by the replica that starts from them under an id
/// derived from the graph and the head, with sequence number 0: already in the graph, never pushed.
pub fn snapshot_envelopes(graph: NodeId, head: i64, ops: impl IntoIterator<Item = kastalia_protocol::model::v1::Op>) -> Vec<Envelope> {
    let origin = NodeId::derive(graph, &format!("snapshot-{head}"));
    ops.into_iter()
        .zip(1..)
        .map(|(op, counter)| Envelope {
            device: origin,
            counter,
            hlc: 0,
            at: 0,
            actor: crate::sync::PRINCIPAL.into(),
            cause: "edit".into(),
            edit: "snapshot".into(),
            batch: 1,
            op,
            server_seq: Some(0),
        })
        .collect()
}

/// The snapshot operations of a graph, encoded.
pub fn snapshot_ops(graph: &kastalia_domain::Graph) -> Vec<kastalia_protocol::model::v1::Op> {
    kastalia_domain::snapshot(graph).iter().map(encode_op).collect()
}

/// The content hashes of the files an operation attaches.
pub fn attached_hash(op: &kastalia_protocol::model::v1::Op) -> Option<String> {
    match kastalia_storage::decode_op(op)? {
        Op::File(file) => file.entry.map(|entry| entry.hash),
        _ => None,
    }
}
