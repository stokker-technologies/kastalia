/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Invite links. An invite names the host by its device key, the graph, the invite and the role it
// grants, with the relay and direct addresses that reach the host, and carries its secret in the
// fragment, so the secret never reaches a server even when the link passes through a web page:
//
//     kastalia://join/<host key>/<graph id>?invite=<id>&role=editor&relay=<url>&addr=<ip:port>#k=<secret>

/* === Imports === */

// Standard Library Imports
use std::fmt;
use std::str::FromStr;

// Third Party Imports
use kastalia_transport::{EndpointAddr, EndpointId, RelayUrl, TransportAddr};
use sha2::{Digest, Sha256};
use tonic::Status;

// Local Imports
use crate::sync::device::hex;
use crate::sync::service::{Caller, Gate};
use kastalia_domain::NodeId;
use kastalia_storage::{Log, Role};

/* === Constants === */

const SCHEME: &str = "kastalia://join/";

/* === Structs === */

/// A parsed invite link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invite {
    pub host: EndpointAddr,
    pub graph: NodeId,
    pub id: String,
    pub role: Role,
    pub secret: String,
}

/// Admits peers by the device key their connection proved: the host's own key as the owner, and
/// others by the graph's access list, which invites fill.
pub struct PeerKeys {
    pub owner: EndpointId,
    pub owner_name: String,
}

/* === Enums === */

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InviteError {
    #[error("this is not a Kastalia invite link")]
    NotAnInvite,

    #[error("the invite link is incomplete: {0}")]
    Incomplete(&'static str),
}

/* === Implementations === */

impl Invite {
    /// A new invite to `graph` on the host at `host`, with a fresh id and secret.
    pub fn new(host: EndpointAddr, graph: NodeId, role: Role) -> Self {
        Self {
            host,
            graph,
            id: uuid::Uuid::new_v4().simple().to_string()[..12].to_owned(),
            role,
            secret: format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple()),
        }
    }

    /// What the host stores instead of the secret.
    pub fn secret_hash(&self) -> String {
        hash_secret(&self.secret)
    }
}

impl fmt::Display for Invite {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{SCHEME}{}/{}?invite={}&role={}", self.host.id, self.graph, self.id, self.role)?;
        for url in self.host.relay_urls() {
            write!(formatter, "&relay={url}")?;
        }
        for addr in self.host.ip_addrs() {
            write!(formatter, "&addr={addr}")?;
        }
        write!(formatter, "#k={}", self.secret)
    }
}

impl FromStr for Invite {
    type Err = InviteError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let rest = text.trim().strip_prefix(SCHEME).ok_or(InviteError::NotAnInvite)?;
        let (rest, fragment) = rest.split_once('#').ok_or(InviteError::Incomplete("secret"))?;
        let secret = fragment.strip_prefix("k=").filter(|secret| !secret.is_empty()).ok_or(InviteError::Incomplete("secret"))?;
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let (host, graph) = path.split_once('/').ok_or(InviteError::Incomplete("graph"))?;
        let host = EndpointId::from_str(host).map_err(|_| InviteError::Incomplete("host"))?;
        let graph = NodeId::parse(graph.trim_end_matches('/')).ok_or(InviteError::Incomplete("graph"))?;
        let (mut id, mut role, mut addrs) = (None, None, Vec::new());
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            match key {
                "invite" => id = Some(value.to_owned()),
                "role" => role = Role::parse(value),
                "relay" => addrs.extend(RelayUrl::from_str(value).ok().map(TransportAddr::Relay)),
                "addr" => addrs.extend(value.parse().ok().map(TransportAddr::Ip)),
                _ => {}
            }
        }
        Ok(Self {
            host: EndpointAddr::from_parts(host, addrs),
            graph,
            id: id.filter(|id| !id.is_empty()).ok_or(InviteError::Incomplete("invite"))?,
            role: role.ok_or(InviteError::Incomplete("role"))?,
            secret: secret.to_owned(),
        })
    }
}

impl Gate for PeerKeys {
    fn admit(&self, request: &tonic::Extensions, _: NodeId, log: &Log) -> Result<Option<Caller>, Status> {
        let key = request.get::<kastalia_transport::Caller>().ok_or_else(|| Status::unauthenticated("no device key"))?.0;
        if key == self.owner {
            return Ok(Some(Caller {
                id: key.to_string(),
                name: self.owner_name.clone(),
                role: Role::Owner,
            }));
        }
        let peer = log.peer(&key.to_string()).map_err(|error| Status::internal(error.to_string()))?;
        Ok(peer.map(|peer| Caller {
            id: peer.key,
            name: peer.name,
            role: peer.role,
        }))
    }
}

/* === Public Functions === */

/// The SHA-256 of an invite secret, in hexadecimal.
pub fn hash_secret(secret: &str) -> String {
    hex(&Sha256::digest(secret.as_bytes()))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invite_round_trips_through_its_link() {
        let key = kastalia_transport::SecretKey::generate();
        let host = EndpointAddr::new(key.public())
            .with_relay_url(RelayUrl::from_str("https://relay.example.com").unwrap())
            .with_ip_addr("192.168.1.20:4433".parse().unwrap());
        let invite = Invite::new(host, NodeId::generate(), Role::Editor);
        let link = invite.to_string();
        assert!(link.starts_with(SCHEME));
        assert_eq!(link.parse::<Invite>().unwrap(), invite);
        assert_eq!("https://example.com".parse::<Invite>(), Err(InviteError::NotAnInvite));
        assert_eq!(link.split('#').next().unwrap().parse::<Invite>(), Err(InviteError::Incomplete("secret")));
    }
}
