/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Who may open a graph on a server. The owner's device writes the member list and signs it; every
//! member's device checks it before it trusts a key, so the server can neither add someone nor keep
//! someone who was removed.
//!
//! [`read`] checks what the server says about a graph. [`publish`], [`change`] and [`settle`] are
//! the owner's: they write the next list, move the graph to a new key when someone loses access, and
//! take in whoever joined through a link. [`Invitation`] is a share link as a newcomer opens it.

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::fmt;

// Third Party Imports
use kastalia_crypto::envelope::{self, Header, Kind as EnvelopeKind};
use kastalia_crypto::identity::{Followed, Identity as Keys, KeyChange};
use kastalia_crypto::link::{self, LinkSecret};
use kastalia_crypto::members::{self, Kind, ListedKey, Member, MemberList};
use kastalia_crypto::seal::ExchangePublic;
use kastalia_crypto::{AccountKey, AccountPublic, Fingerprint, GraphKey, HybridSignature, Key};
use kastalia_protocol::Message as _;
use kastalia_protocol::server::v2 as pb;
use kastalia_transport::web::ServerAddress;

// Local Imports
use super::Role;
use super::account::{Identity, Profile};
use super::sealed::{Accounts, account_client, crypto, graph_key_context, status};
use crate::error::{Error, Result};

/* === Constants === */

/// The start of every share link, before the server's address.
const LINK: &str = "kastalia://connect/";

/// How many days a machine's token works unless its owner says otherwise, and at most.
pub const MACHINE_DAYS: u32 = 90;
pub const MOST_MACHINE_DAYS: u32 = 365;

/// How often a change starts over because the graph's members or keys changed under it.
const ATTEMPTS: usize = 5;

/// The label ids a graph's name and its members' names are sealed under.
const NAME: &str = "name";
const MEMBER: &str = "member ";

/* === Type Aliases === */

/// What this device remembers of graphs, by graph id.
pub type Pins = HashMap<String, Pin>;

/* === Structs === */

/// What this device trusts about a graph: its owner's keys and the newest member list it has seen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    pub owner: String,
    pub keys: Keys,
    pub version: u64,
}

/// A graph on a server, as this device checked it.
pub struct Shared {
    pub graph: String,
    pub name: String,
    pub role: Role,

    /// The member list the owner signed.
    pub list: MemberList,

    /// The graph's keys, oldest first, all of them named by the list.
    pub keys: Vec<GraphKey>,

    /// What to remember.
    pub pin: Pin,

    /// Everyone who may open it, the owner first.
    pub people: Vec<Person>,

    /// The open share links, for the owner.
    pub links: Vec<OpenLink>,

    /// The caller's account id.
    me: String,

    /// The members' public keys and the links', for the owner.
    holders: HashMap<String, pb::Holder>,
    link_keys: HashMap<String, pb::Link>,

    /// Whether the list still carries the signature of the account key before the current one.
    outdated: bool,
}

/// Someone who may open a graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub account: String,
    pub name: String,
    pub role: Role,

    /// Whether this is the caller.
    pub you: bool,

    /// Whether it is a machine, such as a CI job.
    pub machine: bool,

    /// When their access ends, in Unix milliseconds.
    pub expires_at: Option<i64>,

    /// When a machine last called the server, for the graph's owner; `None` when it never did.
    pub last_used_at: Option<i64>,

    /// Whether they operate the server, and whether its settings say so.
    pub operator: bool,
    pub operator_locked: bool,

    /// The number to compare with them, when their keys were replaced without their Recovery
    /// Phrase. Until the owner confirms it they get no new key.
    pub unconfirmed: Option<String>,
}

/// An open share link, as its owner lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenLink {
    pub id: String,
    pub role: Role,
    pub created_at: i64,
    pub expires_at: i64,
    pub uses_left: Option<u32>,
}

/// A graph as a server lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerGraph {
    pub id: String,
    pub name: String,
    pub role: Role,
    pub owner: String,
    pub created_at: i64,

    /// Its member list's version; 0 before the owner signed the first one.
    pub version: u64,

    /// The bytes it takes up on the server.
    pub size: u64,
}

/// What the owner changes about who may open a graph. The default changes nothing by itself.
#[derive(Clone, Debug, Default)]
pub struct Change {
    pub name: Option<String>,

    /// Accounts that lose access. The graph gets a new key, and the links they joined with end.
    pub remove: Vec<String>,
    pub roles: Vec<(String, Role)>,
    pub new_link: Option<NewLink>,
    pub new_machine: Option<NewMachine>,
    pub end_links: Vec<String>,

    /// Accounts whose new keys the owner compared with them.
    pub confirm: Vec<String>,

    /// Moves the graph to a new key even when nobody loses access.
    pub rekey: bool,
}

/// A share link to make.
#[derive(Clone, Debug)]
pub struct NewLink {
    pub secret: LinkSecret,
    pub role: Role,
    pub expires_at: i64,

    /// How many people may join with it; `None` for any number.
    pub uses: Option<u32>,
}

/// A machine to let in, such as a CI job. `secret` is its token.
#[derive(Clone, Debug)]
pub struct NewMachine {
    pub secret: LinkSecret,
    pub name: String,
    pub role: Role,
    pub expires_at: i64,
}

/// A share link, or a machine's token: a server's address and the secret that opens one graph there. The secret goes after
/// the `#`, which no app or browser sends to a server.
#[derive(Clone, Debug)]
pub struct ShareLink {
    pub url: String,
    pub secret: LinkSecret,
}

/// What a share link opens, checked against the link itself.
pub struct Invitation {
    secret: LinkSecret,
    pub graph: String,
    pub name: String,
    pub role: Role,

    /// What the owner calls themselves.
    pub from: String,
    keys: Vec<GraphKey>,
    pin: Pin,
}

/* === Enums === */

/// What came of sending member lists.
enum Sent {
    Done,

    /// They no longer fit what the server has.
    Stale,

    /// The server takes none from this account for now, and why.
    Held(String),
}

/* === Implementations === */

impl Pin {
    pub fn to_bytes(&self) -> Vec<u8> {
        pb::Pin {
            owner: self.owner.clone(),
            keys: self.keys.to_bytes(),
            version: self.version,
        }
        .encode_to_vec()
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let pin = pb::Pin::decode(bytes).ok()?;
        Some(Self {
            keys: Keys::from_slice(&pin.keys).ok()?,
            owner: pin.owner,
            version: pin.version,
        })
    }

    /// The pin as only `account` opens it.
    fn seal(&self, account: &AccountKey, graph: &str) -> Result<Vec<u8>> {
        account.seal_own(&self.to_bytes(), &pin_context(graph)).map_err(crypto)
    }

    fn open(identity: &Identity, graph: &str, sealed: &[u8]) -> Option<Self> {
        Self::from_bytes(&identity.account.open_own(sealed, &pin_context(graph)).ok()?)
    }
}

impl Shared {
    /// What to call each account on the graph.
    pub fn names(&self) -> HashMap<String, String> {
        self.people.iter().map(|person| (person.account.clone(), person.name.clone())).collect()
    }

    /// The next member list with `change` applied and everyone taken in who joined, or `None` when
    /// nothing would change. `owner_name` is what the owner is called.
    fn next(&self, identity: &Identity, owner_name: &str, change: &Change) -> Result<Option<Next>> {
        let graph = &self.graph;
        let mut rekey = change.rekey || self.outdated || !change.remove.is_empty();
        let mut changed = rekey;
        let mut ended = change.end_links.clone();
        let (mut waiting, mut members) = (None, Vec::new());
        for member in &self.list.members {
            // One the Server Has No More Left, or Their Time Ended.
            let Some(holder) = self.holders.get(&member.account).filter(|_| !change.remove.contains(&member.account)) else {
                if let Some(link) = self.holders.get(&member.account).map(|holder| holder.link.clone()) {
                    ended.push(link);
                }
                changed = true;
                rekey = true;
                continue;
            };
            let mut member = member.clone();
            match follow(&member.keys, holder)? {
                Followed::Trusted(keys) => {
                    rekey |= keys.account != member.keys.account;
                    member.keys = keys;
                }
                Followed::Check(keys) if change.confirm.contains(&member.account) => {
                    rekey = true;
                    member.keys = keys.confirmed();
                }
                Followed::Check(_) => waiting = Some(member.account.clone()),
            }
            if let Some(joined) = self.joined(holder) {
                member.role = member.role.max(joined.role);
            }
            if let Some((_, role)) = change.roles.iter().find(|(account, _)| *account == member.account) {
                member.role = list_role(*role)?;
            }
            changed |= holder.join.is_some() || Some(&member) != self.list.member(&member.account);
            members.push(member);
        }
        let (mut newcomers, mut removed) = (Vec::new(), Vec::new());
        for holder in self.holders.values().filter(|holder| self.list.member(&holder.account).is_none()) {
            changed = true;
            match self.joined(holder).filter(|_| !change.remove.contains(&holder.account)) {
                Some(mut member) => {
                    if let Some((_, role)) = change.roles.iter().find(|(account, _)| *account == member.account) {
                        member.role = list_role(*role)?;
                    }
                    newcomers.push(member.account.clone());
                    members.push(member);
                }
                // They Read the Link's Keys, so the Graph Moves On.
                None => {
                    rekey = true;
                    ended.push(holder.link.clone());
                    removed.push(holder.account.clone());
                }
            }
        }
        if let Some(account) = waiting.filter(|_| rekey) {
            return Err(Error::Unconfirmed(self.name_of(&account)));
        }

        let mut links = Vec::new();
        for link in &self.list.links {
            match self.link_keys.get(&link.id).filter(|_| !ended.contains(&link.id)) {
                Some(open) => links.push(members::Link { uses: open.uses_left, ..link.clone() }),
                None => changed = true,
            }
        }
        let mut keys = self.keys.clone();
        if rekey {
            keys.push(next_key(&keys)?);
        }
        let newest = keys.last().ok_or_else(no_key)?.clone();
        let mut copies = Vec::new();
        let mut send = |holder: &str, public: &AccountPublic, keys: &[GraphKey]| -> Result<()> {
            for key in keys {
                copies.push(sealed_to(holder, &public.exchange, graph, key)?);
            }
            Ok(())
        };
        if rekey {
            let new = std::slice::from_ref(&newest);
            send(&identity.id, &identity.account.public(), new)?;
            for link in &links {
                send(&link.id, &link_public(&self.link_keys[&link.id], link)?, new)?;
            }
            for member in members.iter().filter(|member| !newcomers.contains(&member.account)) {
                send(&member.account, &public_of(&self.holders[&member.account], &member.keys)?, new)?;
            }
        }
        for member in members.iter().filter(|member| newcomers.contains(&member.account)) {
            send(&member.account, &public_of(&self.holders[&member.account], &member.keys)?, &keys)?;
        }
        let mut machines = Vec::new();
        if let Some(new) = &change.new_machine {
            let (account, key) = (new.secret.account(), new.secret.key());
            let public = key.public();
            send(&account, &public, &keys)?;
            let pin = Pin {
                owner: identity.id.clone(),
                keys: identity.keys.clone(),
                version: self.list.version + 1,
            };
            machines.push(pb::NewMachine {
                account: account.clone(),
                public_key: public.to_bytes(),
                sealed_pin: pin.seal(&key, graph)?,
            });
            members.push(Member {
                kind: Kind::Machine,
                role: list_role(new.role)?,
                keys: Keys::new(&public, None),
                name: seal_label(&newest, graph, &member_label(&account), &new.name)?,
                expires_at: Some(u64::try_from(new.expires_at).unwrap_or(0)),
                account,
            });
            changed = true;
        }
        let mut new_links = Vec::new();
        if let Some(new) = &change.new_link {
            let public = new.secret.key().public();
            send(&new.secret.id(), &public, &keys)?;
            links.push(members::Link {
                id: new.secret.id(),
                key: public.fingerprint(),
                role: list_role(new.role)?,
                expires_at: u64::try_from(new.expires_at).unwrap_or(0),
                uses: new.uses,
            });
            new_links.push(pb::Link {
                id: new.secret.id(),
                public_key: public.to_bytes(),
                ..pb::Link::default()
            });
            changed = true;
        }
        let named = self.people.first().is_some_and(|owner| owner.name == owner_name);
        let sealed_name = match &change.name {
            Some(name) => seal_label(&newest, graph, NAME, name)?,
            None => Vec::new(),
        };
        if !changed && !rekey && named && sealed_name.is_empty() {
            return Ok(None);
        }
        let list = MemberList {
            graph: graph.clone(),
            version: self.list.version + 1,
            owner: identity.id.clone(),
            owner_keys: identity.keys.clone(),
            owner_name: seal_label(&newest, graph, &member_label(&identity.id), owner_name)?,
            keys: keys.iter().map(ListedKey::from).collect(),
            members,
            links,
        };
        Ok(Some(Next {
            links_ended: self.list.links.iter().filter(|link| ended.contains(&link.id)).count(),
            update: pb::GraphUpdate {
                graph: graph.clone(),
                signed_list: list.sign(&identity.account).map_err(crypto)?,
                sealed_name,
                keys: copies,
                links: new_links,
                machines,
                removed,
            },
        }))
    }

    /// The entry of someone who joined through a link this list names, once that link vouches for
    /// them.
    fn joined(&self, holder: &pb::Holder) -> Option<Member> {
        let join = holder.join.as_ref()?;
        let link = self.list.link(&join.link)?;
        let public = AccountPublic::from_slice(&join.link_key).ok().filter(|public| public.fingerprint() == link.key)?;
        let keys = current_keys(holder)?;
        let signature = HybridSignature::from_slice(&join.signature).ok()?;
        link::verify_join(&public, &self.graph, &holder.account, &keys, &signature).ok()?;
        Some(Member {
            account: holder.account.clone(),
            kind: Kind::Person,
            role: link.role,
            keys,
            name: join.sealed_name.clone(),
            expires_at: None,
        })
    }

    fn name_of(&self, account: &str) -> String {
        self.people.iter().find(|person| person.account == account).map_or_else(|| "Someone".into(), |person| person.name.clone())
    }
}

impl fmt::Debug for Shared {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Shared").field("graph", &self.graph).field("version", &self.list.version).finish_non_exhaustive()
    }
}

/// The next list of a graph, ready to send.
struct Next {
    update: pb::GraphUpdate,
    links_ended: usize,
}

impl ShareLink {
    /// The link `text` is, or `None` when it is something else.
    pub fn parse(text: &str) -> Option<Self> {
        let (url, secret) = text.trim().strip_prefix(LINK)?.split_once('#')?;
        Some(Self {
            url: url.trim_end_matches('/').to_owned(),
            secret: LinkSecret::decode(secret).ok()?,
        })
    }
}

impl fmt::Display for ShareLink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{LINK}{}#{}", self.url, self.secret.encode())
    }
}

impl Invitation {
    /// Reads what the link with `secret` opens on `server`, without using it. Fails when the graph's
    /// owner did not sign it.
    pub async fn read(server: &ServerAddress, secret: LinkSecret) -> Result<Self> {
        let request = pb::CheckCodeRequest { code: secret.code() };
        let answer = account_client(server)?.check_code(request).await.map_err(status)?.into_inner();
        let refused = || Error::Denied("The server's answer does not match this share link.".into());
        let invitation = answer.invitation.ok_or_else(refused)?;
        let graph = invitation.graph.ok_or_else(refused)?;
        let list = MemberList::open(&invitation.signed_list, &graph.id, &secret.owner).map_err(|_| refused())?;
        let link = list.link(&secret.id()).filter(|link| link.key == secret.key().public().fingerprint()).ok_or_else(refused)?;
        let keys = open_keys(&secret.key(), &graph.id, &invitation.keys, &list);
        let newest = keys.last().filter(|key| key.epoch == list.epoch()).ok_or_else(refused)?;
        debug_assert!(list.names(newest));
        Ok(Self {
            name: open_label(&keys, &graph.id, NAME, &graph.sealed_name).unwrap_or_else(unnamed),
            role: role_of(link.role),
            from: open_label(&keys, &graph.id, &member_label(&list.owner), &list.owner_name).unwrap_or_else(|| "Someone".into()),
            pin: Pin {
                owner: list.owner.clone(),
                keys: list.owner_keys.clone(),
                version: list.version,
            },
            graph: graph.id,
            secret,
            keys,
        })
    }

    pub(super) fn code(&self) -> String {
        self.secret.code()
    }

    /// The link's word that the account of `identity`, a person called `name`, joined with it.
    pub(super) fn join(&self, identity: &Identity, name: &str) -> Result<pb::Join> {
        let keys = Keys {
            phrase: identity.keys.current_phrase(),
            unconfirmed: None,
            ..identity.keys.clone()
        };
        let newest = self.keys.last().ok_or_else(no_key)?;
        Ok(pb::Join {
            graph: self.graph.clone(),
            link: self.secret.id(),
            signature: link::join(&self.secret.key(), &self.graph, &identity.id, &keys).map_err(crypto)?.as_bytes().to_vec(),
            sealed_name: seal_label(newest, &self.graph, &member_label(&identity.id), name)?,
            ..pb::Join::default()
        })
    }

    /// Keeps the graph's keys and owner for the devices of the account, which `server`'s token is of.
    pub(super) async fn keep(&self, server: &ServerAddress, identity: &Identity) -> Result<()> {
        keep(&mut account_client(server)?, identity, &self.graph, &self.keys, &self.pin).await
    }

    /// Joins the graph with an account this device is signed in to, whose person is called `name`.
    pub async fn accept(&self, server: &ServerAddress, identity: &Identity, name: &str) -> Result<()> {
        let request = pb::JoinGraphRequest {
            code: self.code(),
            join: Some(self.join(identity, name)?),
        };
        account_client(server)?.join_graph(request).await.map_err(status)?;
        self.keep(server, identity).await
    }
}

/* === Public Functions === */

/// Reads `graph` from `server` and checks its member list. `pin` is what this device remembers of
/// it, if it does; the account's other devices leave theirs on the server, sealed. `held` are the
/// graph keys the device has already.
pub async fn read(server: &ServerAddress, identity: &Identity, graph: &str, pin: Option<&Pin>, held: &[GraphKey]) -> Result<Shared> {
    read_with(&mut account_client(server)?, identity, graph, pin, held).await
}

async fn read_with(accounts: &mut Accounts, identity: &Identity, graph: &str, pin: Option<&Pin>, held: &[GraphKey]) -> Result<Shared> {
    let request = pb::GetGraphRequest { graph: graph.to_owned() };
    let answer = accounts.get_graph(request).await.map_err(status)?.into_inner();
    let previous = match answer.graph.as_ref().is_some_and(|found| found.owner == identity.id)
        && MemberList::open(&answer.signed_list, graph, &identity.keys.account).is_err()
    {
        true => {
            let account = accounts.who_am_i(pb::WhoAmIRequest {}).await.map_err(status)?.into_inner().account;
            account.and_then(|account| identity.profile(&account).previous)
        }
        false => None,
    };
    let shared = check(identity, graph, answer, previous, pin, held)?;
    if shared.role != Role::Owner && pin != Some(&shared.pin) {
        keep(accounts, identity, graph, &[], &shared.pin).await?;
    }
    Ok(shared)
}

/// Every graph the account of `identity` is on, following the server's pages.
pub async fn graphs_on(server: &ServerAddress, identity: &Identity) -> Result<Vec<ServerGraph>> {
    let graphs = all_graphs(&mut account_client(server)?).await.map_err(status)?;
    Ok(graphs
        .into_iter()
        .map(|graph| {
            let keys = opened(&identity.account, &graph.id, &graph.keys);
            ServerGraph {
                name: open_label(&keys, &graph.id, NAME, &graph.sealed_name).unwrap_or_else(unnamed),
                role: super::convert::server_role(graph.role()).unwrap_or(Role::Viewer),
                owner: graph.owner,
                created_at: graph.created_at,
                version: graph.version,
                size: graph.size,
                id: graph.id,
            }
        })
        .collect())
}

/// Puts the graph `graph` called `name` on `server`, where the account of `identity`, a person called
/// `owner_name`, owns it. Returns its key, which the caller stores with the graph.
pub async fn publish(server: &ServerAddress, identity: &Identity, graph: &str, name: &str, owner_name: &str) -> Result<GraphKey> {
    let key = first_key()?;
    let list = MemberList {
        graph: graph.to_owned(),
        version: 1,
        owner: identity.id.clone(),
        owner_keys: identity.keys.clone(),
        owner_name: seal_label(&key, graph, &member_label(&identity.id), owner_name)?,
        keys: vec![ListedKey::from(&key)],
        members: Vec::new(),
        links: Vec::new(),
    };
    let update = pb::GraphUpdate {
        graph: graph.to_owned(),
        signed_list: list.sign(&identity.account).map_err(crypto)?,
        sealed_name: seal_label(&key, graph, NAME, name)?,
        keys: vec![sealed_to(&identity.id, &identity.account.public().exchange, graph, &key)?],
        ..pb::GraphUpdate::default()
    };
    account_client(server)?.create_graph(pb::CreateGraphRequest { graph: Some(update) }).await.map_err(status)?;
    Ok(key)
}

/// Applies `change` to the graph `graph`, which the account of `identity` owns, and returns how
/// many share links ended because someone who was removed had joined with them. `pins` are what this
/// device remembers of its graphs, so the server cannot answer with an older member list.
pub async fn change(server: &ServerAddress, identity: &Identity, graph: &str, pins: &Pins, change: &Change) -> Result<usize> {
    change_all(server, identity, pins, &[(graph.to_owned(), change.clone())]).await
}

/// Applies changes to several graphs in one step.
pub async fn change_all(server: &ServerAddress, identity: &Identity, pins: &Pins, changes: &[(String, Change)]) -> Result<usize> {
    let mut accounts = account_client(server)?;
    let profile = profile(&mut accounts, identity).await?;
    for _ in 0..ATTEMPTS {
        let (mut graphs, mut links_ended) = (Vec::new(), 0);
        for (graph, change) in changes {
            let shared = read_with(&mut accounts, identity, graph, pins.get(graph), &[]).await?;
            if let Some(next) = shared.next(identity, &profile.name, change)? {
                graphs.push(next.update);
                links_ended += next.links_ended;
            }
        }
        if graphs.is_empty() {
            return Ok(links_ended);
        }
        match send(&mut accounts, graphs).await? {
            Sent::Done => return Ok(links_ended),
            Sent::Stale => {}
            Sent::Held(reason) => return Err(Error::Invalid(reason)),
        }
    }
    Err(Error::Sync("The graph's members or keys keep changing. Try again.".into()))
}

/// Removes `account` from every graph the account of `identity` owns, in one step. Returns how many
/// share links ended with that.
pub async fn remove_person(server: &ServerAddress, identity: &Identity, pins: &Pins, account: &str) -> Result<usize> {
    let mut accounts = account_client(server)?;
    let mut changes = Vec::new();
    for graph in all_graphs(&mut accounts).await.map_err(status)?.into_iter().filter(|graph| graph.owner == identity.id) {
        let shared = read_with(&mut accounts, identity, &graph.id, pins.get(&graph.id), &[]).await?;
        if shared.people.iter().any(|person| person.account == account) {
            let change = Change {
                remove: vec![account.to_owned()],
                ..Change::default()
            };
            changes.push((graph.id, change));
        }
    }
    change_all(server, identity, pins, &changes).await
}

/// Reads a graph the account of `identity` owns and brings its list up to date: takes in whoever
/// joined through a link, follows members to their new keys, and signs the list again after the
/// owner's own keys changed. Another device of the owner may do the same at once; the first wins.
pub async fn settle(server: &ServerAddress, identity: &Identity, graph: &str, pin: Option<&Pin>, held: &[GraphKey]) -> Result<Shared> {
    let mut accounts = account_client(server)?;
    let profile = profile(&mut accounts, identity).await?;
    for _ in 0..ATTEMPTS {
        let shared = read_with(&mut accounts, identity, graph, pin, held).await?;
        let next = match shared.next(identity, &profile.name, &Change::default()) {
            Ok(next) => next,
            // The Owner Has to Compare Numbers First; Until Then the List Stays as It Is.
            Err(Error::Unconfirmed(_)) => None,
            Err(error) => return Err(error),
        };
        let Some(next) = next else { return Ok(shared) };
        if let Sent::Held(_) = send(&mut accounts, vec![next.update]).await? {
            return Ok(shared);
        }
    }
    Err(Error::Sync("The graph's members keep changing. Trying again.".into()))
}

/// Settles every graph the account of `identity` owns, such as after its keys changed. One that fails
/// does not hold up the others; the first failure is returned at the end.
pub async fn settle_all(server: &ServerAddress, identity: &Identity, pins: &Pins) -> Result<()> {
    let graphs = all_graphs(&mut account_client(server)?).await.map_err(status)?;
    let mut outcome = Ok(());
    for graph in graphs.into_iter().filter(|graph| graph.owner == identity.id) {
        if let Err(error) = settle(server, identity, &graph.id, pins.get(&graph.id), &[]).await {
            outcome = outcome.and(Err(error));
        }
    }
    outcome
}

/// Trusts the keys the owner of `graph` has now, which the caller compared with them after they
/// changed without the owner's Recovery Phrase.
pub async fn trust_owner(server: &ServerAddress, identity: &Identity, graph: &str, pin: Option<&Pin>) -> Result<Pin> {
    let mut accounts = account_client(server)?;
    let answer = accounts.get_graph(pb::GetGraphRequest { graph: graph.to_owned() }).await.map_err(status)?.into_inner();
    let (pin, owner) = pinned(identity, graph, &answer, pin)?;
    let keys = match follow(&pin.keys, &owner)? {
        Followed::Trusted(keys) => keys,
        Followed::Check(keys) => keys.confirmed(),
    };
    let pin = Pin { keys, ..pin };
    keep(&mut accounts, identity, graph, &[], &pin).await?;
    Ok(pin)
}

/// The number to compare with the owner of `graph`, when their keys changed without their Recovery
/// Phrase.
pub async fn owner_number(server: &ServerAddress, identity: &Identity, graph: &str, pin: Option<&Pin>) -> Result<Option<String>> {
    let mut accounts = account_client(server)?;
    let answer = accounts.get_graph(pb::GetGraphRequest { graph: graph.to_owned() }).await.map_err(status)?.into_inner();
    if answer.graph.as_ref().is_some_and(|graph| graph.owner == identity.id) {
        return Ok(None);
    }
    let (pin, owner) = pinned(identity, graph, &answer, pin)?;
    Ok(match follow(&pin.keys, &owner)? {
        Followed::Trusted(_) => None,
        Followed::Check(keys) => Some(keys.account.to_string()),
    })
}

/// Deletes a graph the caller owns on `server`. Devices keep their copies.
pub async fn delete_graph(server: &ServerAddress, graph: &str) -> Result<()> {
    account_client(server)?.delete_graph(pb::DeleteGraphRequest { id: graph.to_owned() }).await.map_err(status)?;
    Ok(())
}

/// Every graph the caller is on, as the server sends them.
pub async fn all_graphs(client: &mut Accounts) -> std::result::Result<Vec<pb::Graph>, tonic::Status> {
    let (mut graphs, mut page_token) = (Vec::new(), String::new());
    loop {
        let page = client.list_graphs(pb::ListGraphsRequest { page_size: 0, page_token }).await?.into_inner();
        graphs.extend(page.graphs);
        if page.next_page_token.is_empty() {
            return Ok(graphs);
        }
        page_token = page.next_page_token;
    }
}

/// `key` sealed to `holder`, an account or a share link, whose public key is `exchange`.
pub fn sealed_to(holder: &str, exchange: &ExchangePublic, graph: &str, key: &GraphKey) -> Result<pb::GraphKey> {
    Ok(pb::GraphKey {
        graph: graph.to_owned(),
        holder: holder.to_owned(),
        epoch: key.epoch,
        sealed_key: exchange.seal(&key.to_bytes(), &graph_key_context(graph)).map_err(crypto)?,
    })
}

/* === Private Functions === */

/// `pins` sealed again from the account key `old` to `next`. Of several about one graph the newest
/// counts; ones that `old` does not open are left out.
pub(super) fn reseal_pins(old: &AccountKey, next: &AccountKey, pins: &[pb::SealedPin]) -> Result<Vec<pb::SealedPin>> {
    let mut opened = Pins::new();
    for sealed in pins {
        let pin = old.open_own(&sealed.sealed, &pin_context(&sealed.graph)).ok().and_then(|bytes| Pin::from_bytes(&bytes));
        let Some(pin) = pin else { continue };
        if opened.get(&sealed.graph).is_none_or(|known| (known.version, known.keys.number) < (pin.version, pin.keys.number)) {
            opened.insert(sealed.graph.clone(), pin);
        }
    }
    let seal = |(graph, pin): (String, Pin)| {
        let sealed = next.seal_own(&pin.to_bytes(), &pin_context(&graph)).map_err(crypto)?;
        Ok(pb::SealedPin { graph, sealed })
    };
    opened.into_iter().map(seal).collect()
}

/// Checks what the server says about `graph` against what this device knows.
fn check(
    identity: &Identity, graph: &str, answer: pb::GetGraphResponse, previous: Option<Fingerprint>, pin: Option<&Pin>, held: &[GraphKey],
) -> Result<Shared> {
    let found = answer.graph.clone().unwrap_or_default();
    let unsigned = || Error::Denied("The server sent a member list that the graph's owner did not sign.".into());
    let role = super::convert::server_role(found.role()).ok_or_else(|| Error::Denied("The server granted no role.".into()))?;
    let mut outdated = false;
    let (list, pin) = if found.owner == identity.id {
        let list = MemberList::open(&answer.signed_list, graph, &identity.keys.account).or_else(|_| {
            outdated = true;
            MemberList::open(&answer.signed_list, graph, &previous.ok_or(kastalia_crypto::Error::Signature)?)
        });
        let list = list.map_err(|_| unsigned())?;
        // An Older List Could Name Someone Who Was Removed, Who Would Then Get the Next Key.
        if pin.is_some_and(|pin| pin.owner == identity.id && list.version < pin.version) {
            return Err(older());
        }
        let pin = Pin {
            owner: identity.id.clone(),
            keys: identity.keys.clone(),
            version: list.version,
        };
        (list, pin)
    } else {
        let (pin, owner) = pinned(identity, graph, &answer, pin)?;
        let (trusted, refused) = match follow(&pin.keys, &owner)? {
            Followed::Trusted(keys) => (Some(keys), unsigned()),
            Followed::Check(_) => (None, Error::Unconfirmed("the graph's owner".into())),
        };
        let signed = trusted.and_then(|keys| Some((MemberList::open(&answer.signed_list, graph, &keys.account).ok()?, keys)));
        match signed {
            Some((list, keys)) if list.version >= pin.version => {
                let version = list.version;
                (list, Pin { keys, version, ..pin })
            }
            Some(_) => return Err(older()),
            // Until the Owner's Device Signs Again With Its New Key, the List This Device Knows Stands.
            None => match MemberList::open(&answer.signed_list, graph, &pin.keys.account) {
                Ok(list) if list.version == pin.version => (list, pin),
                _ => return Err(refused),
            },
        }
    };
    if list.owner != found.owner {
        return Err(unsigned());
    }
    let mut keys = open_keys(&identity.account, graph, &found.keys, &list);
    keys.extend(held.iter().filter(|key| list.names(key)).cloned());
    keys.sort_by_key(|key| key.epoch);
    keys.dedup_by_key(|key| key.epoch);
    if keys.last().is_none_or(|key| key.epoch != list.epoch()) {
        return Err(no_key());
    }
    let holders: HashMap<_, _> = answer.members.into_iter().map(|holder| (holder.account.clone(), holder)).collect();
    let link_keys: HashMap<_, _> = answer.links.into_iter().map(|link| (link.id.clone(), link)).collect();
    let mut shared = Shared {
        graph: graph.to_owned(),
        name: open_label(&keys, graph, NAME, &found.sealed_name).unwrap_or_else(unnamed),
        role,
        people: Vec::new(),
        links: list
            .links
            .iter()
            .filter_map(|link| {
                let open = link_keys.get(&link.id)?;
                Some(OpenLink {
                    id: link.id.clone(),
                    role: role_of(link.role),
                    created_at: open.created_at,
                    expires_at: time(link.expires_at),
                    uses_left: open.uses_left,
                })
            })
            .collect(),
        list,
        keys,
        pin,
        me: identity.id.clone(),
        holders,
        link_keys,
        outdated,
    };
    shared.people = shared.everyone(answer.owner.as_ref());
    Ok(shared)
}

impl Shared {
    fn everyone(&self, owner: Option<&pb::Holder>) -> Vec<Person> {
        let person = |account: &str, name: &[u8], role: Role, holder: Option<&pb::Holder>| Person {
            account: account.to_owned(),
            name: open_label(&self.keys, &self.graph, &member_label(account), name).unwrap_or_else(|| "Someone".into()),
            role,
            you: account == self.me,
            machine: false,
            expires_at: None,
            last_used_at: holder.map(|holder| holder.last_used_at).filter(|at| *at > 0),
            operator: holder.is_some_and(|holder| holder.operator),
            operator_locked: holder.is_some_and(|holder| holder.operator_locked),
            unconfirmed: None,
        };
        let mut people = vec![person(&self.list.owner, &self.list.owner_name, Role::Owner, owner)];
        for member in &self.list.members {
            let holder = self.holders.get(&member.account);
            let unconfirmed = match holder.map(|holder| follow(&member.keys, holder)) {
                Some(Ok(Followed::Check(keys))) => Some(keys.account.to_string()),
                _ => None,
            };
            people.push(Person {
                machine: member.kind == Kind::Machine,
                expires_at: member.expires_at.map(time),
                unconfirmed,
                ..person(&member.account, &member.name, role_of(member.role), holder)
            });
        }
        for holder in self.holders.values().filter(|holder| self.list.member(&holder.account).is_none()) {
            if let Some(member) = self.joined(holder) {
                people.push(person(&member.account, &member.name, role_of(member.role), Some(holder)));
            }
        }
        people
    }
}

/// What this account trusts about the owner of `graph`: the newer of what this device remembers and
/// what the account's devices left on the server. Also returns the owner's keys as the server has them.
fn pinned(identity: &Identity, graph: &str, answer: &pb::GetGraphResponse, pin: Option<&Pin>) -> Result<(Pin, pb::Holder)> {
    let found = answer.graph.as_ref().ok_or_else(|| Error::Denied("The server sent no graph.".into()))?;
    let left = Pin::open(identity, graph, &found.sealed_pin);
    let pin = [pin.cloned(), left].into_iter().flatten().max_by_key(|pin| (pin.version, pin.keys.number));
    let pin = pin.ok_or_else(|| Error::Denied("This device does not know the graph's owner. Open the share link again.".into()))?;
    let owner = answer.owner.clone().filter(|owner| owner.account == pin.owner && found.owner == pin.owner);
    let owner = owner.ok_or_else(|| Error::Denied("The server names another owner than this graph has.".into()))?;
    Ok((pin, owner))
}

/// Where the changes of a holder's keys lead from the ones trusted, checking that the server hands
/// out the public keys they end at.
fn follow(trusted: &Keys, holder: &pb::Holder) -> Result<Followed> {
    let swapped = || Error::Denied("The server sent keys that are not the account's.".into());
    let followed = trusted.follow(&holder.account, &holder.changes).map_err(|_| swapped())?;
    let (Followed::Trusted(keys) | Followed::Check(keys)) = &followed;
    public_of(holder, keys)?;
    Ok(followed)
}

/// The public keys of `holder`, when they are the ones `keys` names.
fn public_of(holder: &pb::Holder, keys: &Keys) -> Result<AccountPublic> {
    let public = holder.keys.as_ref().and_then(|keys| AccountPublic::from_slice(&keys.account).ok());
    public
        .filter(|public| public.fingerprint() == keys.account)
        .ok_or_else(|| Error::Denied("The server sent keys that are not the account's.".into()))
}

fn link_public(open: &pb::Link, link: &members::Link) -> Result<AccountPublic> {
    AccountPublic::from_slice(&open.public_key)
        .ok()
        .filter(|public| public.fingerprint() == link.key)
        .ok_or_else(|| Error::Denied("The server sent a key that is not the share link's.".into()))
}

/// The keys a holder has now, as the link they joined with signed them.
fn current_keys(holder: &pb::Holder) -> Option<Keys> {
    let keys = holder.keys.as_ref()?;
    let number = match holder.changes.last() {
        Some(last) => KeyChange::verify(last).ok()?.0.number,
        None => 0,
    };
    let phrase = match keys.phrase.is_empty() {
        true => None,
        false => Some(kastalia_crypto::HybridPublic::from_slice(&keys.phrase).ok()?.fingerprint()),
    };
    Some(Keys {
        number,
        account: AccountPublic::from_slice(&keys.account).ok()?.fingerprint(),
        phrase,
        unconfirmed: None,
    })
}

/// Sends changes of member lists.
async fn send(accounts: &mut Accounts, graphs: Vec<pb::GraphUpdate>) -> Result<Sent> {
    match accounts.update_graphs(pb::UpdateGraphsRequest { graphs }).await {
        Ok(_) => Ok(Sent::Done),
        Err(changed) if changed.code() == tonic::Code::Aborted => Ok(Sent::Stale),
        Err(held) if held.code() == tonic::Code::FailedPrecondition => Ok(Sent::Held(held.message().to_owned())),
        Err(refused) => Err(status(refused)),
    }
}

/// Leaves the account's copies of `keys` and its `pin` on the server for its other devices.
async fn keep(accounts: &mut Accounts, identity: &Identity, graph: &str, keys: &[GraphKey], pin: &Pin) -> Result<()> {
    let exchange = identity.account.public().exchange;
    let request = pb::PutGraphKeysRequest {
        graph: graph.to_owned(),
        keys: keys.iter().map(|key| sealed_to(&identity.id, &exchange, graph, key)).collect::<Result<_>>()?,
        sealed_pin: pin.seal(&identity.account, graph)?,
    };
    accounts.put_graph_keys(request).await.map_err(status)?;
    Ok(())
}

async fn profile(accounts: &mut Accounts, identity: &Identity) -> Result<Profile> {
    let account = accounts.who_am_i(pb::WhoAmIRequest {}).await.map_err(status)?.into_inner().account;
    Ok(account.map(|account| identity.profile(&account)).unwrap_or_default())
}

/// The copies `account` opens, whether or not a member list names them.
fn opened(account: &AccountKey, graph: &str, copies: &[pb::GraphKey]) -> Vec<GraphKey> {
    let context = graph_key_context(graph);
    let open = |copy: &pb::GraphKey| GraphKey::from_bytes(&account.open(&copy.sealed_key, &context).ok()?).ok();
    copies.iter().filter_map(open).collect()
}

/// The copies `account` opens that `list` names, oldest first. Anyone can seal a key to an account,
/// so one the owner did not name could be the server's own.
fn open_keys(account: &AccountKey, graph: &str, copies: &[pb::GraphKey], list: &MemberList) -> Vec<GraphKey> {
    let mut keys = opened(account, graph, copies);
    keys.retain(|key| list.names(key));
    keys.sort_by_key(|key| key.epoch);
    keys
}

/// A graph's first key on a server. Its epoch is random, below 2^31 so later ones count up from it:
/// a graph on several servers has a key on each, which a device then holds side by side.
fn first_key() -> Result<GraphKey> {
    let random = Key::random().map_err(crypto)?;
    let bytes: [u8; 4] = random.as_bytes()[..4].try_into().expect("four bytes");
    GraphKey::generate((u32::from_be_bytes(bytes) >> 1).max(1)).map_err(crypto)
}

/// The key after `keys`. Its epoch goes up by a random step, so two devices that make one at once do
/// not pick the same.
fn next_key(keys: &[GraphKey]) -> Result<GraphKey> {
    let random = Key::random().map_err(crypto)?;
    let step = 1 + u32::from(u16::from_be_bytes([random.as_bytes()[0], random.as_bytes()[1]]) & 0x3ff);
    let epoch = keys.last().ok_or_else(no_key)?.epoch.checked_add(step);
    GraphKey::generate(epoch.ok_or_else(|| Error::Sync("the graph has run out of key epochs".into()))?).map_err(crypto)
}

/// A name sealed under a graph's key; `id` says whose.
fn seal_label(key: &GraphKey, graph: &str, id: &str, text: &str) -> Result<Vec<u8>> {
    envelope::seal(key, EnvelopeKind::Metadata, &label(graph, id), text.as_bytes()).map_err(crypto)
}

fn open_label(keys: &[GraphKey], graph: &str, id: &str, sealed: &[u8]) -> Option<String> {
    let text = String::from_utf8(envelope::open(keys, EnvelopeKind::Metadata, &label(graph, id), sealed).ok()?).ok()?;
    Some(text).filter(|text| !text.trim().is_empty())
}

fn label<'a>(graph: &'a str, id: &'a str) -> Header<'a> {
    Header { graph, id, device: "", clock: &[] }
}

fn member_label(account: &str) -> String {
    format!("{MEMBER}{account}")
}

fn pin_context(graph: &str) -> Vec<u8> {
    [b"pin ", graph.as_bytes()].concat()
}

fn list_role(role: Role) -> Result<members::Role> {
    match role {
        Role::Viewer => Ok(members::Role::Viewer),
        Role::Editor => Ok(members::Role::Editor),
        Role::Owner => Err(Error::Invalid("a graph has one owner".into())),
    }
}

fn role_of(role: members::Role) -> Role {
    match role {
        members::Role::Viewer => Role::Viewer,
        members::Role::Editor => Role::Editor,
    }
}

fn time(at: u64) -> i64 {
    i64::try_from(at).unwrap_or(i64::MAX)
}

fn unnamed() -> String {
    "Unnamed Graph".into()
}

fn older() -> Error {
    Error::Denied("The server sent an older member list than this device has seen.".into())
}

fn no_key() -> Error {
    Error::Denied("Waiting for the graph's owner to share its encryption key with you.".into())
}
