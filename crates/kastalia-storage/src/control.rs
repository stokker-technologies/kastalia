/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The server's control database: accounts, their devices, one-time codes, sign-ins waiting for
// approval, the graphs each account owns, and the audit log. It holds no credentials but hashes:
// device tokens and codes are stored as their SHA-256, which the caller computes. Names and keys
// are stored as devices sealed them, and graph content lives in each graph's own log, never here.
//
// [`sharing`] holds the graphs, their members, links and keys, and [`logins`] who logs in at an outside
// provider.

/* === Modules === */

mod logins;
mod sharing;

/* === Re-Exports === */

pub use logins::{Login, Who};
pub use sharing::{
    Change, Changed, GraphKey, GraphRecord, Joined, Link, ListedGraph, ListedLink, ListedMember, Member, NewLink, NewMachine,
};

/* === Imports === */

// Standard Library Imports
use std::collections::HashSet;
use std::path::Path;

// Third Party Imports
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

// Local Imports
use crate::error::Result;
use crate::store::now;

/* === Constants === */

/// The `operator` values of the server's owner and of an operator the owner made.
const OWNER: i64 = 1;
const OPERATOR: i64 = 2;

/// The control database's schema version, kept in `user_version`.
pub const VERSION: i64 = 9;

/// The oldest version that can be brought up to date. Version 7 replaced every key and sealed every
/// name, so nothing from before can be carried over: a server moves an older database aside and starts
/// empty.
pub const OLDEST: i64 = 7;

/// How long the keys an account had stay usable after a change its Recovery Phrase did not sign.
pub const UNDO_LIFE: i64 = 7 * DAY;

/// How long a deleted account can be brought back without its Recovery Phrase.
pub const DELETE_AFTER: i64 = 30 * DAY;

/// How long a machine stays signed in without calling the server. It signs in again with its token.
pub const MACHINE_IDLE: i64 = DAY;

const DAY: i64 = 24 * 60 * 60 * 1000;

/// The schema of version 7; [`logins`] adds version 8 and [`ONE_LIBRARY`] version 9.
///
/// Every BLOB is public, signed or sealed by devices. `accounts.number` counts the changes of an
/// account's keys, and a graph key's `number` is the count of the key it is sealed to, so the
/// copies from before a change can be handed out again while the change can still be undone.
const SCHEMA: &str = "
CREATE TABLE server (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE accounts (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('person', 'machine')),
    operator INTEGER NOT NULL DEFAULT 0,
    keys BLOB NOT NULL,
    phrase BLOB,
    phrase_print BLOB UNIQUE,
    locked BLOB,
    profile BLOB NOT NULL,
    number INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    disabled_at INTEGER,
    delete_at INTEGER
);
CREATE TABLE replaced (
    account TEXT PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
    keys BLOB NOT NULL,
    phrase BLOB NOT NULL,
    phrase_print BLOB NOT NULL UNIQUE,
    locked BLOB NOT NULL,
    profile BLOB NOT NULL,
    number INTEGER NOT NULL,
    until INTEGER NOT NULL
);
CREATE TABLE key_changes (
    account TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    number INTEGER NOT NULL,
    signed BLOB NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (account, number)
);
CREATE TABLE devices (
    id TEXT PRIMARY KEY,
    account TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    name BLOB NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    signing BLOB NOT NULL UNIQUE,
    exchange BLOB NOT NULL,
    enrollment BLOB NOT NULL,
    sealed_key BLOB,
    created_at INTEGER NOT NULL,
    last_used_at INTEGER NOT NULL,
    revoked_at INTEGER
);
CREATE INDEX devices_account ON devices (account);
CREATE TABLE codes (
    hash TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('setup', 'invite')),
    operator INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    used_at INTEGER
);
CREATE TABLE sign_ins (
    request TEXT PRIMARY KEY,
    locator TEXT NOT NULL UNIQUE,
    expires_at INTEGER NOT NULL,
    state TEXT NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'asked', 'answered', 'granted', 'denied', 'proven')),
    account TEXT REFERENCES accounts (id) ON DELETE CASCADE,
    approver TEXT,
    share BLOB,
    answer BLOB,
    sealed_grant BLOB,
    number INTEGER
);
CREATE TABLE graphs (
    id TEXT PRIMARY KEY,
    owner TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    name BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    deleted_at INTEGER,
    folder TEXT NOT NULL DEFAULT '',
    list BLOB NOT NULL DEFAULT x'',
    version INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX graphs_owner ON graphs (owner);
CREATE TABLE members (
    graph TEXT NOT NULL REFERENCES graphs (id) ON DELETE CASCADE,
    account TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK (role IN ('editor', 'viewer')),
    added_at INTEGER NOT NULL,
    expires_at INTEGER,
    link TEXT,
    joined_with BLOB,
    link_key BLOB,
    name BLOB,
    PRIMARY KEY (graph, account)
);
CREATE INDEX members_account ON members (account);
CREATE TABLE links (
    id TEXT PRIMARY KEY,
    graph TEXT NOT NULL REFERENCES graphs (id) ON DELETE CASCADE,
    public BLOB NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('editor', 'viewer')),
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    uses_left INTEGER
);
CREATE INDEX links_graph ON links (graph);
CREATE TABLE graph_keys (
    graph TEXT NOT NULL REFERENCES graphs (id) ON DELETE CASCADE,
    holder TEXT NOT NULL,
    number INTEGER NOT NULL,
    epoch INTEGER NOT NULL,
    sealed BLOB NOT NULL,
    PRIMARY KEY (graph, holder, number, epoch)
);
CREATE TABLE pins (
    graph TEXT NOT NULL REFERENCES graphs (id) ON DELETE CASCADE,
    account TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    number INTEGER NOT NULL,
    sealed BLOB NOT NULL,
    PRIMARY KEY (graph, account, number)
);
CREATE TABLE agent_tokens (
    principal TEXT PRIMARY KEY,
    token_hash TEXT NOT NULL UNIQUE,
    read_only INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE TABLE audit (
    seq INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    account TEXT,
    device TEXT,
    action TEXT NOT NULL,
    detail TEXT NOT NULL DEFAULT ''
);
";

/// Version 9 keeps every graph in the server's library. A graph an app shared from where it had it keeps
/// its members and keys, and the app uploads it again; one nobody was let into yet is shared anew.
const ONE_LIBRARY: &str = "
DELETE FROM graphs WHERE version = 0 AND folder NOT IN ('', id);
ALTER TABLE graphs DROP COLUMN folder;
";

/* === Structs === */

/// The server's control database.
pub struct Control {
    connection: Connection,

    /// Accounts the server's settings make operators, whatever their record says.
    admins: HashSet<String>,
}

/// What an account's devices store for it: public keys, the locked account key and a sealed
/// profile. The server reads none of it but the public keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keys {
    pub account: Vec<u8>,

    /// The Recovery Phrase's public signing key with its fingerprint, and the account key it
    /// locks. An account on someone's own device has none.
    pub phrase: Option<Phrase>,
    pub profile: Vec<u8>,
}

/// The server's half of a Recovery Phrase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Phrase {
    pub public: Vec<u8>,
    pub print: Vec<u8>,
    pub locked: Vec<u8>,
}

/// A person or machine on the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    pub machine: bool,
    pub operator: bool,
    pub keys: Keys,

    /// How many times its keys were changed.
    pub number: i64,
    pub created_at: i64,
    pub disabled: bool,

    /// When it will be deleted, once its owner asked for that.
    pub delete_at: Option<i64>,
}

/// A device that signs in, as it describes itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewDevice {
    pub id: String,
    pub name: Vec<u8>,
    pub signing: Vec<u8>,
    pub exchange: Vec<u8>,
    pub enrollment: Vec<u8>,
}

/// A signed-in device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub account: String,
    pub name: Vec<u8>,
    pub signing: Vec<u8>,
    pub exchange: Vec<u8>,
    pub enrollment: Vec<u8>,

    /// The account key sealed to this device, when it changed since the device signed in.
    pub sealed_key: Option<Vec<u8>>,
    pub created_at: i64,
    pub last_used_at: i64,
}

/// An agent paired over MCP: the principal its edits are logged under and its token's hash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentToken {
    pub principal: String,
    pub token_hash: String,
    pub read_only: bool,
    pub created_at: i64,
}

/// What a one-time code grants: an account, and whether it operates the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grant {
    pub kind: CodeKind,
    pub operator: bool,
}

/// What a device keeps when its account's key is replaced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceCopy {
    pub id: String,
    pub name: Vec<u8>,
    pub sealed_key: Vec<u8>,
    pub enrollment: Vec<u8>,
}

/// A new account key, with everything that was sealed to or signed by the old one made again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reseal {
    /// The devices that stay signed in; every other one is signed out.
    pub devices: Vec<DeviceCopy>,

    /// The account's copies of its graph keys.
    pub graph_keys: Vec<GraphKey>,

    /// What its devices remember about graphs, by graph.
    pub pins: Vec<(String, Vec<u8>)>,
}

/// A change of an account's keys, whose signature the caller has checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyChange {
    pub number: i64,
    pub signed: Vec<u8>,
    pub keys: Keys,

    /// Set when the account key itself is new.
    pub reseal: Option<Reseal>,

    /// Whether the Recovery Phrase that proves the owner signed it, the first of
    /// [`Control::phrases`]. Otherwise the keys it replaces stay usable for
    /// [`UNDO_LIFE`], so their owner can take the account back.
    pub by_phrase: bool,
}

/// One recorded action, such as a device signing in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEntry {
    pub at: i64,
    pub account: Option<String>,
    pub action: String,
    pub detail: String,
}

/* === Enums === */

/// What a one-time code is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeKind {
    /// Creates the account that owns the server.
    Setup,

    /// Creates an account.
    Invite,
}

/// Where a sign-in stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignIn {
    /// Nobody typed the code yet, or the answer waits to be checked.
    Waiting,

    /// Someone typed the code; the new device answers this share, once.
    Asked {
        share: Vec<u8>,
    },

    /// A device of the account sealed the account key for the new one.
    Granted {
        account: String,
        grant: Vec<u8>,
    },

    /// The Recovery Phrase was proven, for the keys the account had after `number` changes.
    Proven {
        account: String,
        number: i64,
    },
    Denied,

    /// Expired, finished already, or never started.
    Expired,
}

/* === Implementations === */

impl CodeKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Setup => "setup",
            Self::Invite => "invite",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "setup" => Self::Setup,
            "invite" => Self::Invite,
            _ => return None,
        })
    }
}

impl Control {
    /// Opens or creates the control database at `path`. One from before [`OLDEST`] is refused:
    /// see [`Control::version_at`].
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::prepare(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::prepare(Connection::open_in_memory()?)
    }

    /// The schema version of the database at `path`, or `None` when there is no such file.
    pub fn version_at(path: &Path) -> Result<Option<i64>> {
        if !path.exists() {
            return Ok(None);
        }
        Ok(Some(Connection::open(path)?.pragma_query_value(None, "user_version", |row| row.get(0))?))
    }

    fn prepare(mut connection: Connection) -> Result<Self> {
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "FULL")?;
        connection.pragma_update(None, "foreign_keys", true)?;
        // Sealed Keys That Are Deleted Leave the File Too, Not Just the Table.
        connection.pragma_update(None, "secure_delete", true)?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        let transaction = connection.transaction()?;
        let found: i64 = transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        match found {
            0 => {
                transaction.execute_batch(SCHEMA)?;
                transaction.execute_batch(logins::SCHEMA)?;
                transaction.execute_batch(ONE_LIBRARY)?;
                transaction.execute("INSERT INTO server (key, value) VALUES ('id', lower(hex(randomblob(16))))", [])?;
                transaction.pragma_update(None, "user_version", VERSION)?;
            }
            7 | 8 => {
                if found == 7 {
                    transaction.execute_batch(logins::SCHEMA)?;
                }
                transaction.execute_batch(ONE_LIBRARY)?;
                transaction.pragma_update(None, "user_version", VERSION)?;
            }
            VERSION => {}
            found => return Err(crate::Error::NeedsMigration { found, supported: VERSION }),
        }
        transaction.commit()?;
        let mut control = Self { connection, admins: HashSet::new() };
        control.drop_expired()?;
        Ok(control)
    }

    /// Takes over the paired agents of the older database at `path`, whose tokens did not change.
    pub fn adopt_agents(&mut self, path: &Path) -> Result<()> {
        let old = Connection::open(path)?;
        let has_agents: bool =
            old.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'agent_tokens')", [], |row| row.get(0))?;
        if !has_agents {
            return Ok(());
        }
        for agent in agents(&old)? {
            self.connection.execute(
                "INSERT OR IGNORE INTO agent_tokens (principal, token_hash, read_only, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![agent.principal, agent.token_hash, agent.read_only, agent.created_at],
            )?;
        }
        Ok(())
    }

    /// The server's permanent random id, which a Recovery Phrase's keys are bound to.
    pub fn server_id(&self) -> Result<String> {
        Ok(self.connection.query_row("SELECT value FROM server WHERE key = 'id'", [], |row| row.get(0))?)
    }

    /// Deletes what ran out of time: share links with the graph keys sealed to them, members whose
    /// access ended, replaced keys that can no longer be brought back, and sign-ins.
    pub fn drop_expired(&mut self) -> Result<()> {
        let at = now();
        let transaction = self.connection.transaction()?;
        transaction.execute("DELETE FROM sign_ins WHERE expires_at <= ?1", [at])?;
        transaction.execute("DELETE FROM links WHERE expires_at <= ?1", [at])?;
        transaction.execute("DELETE FROM members WHERE expires_at <= ?1", [at])?;
        transaction.execute(sharing::END_MACHINES, [])?;
        transaction.execute("DELETE FROM replaced WHERE until <= ?1", [at])?;
        transaction.execute_batch(
            "DELETE FROM graph_keys WHERE holder NOT IN (SELECT id FROM accounts) AND holder NOT IN (SELECT id FROM links);
             DELETE FROM graph_keys WHERE EXISTS (
                 SELECT 1 FROM accounts a WHERE a.id = holder AND a.number <> graph_keys.number
                   AND NOT EXISTS (SELECT 1 FROM replaced r WHERE r.account = a.id AND r.number <= graph_keys.number));
             DELETE FROM pins WHERE EXISTS (
                 SELECT 1 FROM accounts a WHERE a.id = account AND a.number <> pins.number
                   AND NOT EXISTS (SELECT 1 FROM replaced r WHERE r.account = a.id AND r.number <= pins.number));",
        )?;
        transaction.commit()?;
        Ok(())
    }

    // --- Accounts ---

    /// Makes the accounts with these ids operators for as long as this database is open, and
    /// returns the ids no account has. Nothing is stored, so an id left out next time is no
    /// longer an operator unless its record says so.
    pub fn set_admins(&mut self, ids: &[String]) -> Result<Vec<String>> {
        self.admins = ids.iter().cloned().collect();
        let mut unknown = Vec::new();
        for id in ids {
            if self.account(id)?.is_none() {
                unknown.push(id.clone());
            }
        }
        Ok(unknown)
    }

    /// Whether the settings make `id` an operator, which its record cannot undo.
    pub fn is_admin(&self, id: &str) -> bool {
        self.admins.contains(id)
    }

    /// Records whether an account is an operator; false when there is no such account.
    pub fn set_operator(&mut self, id: &str, operator: bool) -> Result<bool> {
        let operator = if operator { OPERATOR } else { 0 };
        Ok(self.connection.execute("UPDATE accounts SET operator = ?2 WHERE id = ?1", params![id, operator])? > 0)
    }

    /// `account` with the rights the settings give it.
    fn with_rights(&self, mut account: Account) -> Account {
        account.operator |= self.admins.contains(&account.id);
        account
    }

    /// The account that owns the server: the one its setup code made.
    pub fn owner(&self) -> Result<Option<Account>> {
        let sql = format!("{ACCOUNT} WHERE operator = {OWNER}");
        Ok(self.connection.query_row(&sql, [], account).optional()?)
    }

    /// Makes an account with its first device, using up the live one-time code `code`, or without a
    /// code. A setup code makes the server's owner: whoever owned it before stays as a member
    /// without devices, and open invites end, since a lost device could have made them. `None` when
    /// the code is not valid.
    pub fn create_account(
        &mut self, id: &str, keys: &Keys, code: Option<&str>, device: Option<(&NewDevice, &str)>,
    ) -> Result<Option<Account>> {
        let at = now();
        let transaction = self.connection.transaction()?;
        let mut rank = 0;
        if let Some(code) = code {
            let Some(grant) = code_grant(&transaction, code, at)? else { return Ok(None) };
            transaction.execute("UPDATE codes SET used_at = ?2 WHERE hash = ?1", params![code, at])?;
            if grant.kind == CodeKind::Setup {
                transaction.execute(
                    "UPDATE devices SET revoked_at = ?1 WHERE revoked_at IS NULL AND account IN (SELECT id FROM accounts WHERE operator = ?2)",
                    params![at, OWNER],
                )?;
                transaction.execute("UPDATE accounts SET operator = 0 WHERE operator = ?1", [OWNER])?;
                transaction.execute("DELETE FROM codes WHERE kind = 'invite' AND used_at IS NULL", [])?;
                rank = OWNER;
            } else if grant.operator {
                rank = OPERATOR;
            }
        }
        insert_account(&transaction, id, "person", rank, keys, at)?;
        if let Some((device, token)) = device {
            insert_device(&transaction, id, device, token, at)?;
        }
        transaction.commit()?;
        self.account(id)
    }

    /// Makes the operator account `id` of the person whose device runs this server, or updates its
    /// keys: the app that runs the server is the only one that sets them.
    pub fn set_own_account(&mut self, id: &str, keys: &Keys) -> Result<Account> {
        let at = now();
        let transaction = self.connection.transaction()?;
        let known =
            transaction.execute("UPDATE accounts SET keys = ?2, profile = ?3 WHERE id = ?1", params![id, keys.account, keys.profile])?;
        if known == 0 {
            insert_account(&transaction, id, "person", OWNER, keys, at)?;
        }
        transaction.commit()?;
        self.account(id)?.ok_or_else(|| rusqlite::Error::QueryReturnedNoRows.into())
    }

    pub fn account(&self, id: &str) -> Result<Option<Account>> {
        let found = self.connection.query_row(&format!("{ACCOUNT} WHERE id = ?1"), [id], account).optional()?;
        Ok(found.map(|account| self.with_rights(account)))
    }

    /// Every account, oldest first.
    pub fn accounts(&self) -> Result<Vec<Account>> {
        let mut statement = self.connection.prepare(&format!("{ACCOUNT} ORDER BY created_at, id"))?;
        let rows = statement.query_map([], account)?;
        Ok(rows.map(|row| row.map(|account| self.with_rights(account))).collect::<rusqlite::Result<_>>()?)
    }

    /// Whether the server has an owner, so its setup code is no longer needed.
    pub fn has_owner(&self) -> Result<bool> {
        Ok(self.owner()?.is_some())
    }

    /// Disables an account, or enables it again, and signs out every device of a disabled one.
    pub fn set_disabled(&mut self, id: &str, disabled: bool) -> Result<bool> {
        let at = now();
        let transaction = self.connection.transaction()?;
        let changed = transaction
            .execute("UPDATE accounts SET disabled_at = CASE WHEN ?2 THEN ?3 ELSE NULL END WHERE id = ?1", params![id, disabled, at])?;
        if disabled {
            transaction.execute("UPDATE devices SET revoked_at = ?2 WHERE account = ?1 AND revoked_at IS NULL", params![id, at])?;
        }
        transaction.commit()?;
        Ok(changed > 0)
    }

    pub fn set_profile(&mut self, account: &str, profile: &[u8]) -> Result<()> {
        self.connection.execute("UPDATE accounts SET profile = ?2 WHERE id = ?1", params![account, profile])?;
        Ok(())
    }

    /// Marks an account to be deleted at `at`, or keeps it when `None`.
    pub fn set_delete_at(&mut self, account: &str, at: Option<i64>) -> Result<()> {
        self.connection.execute("UPDATE accounts SET delete_at = ?2 WHERE id = ?1", params![account, at])?;
        Ok(())
    }

    /// The accounts whose time to be deleted has come.
    pub fn accounts_to_delete(&self) -> Result<Vec<String>> {
        let mut statement = self.connection.prepare("SELECT id FROM accounts WHERE delete_at <= ?1")?;
        let rows = statement.query_map([now()], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Deletes an account with everything the server keeps for it. Its graphs have to be deleted
    /// first, so their folders are not forgotten.
    pub fn delete_account(&mut self, account: &str) -> Result<()> {
        let transaction = self.connection.transaction()?;
        transaction.execute("DELETE FROM graph_keys WHERE holder = ?1", [account])?;
        transaction.execute("DELETE FROM accounts WHERE id = ?1", [account])?;
        transaction.commit()?;
        Ok(())
    }

    // --- Account Keys ---

    /// The account whose Recovery Phrase has the fingerprint `print`, with the keys that phrase
    /// goes with: the ones in use, or ones that were replaced without it and can be brought back.
    pub fn account_by_phrase(&self, print: &[u8]) -> Result<Option<(Account, Keys, i64)>> {
        let current = self.connection.query_row(&format!("{ACCOUNT} WHERE phrase_print = ?1"), [print], account).optional()?;
        if let Some(account) = current {
            let (keys, number) = (account.keys.clone(), account.number);
            return Ok(Some((self.with_rights(account), keys, number)));
        }
        let replaced = self
            .connection
            .query_row(
                "SELECT account, keys, phrase, phrase_print, locked, profile, number FROM replaced WHERE phrase_print = ?1 AND until > ?2",
                params![print, now()],
                replaced,
            )
            .optional()?;
        let Some((id, keys, number)) = replaced else { return Ok(None) };
        Ok(self.account(&id)?.map(|account| (account, keys, number)))
    }

    /// The fingerprints of the Recovery Phrases that may change the account's keys. The first one
    /// proves the owner: one that was replaced without its own word, while it can take that back,
    /// or else the one in use.
    pub fn phrases(&self, account: &str) -> Result<Vec<Vec<u8>>> {
        let mut statement = self.connection.prepare(
            "SELECT phrase_print FROM (
                 SELECT phrase_print, 0 AS rank FROM replaced WHERE account = ?1 AND until > ?2
                 UNION ALL SELECT phrase_print, 1 FROM accounts WHERE id = ?1 AND phrase_print IS NOT NULL
             ) ORDER BY rank",
        )?;
        let rows = statement.query_map(params![account, now()], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Whether the account key was replaced without the Recovery Phrase and can still be brought
    /// back, so whoever replaced it may not be the owner.
    pub fn is_contested(&self, account: &str) -> Result<bool> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM replaced r JOIN accounts a ON a.id = r.account
                            WHERE r.account = ?1 AND r.until > ?2 AND r.keys <> a.keys)",
            params![account, now()],
            |row| row.get(0),
        )?)
    }

    /// The signed changes of an account's keys, oldest first.
    pub fn key_changes(&self, account: &str) -> Result<Vec<Vec<u8>>> {
        let mut statement = self.connection.prepare("SELECT signed FROM key_changes WHERE account = ?1 ORDER BY number")?;
        let rows = statement.query_map([account], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Replaces an account's keys, and signs `device` in when the caller had no token. Returns
    /// false, with nothing changed, when another change came first. The open links of its graphs end
    /// with the account key they name.
    pub fn change_keys(&mut self, account: &str, change: &KeyChange, device: Option<(&NewDevice, &str)>) -> Result<bool> {
        let at = now();
        let transaction = self.connection.transaction()?;
        let next = "UPDATE accounts SET number = ?2 WHERE id = ?1 AND number = ?2 - 1";
        if change.by_phrase {
            transaction.execute("DELETE FROM replaced WHERE account = ?1", [account])?;
        } else {
            // A Second Unproven Change Leaves the Keys From Before the First to Bring Back.
            transaction.execute(
                "INSERT INTO replaced (account, keys, phrase, phrase_print, locked, profile, number, until)
                 SELECT id, keys, phrase, phrase_print, locked, profile, number, ?2 FROM accounts WHERE id = ?1 AND phrase IS NOT NULL
                 ON CONFLICT (account) DO NOTHING",
                params![account, at + UNDO_LIFE],
            )?;
        }
        if transaction.execute(next, params![account, change.number])? == 0 {
            return Ok(false);
        }
        let Keys { account: keys, phrase, profile } = &change.keys;
        transaction.execute(
            "UPDATE accounts SET keys = ?2, phrase = ?3, phrase_print = ?4, locked = ?5, profile = ?6, delete_at = NULL WHERE id = ?1",
            params![
                account,
                keys,
                phrase.as_ref().map(|phrase| &phrase.public),
                phrase.as_ref().map(|phrase| &phrase.print),
                phrase.as_ref().map(|phrase| &phrase.locked),
                profile
            ],
        )?;
        transaction.execute(
            "INSERT INTO key_changes (account, number, signed, at) VALUES (?1, ?2, ?3, ?4)",
            params![account, change.number, change.signed, at],
        )?;
        match &change.reseal {
            Some(reseal) => {
                for copy in &reseal.devices {
                    transaction.execute(
                        "UPDATE devices SET name = ?3, sealed_key = ?4, enrollment = ?5 WHERE id = ?1 AND account = ?2 AND revoked_at IS NULL",
                        params![copy.id, account, copy.name, copy.sealed_key, copy.enrollment],
                    )?;
                }
                let kept: HashSet<&str> = reseal.devices.iter().map(|copy| copy.id.as_str()).collect();
                for id in live_devices(&transaction, account)? {
                    if !kept.contains(id.as_str()) {
                        transaction.execute("UPDATE devices SET revoked_at = ?2 WHERE id = ?1", params![id, at])?;
                    }
                }
                for key in &reseal.graph_keys {
                    sharing::insert_own_key(&transaction, key, change.number)?;
                }
                for (graph, sealed) in &reseal.pins {
                    sharing::insert_pin(&transaction, graph, account, change.number, sealed)?;
                }
                transaction.execute("DELETE FROM links WHERE graph IN (SELECT id FROM graphs WHERE owner = ?1)", [account])?;
            }
            // The Same Account Key: Its Copies Count for the New Number Too.
            None => {
                transaction.execute(
                    "INSERT OR IGNORE INTO graph_keys (graph, holder, number, epoch, sealed)
                     SELECT graph, holder, ?2, epoch, sealed FROM graph_keys WHERE holder = ?1 AND number = ?2 - 1",
                    params![account, change.number],
                )?;
                transaction.execute(
                    "INSERT OR IGNORE INTO pins (graph, account, number, sealed)
                     SELECT graph, account, ?2, sealed FROM pins WHERE account = ?1 AND number = ?2 - 1",
                    params![account, change.number],
                )?;
            }
        }
        if let Some((device, token)) = device {
            insert_device(&transaction, account, device, token, at)?;
        }
        transaction.commit()?;
        self.drop_expired()?;
        Ok(true)
    }

    // --- Codes ---

    /// Stores a one-time code by its hash.
    pub fn add_code(&mut self, hash: &str, kind: CodeKind, operator: bool, expires_at: i64) -> Result<()> {
        self.connection.execute(
            "INSERT INTO codes (hash, kind, operator, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![hash, kind.as_str(), operator, now(), expires_at],
        )?;
        Ok(())
    }

    /// Makes `hash` the only live setup code until `expires_at`, and returns whether it works. A
    /// hash seen before stays as it was when `once` is set, so a code left in the settings neither
    /// works twice nor gains time at a restart. `None` withdraws the code offered earlier.
    pub fn offer_setup_code(&mut self, hash: Option<&str>, expires_at: i64, once: bool) -> Result<bool> {
        let at = now();
        let transaction = self.connection.transaction()?;
        transaction.execute("DELETE FROM codes WHERE kind = 'setup' AND used_at IS NULL AND hash IS NOT ?1", params![hash])?;
        let Some(hash) = hash else {
            transaction.commit()?;
            return Ok(false);
        };
        transaction.execute(
            "INSERT INTO codes (hash, kind, operator, created_at, expires_at) VALUES (?1, 'setup', 1, ?2, ?3)
             ON CONFLICT (hash) DO UPDATE SET used_at = NULL, expires_at = excluded.expires_at WHERE ?4 = 0",
            params![hash, at, expires_at, once],
        )?;
        let live = code_grant(&transaction, hash, at)?.is_some();
        transaction.commit()?;
        Ok(live)
    }

    /// What the live code with `hash` grants, without using it.
    pub fn code(&self, hash: &str) -> Result<Option<Grant>> {
        code_grant(&self.connection, hash, now())
    }

    // --- Agents ---

    /// Pairs the agent `principal` with the token whose hash is `token_hash`, replacing the token
    /// it had.
    pub fn set_agent_token(&mut self, principal: &str, token_hash: &str, read_only: bool) -> Result<AgentToken> {
        let created_at = now();
        self.connection.execute(
            "INSERT INTO agent_tokens (principal, token_hash, read_only, created_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (principal) DO UPDATE SET token_hash = ?2, read_only = ?3, created_at = ?4",
            params![principal, token_hash, read_only, created_at],
        )?;
        Ok(AgentToken {
            principal: principal.to_owned(),
            token_hash: token_hash.to_owned(),
            read_only,
            created_at,
        })
    }

    /// Every paired agent, by principal.
    pub fn agent_tokens(&self) -> Result<Vec<AgentToken>> {
        agents(&self.connection)
    }

    /// Forgets the agent `principal`'s token; false when it had none.
    pub fn remove_agent_token(&mut self, principal: &str) -> Result<bool> {
        Ok(self.connection.execute("DELETE FROM agent_tokens WHERE principal = ?1", params![principal])? > 0)
    }

    // --- Devices ---

    /// The live device whose token hashes to `token_hash`, with its enabled account. Devices
    /// unused for longer than `idle_ms` no longer count.
    pub fn device_by_token(&self, token_hash: &str, idle_ms: i64) -> Result<Option<(Device, Account)>> {
        let found = self
            .connection
            .query_row(
                &format!("{DEVICE} WHERE token_hash = ?1 AND revoked_at IS NULL AND last_used_at > ?2"),
                params![token_hash, now().saturating_sub(idle_ms)],
                device,
            )
            .optional()?;
        let Some(device) = found else { return Ok(None) };
        let idle = now().saturating_sub(device.last_used_at);
        let account = self.account(&device.account)?.filter(|account| !account.disabled && !(account.machine && idle >= MACHINE_IDLE));
        Ok(account.map(|account| (device, account)))
    }

    /// Records that a device called the server now.
    pub fn touch_device(&mut self, id: &str) -> Result<()> {
        self.connection.execute("UPDATE devices SET last_used_at = ?2 WHERE id = ?1", params![id, now()])?;
        Ok(())
    }

    /// The account's signed-in devices, newest first.
    pub fn devices(&self, account: &str) -> Result<Vec<Device>> {
        let mut statement =
            self.connection.prepare(&format!("{DEVICE} WHERE account = ?1 AND revoked_at IS NULL ORDER BY created_at DESC, id"))?;
        let rows = statement.query_map([account], device)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Signs out the account's device `id`; returns whether it was signed in.
    pub fn revoke_device(&mut self, account: &str, id: &str) -> Result<bool> {
        Ok(self.connection.execute(
            "UPDATE devices SET revoked_at = ?3 WHERE id = ?1 AND account = ?2 AND revoked_at IS NULL",
            params![id, account, now()],
        )? > 0)
    }

    /// Whether the device `id` is signed in.
    pub fn is_signed_in(&self, id: &str) -> Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM devices WHERE id = ?1 AND revoked_at IS NULL)";
        Ok(self.connection.query_row(sql, [id], |row| row.get(0))?)
    }

    /// The account and revocation state of the device that enrolled `signing`.
    pub fn device_for_signer(&self, signing: &[u8]) -> Result<Option<(String, String, bool)>> {
        Ok(self
            .connection
            .query_row("SELECT id, account, revoked_at IS NOT NULL FROM devices WHERE signing = ?1", [signing], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()?)
    }

    // --- Sign-ins ---

    /// Starts a sign-in under the hash of its secret and the letters that find it; false when a
    /// live one has those letters already.
    pub fn begin_sign_in(&mut self, request: &str, locator: &str, expires_at: i64) -> Result<bool> {
        self.connection.execute("DELETE FROM sign_ins WHERE expires_at <= ?1", [now()])?;
        Ok(self.connection.execute(
            "INSERT INTO sign_ins (request, locator, expires_at) VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING",
            params![request, locator, expires_at],
        )? > 0)
    }

    /// Where the sign-in with this request hash stands.
    pub fn sign_in(&self, request: &str) -> Result<SignIn> {
        let found = self
            .connection
            .query_row(
                "SELECT state, account, share, sealed_grant, number FROM sign_ins WHERE request = ?1 AND expires_at > ?2",
                params![request, now()],
                |row| {
                    let state: String = row.get(0)?;
                    let account: Option<String> = row.get(1)?;
                    Ok(match (state.as_str(), account) {
                        ("waiting" | "answered", _) => SignIn::Waiting,
                        ("asked", _) => SignIn::Asked { share: row.get(2)? },
                        ("granted", Some(account)) => SignIn::Granted { account, grant: row.get(3)? },
                        ("proven", Some(account)) => SignIn::Proven { account, number: row.get(4)? },
                        _ => SignIn::Denied,
                    })
                },
            )
            .optional()?;
        Ok(found.unwrap_or(SignIn::Expired))
    }

    /// Passes on the share of the device `approver` to the device waiting under `locator`. Each
    /// code is asked once, so nobody can guess at it twice.
    pub fn ask_sign_in(&mut self, locator: &str, account: &str, approver: &str, share: &[u8]) -> Result<bool> {
        self.step(
            "UPDATE sign_ins SET state = 'asked', account = ?3, approver = ?4, share = ?5
             WHERE locator = ?1 AND state = 'waiting' AND expires_at > ?2 AND COALESCE(wanted, ?3) = ?3",
            params![locator, now(), account, approver, share],
        )
    }

    /// Keeps the waiting device's one answer.
    pub fn answer_sign_in(&mut self, request: &str, answer: &[u8]) -> Result<bool> {
        self.step(
            "UPDATE sign_ins SET state = 'answered', answer = ?3 WHERE request = ?1 AND state = 'asked' AND expires_at > ?2",
            params![request, now(), answer],
        )
    }

    /// The answer the device `approver` waits for: `None` when it asked no live sign-in, and empty
    /// while there is no answer.
    pub fn sign_in_answer(&self, locator: &str, approver: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .connection
            .query_row(
                "SELECT COALESCE(answer, x'') FROM sign_ins
                 WHERE locator = ?1 AND approver = ?2 AND state IN ('asked', 'answered') AND expires_at > ?3",
                params![locator, approver, now()],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Hands the waiting device the sealed account key, or turns it away when `None`.
    pub fn decide_sign_in(&mut self, locator: &str, approver: &str, grant: Option<&[u8]>) -> Result<bool> {
        let state = if grant.is_some() { "granted" } else { "denied" };
        self.step(
            "UPDATE sign_ins SET state = ?4, sealed_grant = ?5, answer = NULL, share = NULL
             WHERE locator = ?1 AND approver = ?2 AND state IN ('asked', 'answered') AND expires_at > ?3",
            params![locator, approver, now(), state, grant],
        )
    }

    /// Records that the waiting device proved the Recovery Phrase of `account`, for the keys it had
    /// after `number` changes, or the token of a machine.
    pub fn prove_sign_in(&mut self, request: &str, account: &str, number: i64) -> Result<bool> {
        self.step(
            "UPDATE sign_ins SET state = 'proven', account = ?3, number = ?4
             WHERE request = ?1 AND state IN ('waiting', 'proven') AND expires_at > ?2",
            params![request, now(), account, number],
        )
    }

    /// Signs `device` in to `account` and ends the sign-in it waited with.
    pub fn finish_sign_in(&mut self, request: &str, account: &str, device: &NewDevice, token: &str) -> Result<()> {
        let transaction = self.connection.transaction()?;
        transaction.execute("DELETE FROM sign_ins WHERE request = ?1", [request])?;
        // A Machine Is a New Device Each Run, So the Ones Before Would Pile Up.
        transaction.execute(
            "DELETE FROM devices WHERE account = ?1 AND (revoked_at IS NOT NULL OR last_used_at <= ?2)
             AND EXISTS (SELECT 1 FROM accounts WHERE id = ?1 AND kind = 'machine')",
            params![account, now() - MACHINE_IDLE],
        )?;
        insert_device(&transaction, account, device, token, now())?;
        transaction.commit()?;
        Ok(())
    }

    /// Ends a sign-in, so its request works no more.
    pub fn end_sign_in(&mut self, request: &str) -> Result<()> {
        self.connection.execute("DELETE FROM sign_ins WHERE request = ?1", [request])?;
        Ok(())
    }

    fn step(&mut self, sql: &str, values: &[&dyn rusqlite::ToSql]) -> Result<bool> {
        Ok(self.connection.execute(sql, values)? > 0)
    }

    // --- Audit ---

    pub fn audit(&mut self, account: Option<&str>, device: Option<&str>, action: &str, detail: &str) -> Result<()> {
        self.connection.execute(
            "INSERT INTO audit (at, account, device, action, detail) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![now(), account, device, action, detail],
        )?;
        Ok(())
    }

    /// The newest `limit` audit entries, newest first.
    pub fn audit_log(&self, limit: usize) -> Result<Vec<AuditEntry>> {
        let mut statement = self.connection.prepare("SELECT at, account, action, detail FROM audit ORDER BY seq DESC LIMIT ?1")?;
        let rows = statement.query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
            Ok(AuditEntry {
                at: row.get(0)?,
                account: row.get(1)?,
                action: row.get(2)?,
                detail: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/* === Private Functions === */

/// The columns [`account`] reads, in its order.
const ACCOUNT: &str = "SELECT id, kind = 'machine', operator, keys, phrase, phrase_print, locked, profile, number, created_at,
    disabled_at IS NOT NULL, delete_at FROM accounts";

fn account(row: &Row<'_>) -> rusqlite::Result<Account> {
    Ok(Account {
        id: row.get(0)?,
        machine: row.get(1)?,
        operator: row.get(2)?,
        keys: Keys {
            account: row.get(3)?,
            phrase: phrase(row, 4)?,
            profile: row.get(7)?,
        },
        number: row.get(8)?,
        created_at: row.get(9)?,
        disabled: row.get(10)?,
        delete_at: row.get(11)?,
    })
}

/// The phrase in the three columns from `at`, when the account has one.
fn phrase(row: &Row<'_>, at: usize) -> rusqlite::Result<Option<Phrase>> {
    let Some(public) = row.get(at)? else { return Ok(None) };
    Ok(Some(Phrase {
        public,
        print: row.get(at + 1)?,
        locked: row.get(at + 2)?,
    }))
}

fn replaced(row: &Row<'_>) -> rusqlite::Result<(String, Keys, i64)> {
    let keys = Keys {
        account: row.get(1)?,
        phrase: phrase(row, 2)?,
        profile: row.get(5)?,
    };
    Ok((row.get(0)?, keys, row.get(6)?))
}

/// The columns [`device`] reads, in its order.
const DEVICE: &str = "SELECT id, account, name, signing, exchange, enrollment, sealed_key, created_at, last_used_at FROM devices";

fn device(row: &Row<'_>) -> rusqlite::Result<Device> {
    Ok(Device {
        id: row.get(0)?,
        account: row.get(1)?,
        name: row.get(2)?,
        signing: row.get(3)?,
        exchange: row.get(4)?,
        enrollment: row.get(5)?,
        sealed_key: row.get(6)?,
        created_at: row.get(7)?,
        last_used_at: row.get(8)?,
    })
}

fn live_devices(connection: &Connection, account: &str) -> Result<Vec<String>> {
    let mut statement = connection.prepare("SELECT id FROM devices WHERE account = ?1 AND revoked_at IS NULL")?;
    let rows = statement.query_map([account], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn insert_account(transaction: &Transaction<'_>, id: &str, kind: &str, operator: i64, keys: &Keys, at: i64) -> Result<()> {
    transaction.execute(
        "INSERT INTO accounts (id, kind, operator, keys, phrase, phrase_print, locked, profile, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            id,
            kind,
            operator,
            keys.account,
            keys.phrase.as_ref().map(|phrase| &phrase.public),
            keys.phrase.as_ref().map(|phrase| &phrase.print),
            keys.phrase.as_ref().map(|phrase| &phrase.locked),
            keys.profile,
            at
        ],
    )?;
    Ok(())
}

fn insert_device(transaction: &Transaction<'_>, account: &str, device: &NewDevice, token_hash: &str, at: i64) -> Result<()> {
    transaction.execute(
        "INSERT INTO devices (id, account, name, token_hash, signing, exchange, enrollment, created_at, last_used_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
        params![device.id, account, device.name, token_hash, device.signing, device.exchange, device.enrollment, at],
    )?;
    Ok(())
}

fn code_grant(connection: &Connection, hash: &str, at: i64) -> Result<Option<Grant>> {
    let found: Option<(String, bool)> = connection
        .query_row("SELECT kind, operator FROM codes WHERE hash = ?1 AND used_at IS NULL AND expires_at > ?2", params![hash, at], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    Ok(found.and_then(|(kind, operator)| Some(Grant { kind: CodeKind::parse(&kind)?, operator })))
}

fn agents(connection: &Connection) -> Result<Vec<AgentToken>> {
    let mut statement = connection.prepare("SELECT principal, token_hash, read_only, created_at FROM agent_tokens ORDER BY principal")?;
    let rows = statement.query_map([], |row| {
        Ok(AgentToken {
            principal: row.get(0)?,
            token_hash: row.get(1)?,
            read_only: row.get(2)?,
            created_at: row.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// `limit` for SQL, where a negative limit means no limit.
fn limit_of(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(-1)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    const LATER: i64 = i64::MAX / 2;

    fn bytes(text: &str) -> Vec<u8> {
        text.as_bytes().to_vec()
    }

    /// The keys of `name`, whose Recovery Phrase is `phrase`.
    fn keys(name: &str, phrase: &str) -> Keys {
        Keys {
            account: bytes(name),
            phrase: Some(Phrase {
                public: bytes(phrase),
                print: bytes(&format!("print {phrase}")),
                locked: bytes(&format!("{name} locked with {phrase}")),
            }),
            profile: bytes("profile"),
        }
    }

    fn device(id: &str) -> NewDevice {
        NewDevice {
            id: id.into(),
            name: bytes("sealed name"),
            signing: bytes(&format!("signing {id}")),
            exchange: bytes("exchange"),
            enrollment: bytes("enrollment"),
        }
    }

    /// The account `id` with one device of the same name, whose token hash is `token <id>`.
    fn join(control: &mut Control, id: &str, code: Option<&str>) -> Option<Account> {
        let token = format!("token {id}");
        control.create_account(id, &keys(id, &format!("{id}'s words")), code, Some((&device(id), &token))).unwrap()
    }

    fn change(number: i64, keys: Keys, reseal: Option<Reseal>, by_phrase: bool) -> KeyChange {
        KeyChange {
            number,
            signed: bytes(&format!("change {number}")),
            keys,
            reseal,
            by_phrase,
        }
    }

    fn token_of(control: &Control, token: &str) -> Option<String> {
        control.device_by_token(token, DAY).unwrap().map(|(device, _)| device.account)
    }

    fn graph_key(graph: &str, holder: &str, epoch: u32) -> GraphKey {
        GraphKey {
            graph: graph.into(),
            holder: holder.into(),
            epoch,
            sealed: bytes(&format!("{epoch} for {holder}")),
        }
    }

    #[test]
    fn a_setup_code_makes_the_owner_once_and_a_later_one_a_new_owner() {
        let mut control = Control::open_in_memory().unwrap();
        assert!(control.offer_setup_code(Some("setup"), LATER, true).unwrap());
        assert_eq!(control.code("setup").unwrap().map(|grant| grant.kind), Some(CodeKind::Setup));
        let ana = join(&mut control, "ana", Some("setup")).unwrap();
        assert!(ana.operator && control.has_owner().unwrap());
        assert!(join(&mut control, "eve", Some("setup")).is_none(), "it works once");
        assert!(!control.offer_setup_code(Some("setup"), LATER, true).unwrap(), "however often it is offered");

        // The New Owner Takes the Old One's Place; Their Devices and Invites End.
        control.add_code("invite", CodeKind::Invite, false, LATER).unwrap();
        assert!(control.offer_setup_code(Some("other"), LATER, true).unwrap());
        assert_eq!(token_of(&control, "token ana").as_deref(), Some("ana"), "nothing changes until it is used");
        join(&mut control, "kim", Some("other")).unwrap();
        assert_eq!(control.owner().unwrap().unwrap().id, "kim");
        assert!(!control.account("ana").unwrap().unwrap().operator);
        assert_eq!(token_of(&control, "token ana"), None);
        assert_eq!(control.code("invite").unwrap(), None);
    }

    #[test]
    fn a_code_that_ran_out_or_was_withdrawn_grants_nothing() {
        let mut control = Control::open_in_memory().unwrap();
        control.add_code("old", CodeKind::Invite, false, now() - 1).unwrap();
        assert!(join(&mut control, "ana", Some("old")).is_none());
        control.offer_setup_code(Some("setup"), LATER, true).unwrap();
        control.offer_setup_code(None, LATER, true).unwrap();
        assert!(join(&mut control, "ana", Some("setup")).is_none());
        assert_eq!(control.accounts().unwrap(), []);
    }

    #[test]
    fn admins_are_operators_only_while_the_settings_name_them() {
        let mut control = Control::open_in_memory().unwrap();
        join(&mut control, "ana", None).unwrap();
        assert_eq!(control.set_admins(&["ana".into(), "nobody".into()]).unwrap(), ["nobody"]);
        assert!(control.account("ana").unwrap().unwrap().operator && control.is_admin("ana"));
        control.set_admins(&[]).unwrap();
        assert!(!control.account("ana").unwrap().unwrap().operator);
        control.set_operator("ana", true).unwrap();
        assert!(control.account("ana").unwrap().unwrap().operator);
    }

    #[test]
    fn a_token_finds_its_device_until_it_is_revoked_idle_or_its_account_disabled() {
        let mut control = Control::open_in_memory().unwrap();
        for id in ["ana", "kim"] {
            join(&mut control, id, None).unwrap();
        }
        assert_eq!(token_of(&control, "token ana").as_deref(), Some("ana"));
        assert!(control.device_by_token("token ana", -1).unwrap().is_none(), "idle for too long");
        assert_eq!(control.device_for_signer(b"signing ana").unwrap(), Some(("ana".into(), "ana".into(), false)));
        assert!(!control.revoke_device("kim", "ana").unwrap(), "only its own account signs it out");
        assert!(control.revoke_device("ana", "ana").unwrap());
        assert_eq!(token_of(&control, "token ana"), None);
        assert_eq!(control.device_for_signer(b"signing ana").unwrap(), Some(("ana".into(), "ana".into(), true)));
        control.set_disabled("kim", true).unwrap();
        control.set_disabled("kim", false).unwrap();
        assert_eq!(token_of(&control, "token kim"), None, "a disabled account's devices sign in again");
    }

    #[test]
    fn a_code_shown_on_a_device_is_asked_and_answered_once() {
        let mut control = Control::open_in_memory().unwrap();
        for id in ["ana", "eve"] {
            join(&mut control, id, None).unwrap();
        }
        assert!(control.begin_sign_in("request", "WDJB", LATER).unwrap());
        assert!(!control.begin_sign_in("another", "WDJB", LATER).unwrap(), "live letters find one device");
        assert_eq!(control.sign_in("request").unwrap(), SignIn::Waiting);
        assert!(control.ask_sign_in("WDJB", "ana", "ana", b"share").unwrap());
        assert!(!control.ask_sign_in("WDJB", "eve", "eve", b"guess").unwrap());
        assert_eq!(control.sign_in("request").unwrap(), SignIn::Asked { share: bytes("share") });
        assert_eq!(control.sign_in_answer("WDJB", "ana").unwrap(), Some(vec![]));
        assert!(control.answer_sign_in("request", b"answer").unwrap());
        assert!(!control.answer_sign_in("request", b"again").unwrap());
        assert_eq!(control.sign_in_answer("WDJB", "eve").unwrap(), None);
        assert_eq!(control.sign_in_answer("WDJB", "ana").unwrap(), Some(bytes("answer")));
        assert!(!control.decide_sign_in("WDJB", "eve", Some(b"hers")).unwrap());
        assert!(control.decide_sign_in("WDJB", "ana", Some(b"grant")).unwrap());
        let granted = SignIn::Granted {
            account: "ana".into(),
            grant: bytes("grant"),
        };
        assert_eq!(control.sign_in("request").unwrap(), granted);
        control.finish_sign_in("request", "ana", &device("phone"), "token phone").unwrap();
        assert_eq!(token_of(&control, "token phone").as_deref(), Some("ana"));
        assert_eq!(control.sign_in("request").unwrap(), SignIn::Expired);
    }

    #[test]
    fn a_change_with_the_phrase_replaces_the_keys_for_good() {
        let mut control = Control::open_in_memory().unwrap();
        join(&mut control, "ana", None).unwrap();
        control.add_graph("g", "ana").unwrap();
        control.put_graph_keys(0, &[graph_key("g", "ana", 5)]).unwrap();
        assert!(!control.change_keys("ana", &change(2, keys("new", "new words"), None, true), None).unwrap(), "the first change is 1");
        assert!(control.change_keys("ana", &change(1, keys("ana", "new words"), None, true), None).unwrap());
        assert!(!control.is_contested("ana").unwrap());
        assert!(control.account_by_phrase(b"print ana's words").unwrap().is_none());
        assert_eq!(control.account_by_phrase(b"print new words").unwrap().unwrap().2, 1);
        assert_eq!(control.key_changes("ana").unwrap(), [bytes("change 1")]);
        assert_eq!(control.graph_keys("g", "ana", 1).unwrap(), [graph_key("g", "ana", 5)], "the same account key opens it");
        assert_eq!(token_of(&control, "token ana").as_deref(), Some("ana"));
    }

    #[test]
    fn a_new_account_key_without_the_phrase_can_be_taken_back() {
        let mut control = Control::open_in_memory().unwrap();
        join(&mut control, "ana", None).unwrap();
        control.finish_sign_in("", "ana", &device("phone"), "token phone").unwrap();
        control.add_graph("g", "ana").unwrap();
        control.put_graph_keys(0, &[graph_key("g", "ana", 5)]).unwrap();

        // Whoever Has the Phone Keeps Only It, First With New Words and Then With a New Key.
        assert!(control.change_keys("ana", &change(1, keys("ana", "their words"), None, false), None).unwrap());
        assert!(!control.is_contested("ana").unwrap(), "the account key is the same");
        control.put_graph_keys(1, &[graph_key("g", "ana", 6)]).unwrap();
        control.put_pin("g", "ana", 1, b"her pin").unwrap();
        let kept = Reseal {
            devices: vec![DeviceCopy {
                id: "phone".into(),
                name: bytes("Phone"),
                sealed_key: bytes("their key"),
                enrollment: bytes("theirs"),
            }],
            graph_keys: vec![graph_key("g", "ana", 6)],
            pins: vec![("g".into(), bytes("their pin"))],
        };
        assert!(control.change_keys("ana", &change(2, keys("theirs", "their words"), Some(kept), false), None).unwrap());
        assert!(control.is_contested("ana").unwrap());
        assert_eq!((token_of(&control, "token ana"), token_of(&control, "token phone").as_deref()), (None, Some("ana")));

        // The First Words Still Find the Account, Prove Its Owner and Bring Every Graph Key.
        let (account, old, number) = control.account_by_phrase(b"print ana's words").unwrap().unwrap();
        assert_eq!((account.number, old.account, number), (2, bytes("ana"), 0));
        assert_eq!(control.phrases("ana").unwrap(), [bytes("print ana's words"), bytes("print their words")]);
        let epochs: HashSet<u32> = control.account_graph_keys("ana", number).unwrap().iter().map(|key| key.epoch).collect();
        assert_eq!(epochs, HashSet::from([5, 6]));
        assert_eq!(control.pin("g", "ana", 2).unwrap(), Some(bytes("their pin")));
        assert!(control.account_pins("ana", number).unwrap().contains(&("g".into(), bytes("her pin"))));
        let back = change(3, keys("back", "ana's words"), Some(Reseal::default()), true);
        assert!(control.change_keys("ana", &back, Some((&device("laptop"), "token laptop"))).unwrap());
        assert!(!control.is_contested("ana").unwrap());
        assert_eq!((token_of(&control, "token phone"), token_of(&control, "token laptop").as_deref()), (None, Some("ana")));
        assert!(control.account_by_phrase(b"print their words").unwrap().is_none());
    }

    #[test]
    fn deleting_an_account_leaves_nothing_of_it() {
        let mut control = Control::open_in_memory().unwrap();
        for id in ["ana", "kim"] {
            join(&mut control, id, None).unwrap();
        }
        control.set_delete_at("ana", Some(now() - 1)).unwrap();
        assert_eq!(control.accounts_to_delete().unwrap(), ["ana"]);
        control.set_delete_at("kim", Some(LATER)).unwrap();
        control.add_graph("g", "kim").unwrap();
        control.put_graph_keys(0, &[graph_key("g", "ana", 1)]).unwrap();
        control.delete_account("ana").unwrap();
        assert!(control.account("ana").unwrap().is_none() && control.account_graph_keys("ana", 0).unwrap().is_empty());
        assert_eq!(control.account_by_phrase(b"print ana's words").unwrap(), None);
        assert_eq!(control.accounts_to_delete().unwrap(), [""; 0]);
    }

    #[test]
    fn a_login_opens_one_account_and_the_one_before_can_take_it_back() {
        let mut control = Control::open_in_memory().unwrap();
        for id in ["ana", "again"] {
            join(&mut control, id, None).unwrap();
        }
        let who = |plan: &str| Who {
            issuer: "https://login.example".into(),
            subject: "1".into(),
            token: "refresh".into(),
            plan: plan.into(),
        };
        let opens = |control: &Control| control.login("https://login.example", "1").unwrap().unwrap().account;
        let ends = |control: &Control, id: &str| control.account(id).unwrap().unwrap().delete_at.is_some();
        control.set_login(&who("personal"), "ana").unwrap();
        control.set_login(&who("personal"), "again").unwrap();
        assert_eq!((opens(&control).as_str(), ends(&control, "ana"), ends(&control, "again")), ("again", true, false));
        control.set_delete_at("ana", None).unwrap();
        control.take_back_login("ana").unwrap();
        assert_eq!((opens(&control).as_str(), ends(&control, "ana"), ends(&control, "again")), ("ana", false, true));

        // A Plan That Ends Is Remembered Until There Is Another.
        assert_eq!(control.logins_to_check(LATER).unwrap().len(), 1);
        control.renew_login("ana", "next", "").unwrap();
        let ended = control.login_of("ana").unwrap().unwrap();
        assert!(ended.ended_at.is_some() && ended.who.token == "next");
        control.lapse_login("ana").unwrap();
        let lapsed = control.login_of("ana").unwrap().unwrap();
        assert_eq!((lapsed.lapsed, lapsed.ended_at), (true, ended.ended_at));
        assert!(control.logins_to_check(LATER).unwrap().is_empty(), "only the person can log in again");
        control.renew_login("ana", "newer", "personal").unwrap();
        assert_eq!(control.login_of("ana").unwrap().unwrap().ended_at, None);

        // A Device That Logged In Is Let In Only by a Device of Its Account.
        assert!(control.begin_sign_in("request", "WDJB", LATER).unwrap());
        control.want_sign_in("request", "ana").unwrap();
        assert_eq!(control.wanted("ana").unwrap(), ["request"]);
        assert!(control.wanted("again").unwrap().is_empty());
        assert!(!control.ask_sign_in("WDJB", "again", "again", b"share").unwrap());
        assert!(control.ask_sign_in("WDJB", "ana", "ana", b"share").unwrap());
        assert!(control.wanted("ana").unwrap().is_empty());
    }

    #[test]
    fn accounts_nobody_used_are_found_and_people_are_counted_once() {
        let mut control = Control::open_in_memory().unwrap();
        for id in ["ana", "kim"] {
            join(&mut control, id, None).unwrap();
        }
        control.set_operator("kim", true).unwrap();
        assert!(control.unused_accounts(0).unwrap().is_empty());
        assert_eq!(control.unused_accounts(LATER).unwrap(), ["ana"], "whoever runs the server stays");
        for graph in ["one", "two"] {
            control.add_graph(graph, "ana").unwrap();
            let sql = "INSERT INTO members (graph, account, role, added_at) VALUES (?1, 'kim', 'viewer', 0)";
            control.connection.execute(sql, [graph]).unwrap();
        }
        assert_eq!(control.owned_graphs("ana").unwrap(), ["one", "two"]);
        assert_eq!(control.people_on_graphs_of("ana").unwrap(), ["kim"]);
    }

    #[test]
    fn a_database_from_before_logins_is_brought_up_to_date() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("control.db");
        let connection = Connection::open(&path).unwrap();
        connection.execute_batch(SCHEMA).unwrap();
        connection
            .execute_batch(
                "INSERT INTO accounts (id, kind, keys, profile, created_at) VALUES ('local', 'person', x'', x'', 1);
                 INSERT INTO graphs (id, owner, name, created_at, folder, version) VALUES
                     ('kept', 'local', x'', 1, 'kept', 1), ('shared', 'local', x'', 1, '/home/dana/Notes', 3),
                     ('unshared', 'local', x'', 1, '/home/dana/Diary', 0);",
            )
            .unwrap();
        connection.pragma_update(None, "user_version", 7).unwrap();
        drop(connection);
        let mut control = Control::open(&path).unwrap();
        let graphs: Vec<_> = control.all_graphs().unwrap().into_iter().map(|graph| (graph.id, graph.version)).collect();
        assert_eq!(graphs, [("kept".to_owned(), 1), ("shared".to_owned(), 3)], "a graph shared from an app keeps its members");
        join(&mut control, "ana", None).unwrap();
        assert_eq!(control.login_of("ana").unwrap(), None);
        assert_eq!(Control::version_at(&path).unwrap(), Some(VERSION));
    }

    #[test]
    fn an_older_database_is_refused_and_its_agents_can_be_taken_over() {
        let folder = tempfile::tempdir().unwrap();
        let (old, new) = (folder.path().join("old.db"), folder.path().join("control.db"));
        assert_eq!(Control::version_at(&old).unwrap(), None);
        let mut control = Control::open(&old).unwrap();
        let agent = control.set_agent_token("agent:Claude", "hash", true).unwrap();
        control.connection.pragma_update(None, "user_version", OLDEST - 1).unwrap();
        drop(control);
        assert!(matches!(Control::open(&old), Err(crate::Error::NeedsMigration { .. })));
        assert_eq!(Control::version_at(&old).unwrap(), Some(OLDEST - 1));
        let mut control = Control::open(&new).unwrap();
        control.adopt_agents(&old).unwrap();
        assert_eq!(control.agent_tokens().unwrap(), [agent]);
        assert!(control.remove_agent_token("agent:Claude").unwrap());
        assert!(control.agent_tokens().unwrap().is_empty());
        let id = control.server_id().unwrap();
        drop(control);
        assert_eq!(Control::open(&new).unwrap().server_id().unwrap(), id, "it stays the same");
    }
}
