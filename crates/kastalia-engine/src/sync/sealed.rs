/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// End-to-end encryption on the replica's side. A server that relays a graph stores only what a
// [`Sealer`] made: each operation sealed under the graph key with its clear routing fields as
// associated data and signed by the device, each attached file sealed under a key derived from the
// graph key and the file's hash, stored under a locator only members can compute, and where someone
// is, sealed under the graph key too. `super::sharing` says which keys are the graph's.

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::fmt;

// Third Party Imports
use kastalia_crypto::blob::BlobKey;
use kastalia_crypto::envelope::{self, Header, Kind};
use kastalia_crypto::{DeviceKey, DevicePublic, GraphKey, Key, Signature, blob};
use kastalia_protocol::Message as _;
use kastalia_protocol::server::v2::account_service_client::AccountServiceClient;
use kastalia_protocol::sync::v1 as pb;
use kastalia_transport::MAX_MESSAGE;
use kastalia_transport::web::{ServerAddress, server_transport};

// Local Imports
use super::sharing::Shared;
use crate::error::{Error, Result};
use crate::sync::convert::envelope_to_pb;
use kastalia_domain::NodeId;
use kastalia_storage::Envelope;

/* === Constants === */

/// The response header a host sets when it relays sealed operations only.
pub const ENCRYPTION_HEADER: &str = "kastalia-encryption";

/// The value of [`ENCRYPTION_HEADER`] for a host that stores only sealed operations.
pub const SEALED: &str = "sealed";

/// The response header with a mark that changes with a graph's member list, who joined since and
/// the keys of its members, so replicas read those again only then.
pub const MEMBERS_HEADER: &str = "kastalia-members";

/// What a device is told that is signed in but lacks its account's keys.
pub const LOCKED: &str = "This device does not have the account's keys. Connect it to the server again.";

/// The context a graph key is sealed under, beside the graph id.
const GRAPH_KEY_CONTEXT: &[u8] = b"kastalia graph key v2 ";

/// The envelope id of where someone is.
const PLACE: &str = "place";

/* === Type Aliases === */

/// A client for a server's account service.
pub type Accounts = AccountServiceClient<kastalia_transport::web::Transport>;

/// A page and block someone is at.
pub(super) type Place = (Option<NodeId>, Option<NodeId>);

/* === Structs === */

/// Seals and opens one graph's operations and files on one server.
pub struct Sealer {
    graph: String,

    /// Every key the replica holds, by epoch.
    keys: Vec<GraphKey>,

    /// The epoch this server's members write under. Another server's may be newer.
    epoch: u32,
    device: DeviceKey,

    /// What to call the accounts on the graph.
    names: HashMap<String, String>,
}

/* === Implementations === */

impl Sealer {
    /// A sealer for `graph` with `keys`, which writes under the one of `epoch`, signing as `device`.
    pub fn new(graph: NodeId, mut keys: Vec<GraphKey>, epoch: u32, device: &DeviceKey) -> Result<Self> {
        keys.sort_by_key(|key| key.epoch);
        keys.dedup_by_key(|key| key.epoch);
        if !keys.iter().any(|key| key.epoch == epoch) {
            return Err(Error::Invalid("a sealer needs the graph's newest key".into()));
        }
        Ok(Self {
            graph: graph.to_string(),
            keys,
            epoch,
            device: device.clone(),
            names: HashMap::new(),
        })
    }

    /// A sealer for a graph as this device checked it on a server, with the keys `held` beside.
    pub(super) fn of(graph: NodeId, shared: &Shared, held: &[GraphKey], device: &DeviceKey) -> Result<Self> {
        let keys = shared.keys.iter().chain(held).cloned().collect();
        Ok(Self {
            names: shared.names(),
            ..Self::new(graph, keys, shared.list.epoch(), device)?
        })
    }

    fn current(&self) -> &GraphKey {
        self.keys.iter().find(|key| key.epoch == self.epoch).expect("a sealer holds the key it writes under")
    }

    /// What to call `account`.
    pub(super) fn name_of(&self, account: &str) -> String {
        self.names.get(account).cloned().unwrap_or_else(|| "Someone".into())
    }

    /// Where this person is, for the other members.
    pub(super) fn seal_place(&self, (page, block): Place) -> Result<Vec<u8>> {
        let text = |id: Option<NodeId>| id.map(|id| id.to_string()).unwrap_or_default();
        envelope::seal(self.current(), Kind::Presence, &self.place(), format!("{} {}", text(page), text(block)).as_bytes()).map_err(crypto)
    }

    /// Where someone is, from what [`Sealer::seal_place`] made: the page and the block, either of
    /// which may be empty.
    pub(super) fn open_place(&self, sealed: &[u8]) -> Option<(String, String)> {
        let text = String::from_utf8(envelope::open(&self.keys, Kind::Presence, &self.place(), sealed).ok()?).ok()?;
        text.split_once(' ').map(|(page, block)| (page.to_owned(), block.to_owned()))
    }

    fn place(&self) -> Header<'_> {
        Header {
            graph: &self.graph,
            id: PLACE,
            device: "",
            clock: &[],
        }
    }

    /// The message for `envelope` as a relay stores it: its routing fields in clear, the rest
    /// sealed under the newest key and signed by this device.
    pub fn seal(&self, envelope: &Envelope) -> Result<pb::Envelope> {
        let mut inner = envelope_to_pb(envelope);
        inner.seq = 0;
        let (device, id, clock) = (envelope.device.to_string(), envelope.counter.to_string(), envelope.hlc.to_be_bytes());
        let header = Header {
            graph: &self.graph,
            id: &id,
            device: &device,
            clock: &clock,
        };
        let key = self.current();
        let sealed = envelope::seal(key, Kind::Operation, &header, &inner.encode_to_vec()).map_err(crypto)?;
        let signature = self.device.sign(&envelope::signing_message(&header, &sealed));
        Ok(pb::Envelope {
            device,
            counter: envelope.counter,
            hlc: envelope.hlc,
            epoch: key.epoch,
            sealed,
            signature: signature.0.to_vec(),
            signer: self.device.public().0.to_vec(),
            ..pb::Envelope::default()
        })
    }

    /// The operation a relayed message carries, with the relay's sequence number. Refuses a
    /// message whose signature or seal does not check out, or whose inner fields differ from its
    /// clear ones.
    pub fn open(&self, message: pb::Envelope) -> Result<pb::Envelope> {
        let malformed = || Error::Sync("the server sent an operation that does not open".into());
        let id = message.counter.to_string();
        let clock = message.hlc.to_be_bytes();
        let header = Header {
            graph: &self.graph,
            id: &id,
            device: &message.device,
            clock: &clock,
        };
        let signer = DevicePublic(message.signer.as_slice().try_into().map_err(|_| malformed())?);
        let signature = Signature::from_slice(&message.signature).map_err(|_| malformed())?;
        signer.verify(&envelope::signing_message(&header, &message.sealed), &signature).map_err(|_| malformed())?;
        let plain = envelope::open(&self.keys, Kind::Operation, &header, &message.sealed).map_err(|_| malformed())?;
        let mut inner = pb::Envelope::decode(plain.as_slice()).map_err(|_| malformed())?;
        if inner.device != message.device || inner.counter != message.counter || inner.hlc != message.hlc {
            return Err(malformed());
        }
        inner.seq = message.seq;
        Ok(inner)
    }

    /// Where the file with content hash `hash` is stored, and its sealed bytes, under the current key.
    pub fn seal_file(&self, hash: &str, data: &[u8]) -> Result<(String, Vec<u8>)> {
        let (locator, key) = self.file_key(hash)?;
        Ok((locator, blob::seal(&key, data).map_err(crypto)?))
    }

    /// Where the file with content hash `hash` is stored, and what seals it, under the current key.
    pub fn file_key(&self, hash: &str) -> Result<(String, BlobKey)> {
        let digest = hash_bytes(hash)?;
        let key = self.current();
        Ok((blob::locator(key, &digest), BlobKey::new(key, &digest).map_err(crypto)?))
    }

    /// The places the file with content hash `hash` may be stored, newest key first, with the epoch
    /// each belongs to.
    pub fn file_locators(&self, hash: &str) -> Result<Vec<(u32, String)>> {
        let digest = hash_bytes(hash)?;
        Ok(self.keys.iter().rev().map(|key| (key.epoch, blob::locator(key, &digest))).collect())
    }

    /// Opens a file sealed under `epoch` whose content hash is `hash`.
    pub fn open_file(&self, epoch: u32, hash: &str, sealed: &[u8]) -> Result<Vec<u8>> {
        blob::open(&self.file_key_of(epoch, hash)?, sealed).map_err(crypto)
    }

    /// What opens a file sealed under `epoch` whose content hash is `hash`.
    pub fn file_key_of(&self, epoch: u32, hash: &str) -> Result<BlobKey> {
        let key = self.keys.iter().find(|key| key.epoch == epoch).ok_or_else(|| Error::Sync("no key for this file".into()))?;
        BlobKey::new(key, &hash_bytes(hash)?).map_err(crypto)
    }

    /// The epoch this device writes under.
    pub fn epoch(&self) -> u32 {
        self.epoch
    }

    /// Every key held, oldest first.
    pub fn keys(&self) -> &[GraphKey] {
        &self.keys
    }

    /// Every key held, as a replica's database stores them.
    pub fn stored_keys(&self) -> Vec<(u32, Vec<u8>)> {
        keys_to_store(&self.keys)
    }
}

impl fmt::Debug for Sealer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Sealer").field("graph", &self.graph).field("epoch", &self.epoch()).finish_non_exhaustive()
    }
}

/* === Public Functions === */

/// The graph keys a replica keeps, as stored in its database.
pub fn keys_from_store(stored: Vec<(u32, Vec<u8>)>) -> Vec<GraphKey> {
    stored.into_iter().filter_map(|(epoch, key)| Some(GraphKey { epoch, key: Key::from_slice(&key).ok()? })).collect()
}

/// The graph keys as a replica's database stores them.
pub fn keys_to_store(keys: &[GraphKey]) -> Vec<(u32, Vec<u8>)> {
    keys.iter().map(|key| (key.epoch, key.key.as_bytes().to_vec())).collect()
}

/* === Private Functions === */

pub(super) fn account_client(server: &ServerAddress) -> Result<Accounts> {
    let (transport, origin) = server_transport(server).map_err(|error| Error::Invalid(error.to_string()))?;
    Ok(AccountServiceClient::with_origin(transport, origin).max_decoding_message_size(MAX_MESSAGE).max_encoding_message_size(MAX_MESSAGE))
}

pub(super) fn graph_key_context(graph: &str) -> Vec<u8> {
    [GRAPH_KEY_CONTEXT, graph.as_bytes()].concat()
}

fn hash_bytes(hash: &str) -> Result<Vec<u8>> {
    if hash.len() != 64 {
        return Err(Error::Invalid("not a content hash".into()));
    }
    (0..64)
        .step_by(2)
        .map(|at| u8::from_str_radix(&hash[at..at + 2], 16).map_err(|_| Error::Invalid("not a content hash".into())))
        .collect()
}

pub(super) fn crypto(error: kastalia_crypto::Error) -> Error {
    Error::Sync(format!("encryption: {error}"))
}

pub(super) fn status(status: tonic::Status) -> Error {
    match status.code() {
        tonic::Code::Unauthenticated => Error::SignIn,
        tonic::Code::PermissionDenied | tonic::Code::NotFound => Error::Denied(status.message().to_owned()),
        _ => Error::Sync(failure(&status)),
    }
}

/// Why a call failed, for people. A failure that never reached the server says so, with its cause.
fn failure(status: &tonic::Status) -> String {
    let Some(mut cause) = std::error::Error::source(status) else {
        return if status.message().is_empty() { "the server gave no reason".to_owned() } else { status.message().to_owned() };
    };
    while let Some(deeper) = cause.source() {
        cause = deeper;
    }
    format!("cannot reach the server: {cause}")
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope() -> Envelope {
        Envelope {
            device: NodeId::generate(),
            counter: 7,
            hlc: 42,
            at: 1,
            actor: "peer:Ana".into(),
            cause: "edit".into(),
            edit: "insert_block".into(),
            batch: 7,
            op: kastalia_protocol::model::v1::Op::default(),
            server_seq: None,
        }
    }

    #[test]
    fn a_sealed_operation_opens_only_unchanged_and_with_the_key() {
        let graph = NodeId::generate();
        let device = DeviceKey::generate().unwrap();
        let first = GraphKey::generate(1).unwrap();
        let sealer = Sealer::new(graph, vec![first.clone()], 1, &device).unwrap();
        let original = envelope();
        let mut message = sealer.seal(&original).unwrap();
        assert!(message.op.is_none() && message.actor.is_empty(), "nothing but routing fields travels in clear");
        message.seq = 9;
        let opened = sealer.open(message.clone()).unwrap();
        assert_eq!((opened.actor.as_str(), opened.edit.as_str(), opened.seq), ("peer:Ana", "insert_block", 9));

        // A Later Epoch Still Opens the Old One; Tampering, Another Graph or a Missing Key Do Not.
        let later = Sealer::new(graph, vec![first.clone(), first.rotate().unwrap()], 2, &device).unwrap();
        assert!(later.open(message.clone()).is_ok());
        assert_eq!(later.seal(&original).unwrap().epoch, 2);
        let mut moved = message.clone();
        moved.counter = 8;
        assert!(sealer.open(moved).is_err());
        let mut flipped = message.clone();
        *flipped.sealed.last_mut().unwrap() ^= 1;
        assert!(sealer.open(flipped).is_err());
        assert!(Sealer::new(NodeId::generate(), vec![first], 1, &device).unwrap().open(message.clone()).is_err());
        let stranger = Sealer::new(graph, vec![GraphKey::generate(1).unwrap()], 1, &device).unwrap();
        assert!(stranger.open(message).is_err());
    }

    #[test]
    fn a_file_is_found_and_opened_by_its_hash() {
        let graph = NodeId::generate();
        let device = DeviceKey::generate().unwrap();
        let first = GraphKey::generate(1).unwrap();
        let data = b"a picture".to_vec();
        let hash = kastalia_blobs::hash(&data);
        let old = Sealer::new(graph, vec![first.clone()], 1, &device).unwrap();
        let (locator, sealed) = old.seal_file(&hash, &data).unwrap();
        assert_eq!(old.seal_file(&hash, &data).unwrap(), (locator.clone(), sealed.clone()), "one file seals the same way");
        let new = Sealer::new(graph, vec![first.clone(), first.rotate().unwrap()], 2, &device).unwrap();
        let places = new.file_locators(&hash).unwrap();
        assert_eq!(places.len(), 2);
        assert_eq!(places[1], (1, locator));
        assert_eq!(new.open_file(1, &hash, &sealed).unwrap(), data);
        assert!(new.open_file(2, &hash, &sealed).is_err());
    }

    #[test]
    fn a_server_whose_key_is_older_still_gets_what_its_members_can_open() {
        let graph = NodeId::generate();
        let device = DeviceKey::generate().unwrap();
        let (one, other) = (GraphKey::generate(5).unwrap(), GraphKey::generate(9).unwrap());
        let bridge = Sealer::new(graph, vec![one.clone(), other.clone()], 5, &device).unwrap();
        let message = bridge.seal(&envelope()).unwrap();
        assert_eq!(message.epoch, 5);
        assert!(Sealer::new(graph, vec![one], 5, &device).unwrap().open(message).is_ok());
        assert!(Sealer::new(graph, vec![other], 5, &device).is_err());
    }

    #[test]
    fn only_members_see_where_someone_is() {
        let graph = NodeId::generate();
        let device = DeviceKey::generate().unwrap();
        let sealer = Sealer::new(graph, vec![GraphKey::generate(1).unwrap()], 1, &device).unwrap();
        let page = NodeId::generate();
        let sealed = sealer.seal_place((Some(page), None)).unwrap();
        assert_eq!(sealer.open_place(&sealed), Some((page.to_string(), String::new())));
        let stranger = Sealer::new(graph, vec![GraphKey::generate(1).unwrap()], 1, &device).unwrap();
        assert_eq!(stranger.open_place(&sealed), None);
    }
}
