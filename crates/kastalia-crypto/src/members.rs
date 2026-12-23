/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A graph's member list: who may open it, through which links more may join, and which graph key
// is in use. The owner's app writes and signs it, the server stores and follows it, and every
// member's device checks it, so a server cannot add itself or keep someone who was removed.
//
// The version only goes up. Devices keep the newest they have seen and refuse an older one.

/* === Imports === */

// Local Imports
use crate::codec::{Reader, Writer};
use crate::fingerprint::Fingerprint;
use crate::identity::Identity;
use crate::sign::{HybridSignature, Purpose};
use crate::{AccountKey, AccountPublic, Error, GraphKey, Result};

/* === Constants === */

const VERSION: u8 = 1;
const WHAT: &str = "member list";

/* === Structs === */

/// A graph's member list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberList {
    /// The graph's id.
    pub graph: String,

    /// One more than the list before it, starting at 1.
    pub version: u64,

    /// The owner's account id and keys. The list is signed with this account key.
    pub owner: String,
    pub owner_keys: Identity,

    /// The owner's name, sealed under the graph key.
    pub owner_name: Vec<u8>,

    /// The graph's keys, oldest first. Everyone writes under the last one; a key that is not here
    /// is not the graph's.
    pub keys: Vec<ListedKey>,

    /// Everyone else who may open the graph.
    pub members: Vec<Member>,

    /// Links through which more people may join.
    pub links: Vec<Link>,
}

/// A graph key as a [`MemberList`] names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListedKey {
    pub epoch: u32,
    pub key: Fingerprint,
}

/// One entry of a [`MemberList`]: a person or a machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    /// Their account's id.
    pub account: String,
    pub kind: Kind,
    pub role: Role,
    pub keys: Identity,

    /// Their name, sealed under the graph key.
    pub name: Vec<u8>,

    /// When their access ends, in Unix milliseconds; machines always have an end.
    pub expires_at: Option<u64>,
}

/// An open share link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// The id the server knows it by, from [`crate::link::LinkSecret::id`].
    pub id: String,

    /// The fingerprint of the link's own key.
    pub key: Fingerprint,
    pub role: Role,
    pub expires_at: u64,

    /// How many more people may join; `None` for any number.
    pub uses: Option<u32>,
}

/* === Enums === */

/// Who an entry is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Person,
    Machine,
}

/// What a member may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Viewer,
    Editor,
}

/* === Implementations === */

impl MemberList {
    /// The list signed by its owner, as the server stores it.
    pub fn sign(&self, owner: &AccountKey) -> Result<Vec<u8>> {
        let body = self.body();
        let signature = owner.sign(Purpose::MemberList, &body)?;
        Ok(Writer::default().bytes(&body).bytes(&owner.public().to_bytes()).bytes(signature.as_bytes()).finish())
    }

    /// Reads a signed list, checking that the account key with the fingerprint `owner` signed it and
    /// that it names that same key. The caller has checked that it trusts `owner` for this graph.
    pub fn open(signed: &[u8], graph: &str, owner: &Fingerprint) -> Result<Self> {
        let mut reader = Reader::new(signed, WHAT);
        let body = reader.bytes()?;
        let public = AccountPublic::from_slice(reader.bytes()?)?;
        let signature = HybridSignature::from_slice(reader.bytes()?)?;
        reader.finish()?;
        public.verify(Purpose::MemberList, body, &signature)?;
        let list = Self::read(body)?;
        if public.fingerprint() != *owner || list.graph != graph || list.owner_keys.account != *owner {
            return Err(Error::Signature);
        }
        Ok(list)
    }

    /// The epoch everyone writes under.
    pub fn epoch(&self) -> u32 {
        self.keys.last().map_or(0, |key| key.epoch)
    }

    /// Whether `key` is one of the graph's keys.
    pub fn names(&self, key: &GraphKey) -> bool {
        self.keys.contains(&ListedKey::from(key))
    }

    /// The entry of `account`.
    pub fn member(&self, account: &str) -> Option<&Member> {
        self.members.iter().find(|member| member.account == account)
    }

    /// The open link with `id`.
    pub fn link(&self, id: &str) -> Option<&Link> {
        self.links.iter().find(|link| link.id == id)
    }

    fn body(&self) -> Vec<u8> {
        let writer = Writer::default().byte(VERSION).bytes(self.graph.as_bytes()).number(self.version).bytes(self.owner.as_bytes());
        self.owner_keys
            .write(writer)
            .bytes(&self.owner_name)
            .list(&self.keys, |writer, key| writer.number(key.epoch.into()).print(&key.key))
            .list(&self.members, |writer, member| {
                let writer = writer.bytes(member.account.as_bytes()).byte(member.kind.code()).byte(member.role.code());
                member.keys.write(writer).bytes(&member.name).optional(member.expires_at, Writer::number)
            })
            .list(&self.links, |writer, link| {
                let writer = writer.bytes(link.id.as_bytes()).print(&link.key).byte(link.role.code()).number(link.expires_at);
                writer.optional(link.uses, |writer, uses| writer.number(uses.into()))
            })
            .finish()
    }

    fn read(body: &[u8]) -> Result<Self> {
        let malformed = || Error::Format(WHAT);
        let mut reader = Reader::new(body, WHAT);
        if reader.byte()? != VERSION {
            return Err(malformed());
        }
        let list = Self {
            graph: reader.text()?,
            version: reader.number()?,
            owner: reader.text()?,
            owner_keys: Identity::read(&mut reader)?,
            owner_name: reader.bytes()?.to_vec(),
            keys: reader.list(|reader| {
                Ok(ListedKey {
                    epoch: u32::try_from(reader.number()?).map_err(|_| malformed())?,
                    key: reader.print()?,
                })
            })?,
            members: reader.list(|reader| {
                Ok(Member {
                    account: reader.text()?,
                    kind: Kind::from_code(reader.byte()?)?,
                    role: Role::from_code(reader.byte()?)?,
                    keys: Identity::read(reader)?,
                    name: reader.bytes()?.to_vec(),
                    expires_at: reader.optional(Reader::number)?,
                })
            })?,
            links: reader.list(|reader| {
                Ok(Link {
                    id: reader.text()?,
                    key: reader.print()?,
                    role: Role::from_code(reader.byte()?)?,
                    expires_at: reader.number()?,
                    uses: reader.optional(|reader| u32::try_from(reader.number()?).map_err(|_| malformed()))?,
                })
            })?,
        };
        reader.finish()?;
        if list.keys.is_empty() || !list.keys.is_sorted_by(|one, next| one.epoch < next.epoch) {
            return Err(malformed());
        }
        Ok(list)
    }
}

impl From<&GraphKey> for ListedKey {
    fn from(key: &GraphKey) -> Self {
        Self { epoch: key.epoch, key: key.fingerprint() }
    }
}

impl Kind {
    fn code(self) -> u8 {
        match self {
            Self::Person => 1,
            Self::Machine => 2,
        }
    }

    fn from_code(code: u8) -> Result<Self> {
        match code {
            1 => Ok(Self::Person),
            2 => Ok(Self::Machine),
            _ => Err(Error::Format(WHAT)),
        }
    }
}

impl Role {
    fn code(self) -> u8 {
        match self {
            Self::Viewer => 1,
            Self::Editor => 2,
        }
    }

    fn from_code(code: u8) -> Result<Self> {
        match code {
            1 => Ok(Self::Viewer),
            2 => Ok(Self::Editor),
            _ => Err(Error::Format(WHAT)),
        }
    }
}
