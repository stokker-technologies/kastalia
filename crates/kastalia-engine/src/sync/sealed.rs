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
// associated data and signed by the device, and each attached file sealed under a key derived from
// the graph key and the file's hash, stored under a locator only members can compute.
//
// [`Identity`] is what a device holds for an account: the account key, which opens graph keys, and
// the device's signing key. [`fetch_keys`] finds a graph's keys for a session, the replica's own and
// those the server keeps sealed to the account, and [`share_keys`] seals them to the members.

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

// Third Party Imports
use kastalia_crypto::envelope::{self, Header, Kind};
use kastalia_crypto::{AccountKey, DeviceKey, DevicePublic, GraphKey, Key, Signature, blob, seal};
use kastalia_protocol::Message as _;
use kastalia_protocol::server::v1::{self as server_pb, account_service_client::AccountServiceClient};
use kastalia_protocol::sync::v1 as pb;
use kastalia_transport::MAX_MESSAGE;
use kastalia_transport::web::{ServerAddress, server_transport};

// Local Imports
use crate::error::{Error, Result};
use crate::sync::convert::envelope_to_pb;
use kastalia_domain::NodeId;
use kastalia_storage::Envelope;

/* === Constants === */

/// The response header a host sets when it relays sealed operations only.
pub const ENCRYPTION_HEADER: &str = "kastalia-encryption";

/// The value of [`ENCRYPTION_HEADER`] for a host that stores only sealed operations.
pub const SEALED: &str = "sealed";

/// What a device is told that lacks the key its account already has.
pub const LOCKED: &str = "This device does not have the account's encryption key yet. Unlock it in Settings > Security, or approve it from a device that has the key.";

/// The context the account key is sealed to a waiting device under when another device approves it.
const SIGN_IN_CONTEXT: &[u8] = b"kastalia sign-in v1";

/// The context a graph key is sealed to an account under, beside the graph id.
const GRAPH_KEY_CONTEXT: &[u8] = b"kastalia graph key v1 ";

/// How often a removal starts over because the graph's members or keys changed under it.
const REMOVE_ATTEMPTS: usize = 5;

/* === Type Aliases === */

/// A client for a server's account service.
pub type Accounts = AccountServiceClient<kastalia_transport::web::Transport>;

/* === Structs === */

/// What a device holds for one account: the account key and the device's own signing key.
pub struct Identity {
    pub account: AccountKey,
    pub device: DeviceKey,
}

/// Seals and opens one graph's operations and files with every key epoch the replica holds.
pub struct Sealer {
    graph: String,

    /// Every epoch held, by epoch; the newest seals.
    keys: Vec<GraphKey>,
    device: DeviceKey,
}

/* === Implementations === */

impl Identity {
    /// A new account key and device key.
    pub fn generate() -> Result<Self> {
        Ok(Self {
            account: AccountKey::generate().map_err(crypto)?,
            device: DeviceKey::generate().map_err(crypto)?,
        })
    }

    /// The account seed then the device seed, 64 bytes, for a keychain.
    pub fn to_bytes(&self) -> Vec<u8> {
        [self.account.seed().as_bytes().as_slice(), self.device.seed().as_bytes()].concat()
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != 64 {
            return Err(Error::Invalid("an identity is 64 bytes".into()));
        }
        Ok(Self {
            account: AccountKey::from_seed(Key::from_slice(&bytes[..32]).map_err(crypto)?),
            device: DeviceKey::from_seed(Key::from_slice(&bytes[32..]).map_err(crypto)?),
        })
    }

    /// The identity as text, for a keychain.
    pub fn to_text(&self) -> String {
        self.to_bytes().iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// The identity [`Self::to_text`] wrote.
    pub fn from_text(text: &str) -> Result<Self> {
        let malformed = || Error::Invalid("not an identity".into());
        let digits = text.as_bytes().chunks(2).map(|pair| std::str::from_utf8(pair).ok().filter(|pair| pair.len() == 2));
        let bytes: Option<Vec<u8>> = digits.map(|pair| u8::from_str_radix(pair?, 16).ok()).collect();
        Self::from_bytes(&bytes.ok_or_else(malformed)?)
    }

    /// The same account with a new device key, for a device that received the account key.
    pub fn with_new_device(account: AccountKey) -> Result<Self> {
        Ok(Self {
            account,
            device: DeviceKey::generate().map_err(crypto)?,
        })
    }
}

/// A one-time key pair a device asks to be approved with: the secret it keeps and the public half
/// it sends.
pub use kastalia_crypto::seal::request_key as sign_in_request;

/// The account key of `identity` sealed to a waiting device's one-time `request_key`, for
/// approving its sign-in.
pub fn seal_for_sign_in(identity: &Identity, request_key: &[u8]) -> Result<Vec<u8>> {
    let recipient: [u8; 32] = request_key.try_into().map_err(|_| Error::Invalid("the waiting device sent no key".into()))?;
    seal::seal_to(&recipient, identity.account.seed().as_bytes(), SIGN_IN_CONTEXT).map_err(crypto)
}

/// The identity a device approved elsewhere holds: the account key it received, opened with its
/// one-time `request_secret`, and a device key of its own.
pub fn open_sign_in(request_secret: &[u8; 32], sealed: &[u8]) -> Result<Identity> {
    let seed = seal::open(request_secret, sealed, SIGN_IN_CONTEXT).map_err(crypto)?;
    Identity::with_new_device(AccountKey::from_seed(Key::from_slice(&seed).map_err(crypto)?))
}

impl fmt::Debug for Identity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Identity").field("account", &self.account.public()).finish_non_exhaustive()
    }
}

impl Sealer {
    /// A sealer for `graph` with `keys`, which must not be empty, signing as `device`.
    pub fn new(graph: NodeId, keys: Vec<GraphKey>, device: &DeviceKey) -> Result<Self> {
        if keys.is_empty() {
            return Err(Error::Invalid("a sealer needs a graph key".into()));
        }
        let mut keys = keys;
        keys.sort_by_key(|key| key.epoch);
        keys.dedup_by_key(|key| key.epoch);
        Ok(Self {
            graph: graph.to_string(),
            keys,
            device: device.clone(),
        })
    }

    fn current(&self) -> &GraphKey {
        self.keys.last().expect("a sealer holds a key")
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

    /// Where the file with content hash `hash` is stored, and its sealed bytes, under the newest key.
    pub fn seal_file(&self, hash: &str, data: &[u8]) -> Result<(String, Vec<u8>)> {
        let digest = hash_bytes(hash)?;
        let key = self.current();
        let sealed = blob::seal(&blob::BlobKey::new(key, &digest).map_err(crypto)?, data).map_err(crypto)?;
        Ok((blob::locator(key, &digest), sealed))
    }

    /// The places the file with content hash `hash` may be stored, newest key first, with the epoch
    /// each belongs to.
    pub fn file_locators(&self, hash: &str) -> Result<Vec<(u32, String)>> {
        let digest = hash_bytes(hash)?;
        Ok(self.keys.iter().rev().map(|key| (key.epoch, blob::locator(key, &digest))).collect())
    }

    /// Opens a file sealed under `epoch` whose content hash is `hash`.
    pub fn open_file(&self, epoch: u32, hash: &str, sealed: &[u8]) -> Result<Vec<u8>> {
        let digest = hash_bytes(hash)?;
        let key = self.keys.iter().find(|key| key.epoch == epoch).ok_or_else(|| Error::Sync("no key for this file".into()))?;
        blob::open(&blob::BlobKey::new(key, &digest).map_err(crypto)?, sealed).map_err(crypto)
    }

    /// The newest key epoch.
    pub fn epoch(&self) -> u32 {
        self.current().epoch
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

/// This device's keys for its account on `server`: `held`, when they are the account's. Only the
/// account's first device makes a key, and `keep` stores it before the server learns of it, since
/// nothing else opens what it seals. Once the server knows a key this device lacks, the device has
/// to be unlocked or approved instead.
pub async fn account_identity(
    server: &ServerAddress, held: Option<Arc<Identity>>, keep: impl FnOnce(&Identity) -> Result<()>,
) -> Result<Arc<Identity>> {
    let identity = match held {
        Some(identity) => identity,
        None if recovery_status(server).await?.registered() => return Err(locked()),
        None => {
            let first = Identity::generate()?;
            keep(&first)?;
            Arc::new(first)
        }
    };
    register(server, &identity).await?;
    Ok(identity)
}

/// Makes sure `server` knows `identity`'s account and the calling device: records the account's
/// public keys if it has none and enrolls the device's signing key. Refuses an account whose
/// server-side keys differ, which means this device holds another account key.
pub async fn register(server: &ServerAddress, identity: &Identity) -> Result<()> {
    let mut accounts = account_client(server)?;
    let keys = public_keys(identity);
    let stored = accounts.get_account_keys(server_pb::GetAccountKeysRequest {}).await.map_err(status)?.into_inner();
    match stored.public_keys {
        Some(stored) if stored != keys => return Err(locked()),
        Some(_) => {}
        None => {
            let request = server_pb::SetAccountKeysRequest {
                public_keys: Some(keys),
                wrapped: Vec::new(),
            };
            accounts.set_account_keys(request).await.map_err(|refused| match refused.code() {
                // Another Device Was First, Just Now.
                tonic::Code::FailedPrecondition => locked(),
                _ => status(refused),
            })?;
        }
    }
    let device = accounts.who_am_i(server_pb::WhoAmIRequest {}).await.map_err(status)?.into_inner().device;
    let signing = identity.device.public();
    let enrollment = identity.account.sign(&kastalia_crypto::enrollment(&device, &signing));
    let request = server_pb::EnrollDeviceRequest {
        signing_key: signing.0.to_vec(),
        enrollment: enrollment.0.to_vec(),
    };
    accounts.enroll_device(request).await.map_err(status)?;
    Ok(())
}

/// The keys of `graph` the account `identity` holds on `server`, merged with the replica's own
/// `held` keys; every epoch, newest last. A copy that does not open is skipped.
pub async fn fetch_keys(server: &ServerAddress, identity: &Identity, graph: NodeId, held: Vec<GraphKey>) -> Result<Vec<GraphKey>> {
    account_keys(&mut account_client(server)?, identity, graph, held).await
}

async fn account_keys(accounts: &mut Accounts, identity: &Identity, graph: NodeId, held: Vec<GraphKey>) -> Result<Vec<GraphKey>> {
    let id = graph.to_string();
    let context = graph_key_context(&id);
    let mut keys: BTreeMap<u32, GraphKey> = held.into_iter().map(|key| (key.epoch, key)).collect();
    let stored = accounts.get_graph_keys(server_pb::GetGraphKeysRequest { graph: id }).await.map_err(status)?.into_inner().keys;
    for copy in stored {
        if let Ok(key) = identity.account.open(&copy.wrapped, &context).and_then(|bytes| GraphKey::from_bytes(&bytes))
            && key.epoch == copy.epoch
        {
            keys.entry(key.epoch).or_insert(key);
        }
    }
    Ok(keys.into_values().collect())
}

/// Seals every key in `keys` to each member of `graph` on `server` who has public keys. The server
/// keeps the first copy of each, so sending one it has is harmless.
pub async fn share_keys(server: &ServerAddress, graph: NodeId, keys: &[GraphKey]) -> Result<()> {
    let mut accounts = account_client(server)?;
    let id = graph.to_string();
    let members = accounts.get_member_keys(server_pb::GetMemberKeysRequest { graph: id.clone() }).await.map_err(status)?.into_inner();
    let copies = seal_to_members(&id, &members.members, keys)?;
    if !copies.is_empty() {
        accounts.put_graph_keys(server_pb::PutGraphKeysRequest { graph: id, keys: copies }).await.map_err(status)?;
    }
    Ok(())
}

/// The recovery method names the server keeps wrapped account keys under.
pub const RECOVERY_PASSWORD: &str = "password";
pub const RECOVERY_KIT: &str = "recovery_kit";
pub const RECOVERY_PASSKEY: &str = "passkey";

/// A way back into an account when every device is lost.
pub enum Recovery {
    /// A recovery password, through Argon2id with these costs.
    Password(String, kastalia_crypto::unlock::Params),

    /// A Recovery Kit's 24 words.
    Kit(String),
}

impl Recovery {
    /// The method the server keeps this one's wrapped copy under.
    pub fn method(&self) -> &'static str {
        match self {
            Self::Password(..) => RECOVERY_PASSWORD,
            Self::Kit(_) => RECOVERY_KIT,
        }
    }
}

/// The 24 words of a new Recovery Kit, to show once and print.
pub fn new_recovery_kit() -> Result<String> {
    Ok(kastalia_crypto::unlock::recovery_words(&Key::random().map_err(crypto)?))
}

/// The recovery methods `server` keeps a wrapped copy of the account key for.
pub async fn recovery_methods(server: &ServerAddress) -> Result<Vec<String>> {
    Ok(recovery_status(server).await?.methods)
}

/// What a server knows of an account's encryption: the public half of its key, once it has one,
/// and which recovery methods hold a copy of the key.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RecoveryStatus {
    public_keys: Option<server_pb::AccountPublicKeys>,
    pub methods: Vec<String>,
}

impl RecoveryStatus {
    /// Whether some device of the account made its key already; until then any device may.
    pub fn registered(&self) -> bool {
        self.public_keys.is_some()
    }

    /// Whether the account has a key that is not the one `held` here, so this device has to be
    /// unlocked or approved.
    pub fn locks_out(&self, held: Option<&Identity>) -> bool {
        self.public_keys.as_ref().is_some_and(|keys| held.is_none_or(|held| public_keys(held) != *keys))
    }
}

pub async fn recovery_status(server: &ServerAddress) -> Result<RecoveryStatus> {
    let stored = account_client(server)?.get_account_keys(server_pb::GetAccountKeysRequest {}).await.map_err(status)?.into_inner();
    Ok(RecoveryStatus {
        public_keys: stored.public_keys,
        methods: stored.wrapped.into_iter().map(|wrapped| wrapped.method).collect(),
    })
}

/// Adds or replaces the copy of `identity`'s account key that `recovery` opens. A new Recovery Kit
/// replaces the old one, which stops working.
pub async fn add_recovery(server: &ServerAddress, identity: &Identity, recovery: Recovery) -> Result<()> {
    let seed = Key::from_bytes(*identity.account.seed().as_bytes());
    let method = recovery.method();
    // Argon2id Takes About Half a Second on Purpose, So It Runs off the Async Workers.
    let wrapped = tokio::task::spawn_blocking(move || {
        let account = AccountKey::from_seed(seed);
        match recovery {
            Recovery::Password(password, params) => kastalia_crypto::unlock::wrap_with_password(&account, &password, params),
            Recovery::Kit(words) => kastalia_crypto::unlock::wrap_with_secret(&account, &kastalia_crypto::unlock::recovery_secret(&words)?),
        }
    })
    .await
    .map_err(|error| Error::Sync(error.to_string()))?
    .map_err(crypto)?;
    let request = server_pb::SetAccountKeysRequest {
        public_keys: Some(public_keys(identity)),
        wrapped: vec![server_pb::WrappedAccountKey { method: method.to_owned(), wrapped }],
    };
    account_client(server)?.set_account_keys(request).await.map_err(status)?;
    Ok(())
}

/// Removes the copy a recovery method opens. The last method cannot be removed, so the account
/// always has a way back in.
pub async fn remove_recovery(server: &ServerAddress, method: &str) -> Result<()> {
    let methods = recovery_methods(server).await?;
    if !methods.iter().any(|held| held == method) {
        return Ok(());
    }
    if methods.len() == 1 {
        return Err(Error::Denied("Add another recovery method before removing the last one.".into()));
    }
    let request = server_pb::DeleteAccountKeyRequest { method: method.to_owned() };
    account_client(server)?.delete_account_key(request).await.map_err(status)?;
    Ok(())
}

/// Opens the account key with `recovery` on a device that has none, such as after losing every
/// other device, and gives this device its own new signing key. Fails when the server's public
/// keys do not match what opened, so a server cannot hand over a key of its own making.
pub async fn recover(server: &ServerAddress, recovery: Recovery) -> Result<Identity> {
    let stored = account_client(server)?.get_account_keys(server_pb::GetAccountKeysRequest {}).await.map_err(status)?.into_inner();
    let method = recovery.method();
    let wrapped = stored
        .wrapped
        .into_iter()
        .find(|wrapped| wrapped.method == method)
        .ok_or_else(|| Error::Denied("This account has no such recovery method.".into()))?
        .wrapped;
    let account = tokio::task::spawn_blocking(move || match recovery {
        Recovery::Password(password, _) => kastalia_crypto::unlock::unwrap_with_password(&wrapped, &password),
        Recovery::Kit(words) => kastalia_crypto::unlock::unwrap_with_secret(&wrapped, &kastalia_crypto::unlock::recovery_secret(&words)?),
    })
    .await
    .map_err(|error| Error::Sync(error.to_string()))?
    .map_err(|error| match error {
        kastalia_crypto::Error::Open => Error::Denied("That does not unlock this account.".into()),
        kastalia_crypto::Error::Format(_) => Error::Denied("Those recovery words are not valid; check each word.".into()),
        other => crypto(other),
    })?;
    let public = account.public();
    let matches = stored.public_keys.is_some_and(|keys| keys.exchange == public.exchange && keys.signing == public.signing);
    if !matches {
        return Err(Error::Denied("The server's keys for this account do not match what was recovered.".into()));
    }
    Identity::with_new_device(account)
}

/// Seals `keys` to this device's own account, `account`, on `server`, so the account's other
/// devices can open `graph` too. Any member may do this for itself, viewers included.
pub async fn keep_keys(server: &ServerAddress, account: &str, identity: &Identity, graph: NodeId, keys: &[GraphKey]) -> Result<()> {
    let id = graph.to_string();
    let context = graph_key_context(&id);
    let exchange = identity.account.public().exchange;
    let copies = keys
        .iter()
        .map(|key| {
            Ok(server_pb::WrappedGraphKey {
                account: account.to_owned(),
                epoch: key.epoch,
                wrapped: seal::seal_to(&exchange, &key.to_bytes(), &context).map_err(crypto)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    if !copies.is_empty() {
        account_client(server)?.put_graph_keys(server_pb::PutGraphKeysRequest { graph: id, keys: copies }).await.map_err(status)?;
    }
    Ok(())
}

/// Seals the keys a share link carries under `secret`, which goes after `#` in the link and never
/// to a server: the server keeps the sealed bytes with the code and hands them to whoever redeems
/// it.
pub fn link_keys(graph: NodeId, keys: &[GraphKey]) -> Result<(Key, Vec<u8>)> {
    let secret = Key::random().map_err(crypto)?;
    let sealed = kastalia_crypto::share::seal_keys(&secret, &graph.to_string(), keys).map_err(crypto)?;
    Ok((secret, sealed))
}

/// The keys a share link carried, from the sealed bytes the server returned on redeeming its code.
pub fn open_link_keys(secret: &Key, graph: NodeId, sealed: &[u8]) -> Result<Vec<GraphKey>> {
    kastalia_crypto::share::open_keys(secret, &graph.to_string(), sealed).map_err(crypto)
}

/// What removing someone did besides taking their access.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Removed {
    /// Whether what is written from now on is sealed with a key they never get. Not so for a graph
    /// without keys, or when this device cannot open the graph.
    pub rekeyed: bool,

    /// How many share links ended because they had joined with them.
    pub links_ended: u32,
}

/// Stops sharing `graph` with `account` and moves it to a new key in the same call, so there is no
/// moment when they are gone but the old key still seals new writes. Members who remain pick the
/// new key up on their next check. Without `identity` the graph keeps its key.
pub async fn remove_member(accounts: &mut Accounts, identity: Option<&Identity>, graph: NodeId, account: &str) -> Result<Removed> {
    for _ in 0..REMOVE_ATTEMPTS {
        let keys = match identity {
            Some(identity) => next_key(accounts, identity, graph, account).await?.unwrap_or_default(),
            None => Vec::new(),
        };
        let request = server_pb::RemoveMemberRequest {
            graph: graph.to_string(),
            account: account.to_owned(),
            keys: keys.clone(),
        };
        let removed = match accounts.remove_member(request).await {
            Ok(removed) => removed.into_inner(),
            Err(changed) if changed.code() == tonic::Code::Aborted => continue,
            Err(refused) => return Err(status(refused)),
        };
        if !keys.is_empty() && !removed.rekeyed {
            // A Server From Before Both Were One Call Took the Member off and Ignored the Key.
            accounts
                .put_graph_keys(server_pb::PutGraphKeysRequest {
                    graph: graph.to_string(),
                    keys: keys.clone(),
                })
                .await
                .map_err(status)?;
        }
        return Ok(Removed {
            rekeyed: !keys.is_empty(),
            links_ended: removed.links_ended,
        });
    }
    Err(changing())
}

/// Stops sharing every graph the caller owns with `account`, each moved to a new key as
/// [`remove_member`] does, all in one call.
pub async fn remove_person(accounts: &mut Accounts, identity: Option<&Identity>, account: &str) -> Result<Removed> {
    for _ in 0..REMOVE_ATTEMPTS {
        let mut rekeys = Vec::new();
        if let Some(identity) = identity {
            for graph in crate::sync::all_graphs(accounts).await.map_err(status)?.into_iter().filter(|graph| graph.role == "owner") {
                let Some(id) = NodeId::parse(&graph.id) else { continue };
                let request = server_pb::ListMembersRequest { graph: graph.id.clone() };
                let members = accounts.list_members(request).await.map_err(status)?.into_inner().members;
                if members.iter().any(|member| member.account == account)
                    && let Some(keys) = next_key(accounts, identity, id, account).await?
                {
                    rekeys.push(server_pb::GraphRekey { graph: graph.id, keys });
                }
            }
        }
        let request = server_pb::RemovePersonRequest {
            account: account.to_owned(),
            rekeys: rekeys.clone(),
        };
        let removed = match accounts.remove_person(request).await {
            Ok(removed) => removed.into_inner(),
            Err(changed) if changed.code() == tonic::Code::Aborted => continue,
            Err(refused) => return Err(status(refused)),
        };
        let rekeyed = !rekeys.is_empty();
        if !removed.rekeyed {
            for server_pb::GraphRekey { graph, keys } in rekeys {
                accounts.put_graph_keys(server_pb::PutGraphKeysRequest { graph, keys }).await.map_err(status)?;
            }
        }
        return Ok(Removed {
            rekeyed,
            links_ended: removed.links_ended,
        });
    }
    Err(changing())
}

/// A graph's first key. Its epoch is random, below 2^31 so rotations count up from it: copies
/// of one graph started apart, on servers that never met, then get keys a device that bridges them
/// can hold side by side.
pub fn first_key() -> Result<GraphKey> {
    let random = Key::random().map_err(crypto)?;
    let bytes: [u8; 4] = random.as_bytes()[..4].try_into().expect("four bytes");
    GraphKey::generate((u32::from_be_bytes(bytes) >> 1).max(1)).map_err(crypto)
}

/// The graph keys a replica keeps, as stored in its database.
pub fn keys_from_store(stored: Vec<(u32, Vec<u8>)>) -> Vec<GraphKey> {
    stored.into_iter().filter_map(|(epoch, key)| Some(GraphKey { epoch, key: Key::from_slice(&key).ok()? })).collect()
}

/// The graph keys as a replica's database stores them.
pub fn keys_to_store(keys: &[GraphKey]) -> Vec<(u32, Vec<u8>)> {
    keys.iter().map(|key| (key.epoch, key.key.as_bytes().to_vec())).collect()
}

/* === Private Functions === */

/// A key for `graph` once `leaving` is gone, sealed to every other member with public keys; `None`
/// when the account holds no key for it. The epoch is above every one on the server, plus a random
/// step, so two devices that make one at once do not pick the same.
async fn next_key(
    accounts: &mut Accounts, identity: &Identity, graph: NodeId, leaving: &str,
) -> Result<Option<Vec<server_pb::WrappedGraphKey>>> {
    let held = account_keys(accounts, identity, graph, Vec::new()).await?;
    let Some(newest) = held.last() else { return Ok(None) };
    let id = graph.to_string();
    let mut members = accounts.get_member_keys(server_pb::GetMemberKeysRequest { graph: id.clone() }).await.map_err(status)?.into_inner();
    members.members.retain(|member| member.account != leaving);
    let random = Key::random().map_err(crypto)?;
    let step = 1 + u32::from(u16::from_be_bytes([random.as_bytes()[0], random.as_bytes()[1]]) & 0x3ff);
    let epoch = newest.epoch.max(members.epoch).checked_add(step);
    let next = GraphKey::generate(epoch.ok_or_else(|| Error::Sync("the graph has run out of key epochs".into()))?).map_err(crypto)?;
    seal_to_members(&id, &members.members, std::slice::from_ref(&next)).map(Some)
}

/// `keys` of `graph`, each sealed to every one of `members` with public keys.
fn seal_to_members(graph: &str, members: &[server_pb::MemberKeys], keys: &[GraphKey]) -> Result<Vec<server_pb::WrappedGraphKey>> {
    let context = graph_key_context(graph);
    let mut copies = Vec::new();
    for member in members {
        let Some(public) = &member.public_keys else { continue };
        let Ok(exchange) = <[u8; 32]>::try_from(public.exchange.as_slice()) else { continue };
        for key in keys {
            copies.push(server_pb::WrappedGraphKey {
                account: member.account.clone(),
                epoch: key.epoch,
                wrapped: seal::seal_to(&exchange, &key.to_bytes(), &context).map_err(crypto)?,
            });
        }
    }
    Ok(copies)
}

fn changing() -> Error {
    Error::Sync("The graph's members or keys keep changing. Try again.".into())
}

pub(super) fn account_client(server: &ServerAddress) -> Result<Accounts> {
    let (transport, origin) = server_transport(server).map_err(|error| Error::Invalid(error.to_string()))?;
    Ok(AccountServiceClient::with_origin(transport, origin).max_decoding_message_size(MAX_MESSAGE).max_encoding_message_size(MAX_MESSAGE))
}

fn public_keys(identity: &Identity) -> server_pb::AccountPublicKeys {
    let public = identity.account.public();
    server_pb::AccountPublicKeys {
        exchange: public.exchange.to_vec(),
        signing: public.signing.to_vec(),
    }
}

fn locked() -> Error {
    Error::Denied(LOCKED.into())
}

fn graph_key_context(graph: &str) -> Vec<u8> {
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

fn crypto(error: kastalia_crypto::Error) -> Error {
    Error::Sync(format!("encryption: {error}"))
}

pub(super) fn status(status: tonic::Status) -> Error {
    match status.code() {
        tonic::Code::Unauthenticated => Error::SignIn,
        tonic::Code::PermissionDenied | tonic::Code::NotFound => Error::Denied(status.message().to_owned()),
        _ => Error::Sync(status.message().to_owned()),
    }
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
        let sealer = Sealer::new(graph, vec![first.clone()], &device).unwrap();
        let original = envelope();
        let mut message = sealer.seal(&original).unwrap();
        assert!(message.op.is_none() && message.actor.is_empty(), "nothing but routing fields travels in clear");
        message.seq = 9;
        let opened = sealer.open(message.clone()).unwrap();
        assert_eq!((opened.actor.as_str(), opened.edit.as_str(), opened.seq), ("peer:Ana", "insert_block", 9));

        // A Later Epoch Still Opens the Old One; Tampering, Another Graph or a Missing Key Do Not.
        let later = Sealer::new(graph, vec![first.clone(), first.rotate().unwrap()], &device).unwrap();
        assert!(later.open(message.clone()).is_ok());
        assert_eq!(later.seal(&original).unwrap().epoch, 2);
        let mut moved = message.clone();
        moved.counter = 8;
        assert!(sealer.open(moved).is_err());
        let mut flipped = message.clone();
        *flipped.sealed.last_mut().unwrap() ^= 1;
        assert!(sealer.open(flipped).is_err());
        assert!(Sealer::new(NodeId::generate(), vec![first], &device).unwrap().open(message.clone()).is_err());
        let stranger = Sealer::new(graph, vec![GraphKey::generate(1).unwrap()], &device).unwrap();
        assert!(stranger.open(message).is_err());
    }

    #[test]
    fn a_file_is_found_and_opened_by_its_hash() {
        let graph = NodeId::generate();
        let device = DeviceKey::generate().unwrap();
        let first = GraphKey::generate(1).unwrap();
        let data = b"a picture".to_vec();
        let hash = kastalia_blobs::hash(&data);
        let old = Sealer::new(graph, vec![first.clone()], &device).unwrap();
        let (locator, sealed) = old.seal_file(&hash, &data).unwrap();
        assert_eq!(old.seal_file(&hash, &data).unwrap(), (locator.clone(), sealed.clone()), "one file seals the same way");
        let new = Sealer::new(graph, vec![first.clone(), first.rotate().unwrap()], &device).unwrap();
        let places = new.file_locators(&hash).unwrap();
        assert_eq!(places.len(), 2);
        assert_eq!(places[1], (1, locator));
        assert_eq!(new.open_file(1, &hash, &sealed).unwrap(), data);
        assert!(new.open_file(2, &hash, &sealed).is_err());
    }

    #[test]
    fn an_identity_round_trips_through_its_bytes() {
        let identity = Identity::generate().unwrap();
        let back = Identity::from_bytes(&identity.to_bytes()).unwrap();
        assert_eq!(back.account.public(), identity.account.public());
        assert_eq!(back.device.public(), identity.device.public());
    }
}
