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
// device tokens and codes are stored as their SHA-256, which the caller computes. Graph content
// lives in each graph's own database, never here.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashSet;
use std::path::Path;

// Third Party Imports
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

// Local Imports
use crate::Role;
use crate::error::Result;
use crate::store::now;

/* === Constants === */

/// The `operator` value of an account the owner made an operator; one that a code made has 1.
const MADE_OPERATOR: i64 = 2;

/// The control database's schema version, kept in `user_version`.
pub const VERSION: i64 = 6;

const V1: &str = "
CREATE TABLE accounts (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    email TEXT NOT NULL DEFAULT '',
    operator INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    disabled_at INTEGER
);
CREATE TABLE devices (
    id TEXT PRIMARY KEY,
    account TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL,
    last_used_at INTEGER NOT NULL,
    revoked_at INTEGER
);
CREATE INDEX devices_account ON devices (account);
CREATE TABLE codes (
    hash TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('setup', 'invite', 'pairing')),
    account TEXT REFERENCES accounts (id) ON DELETE CASCADE,
    name TEXT NOT NULL DEFAULT '',
    operator INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    used_at INTEGER
);
CREATE TABLE sign_ins (
    request_hash TEXT PRIMARY KEY,
    user_code TEXT NOT NULL UNIQUE,
    device_name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'approved', 'denied', 'done')),
    account TEXT REFERENCES accounts (id) ON DELETE CASCADE
);
CREATE TABLE graphs (
    id TEXT PRIMARY KEY,
    owner TEXT NOT NULL REFERENCES accounts (id),
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    deleted_at INTEGER
);
CREATE INDEX graphs_owner ON graphs (owner);
CREATE TABLE audit (
    seq INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    account TEXT,
    device TEXT,
    action TEXT NOT NULL,
    detail TEXT NOT NULL DEFAULT ''
);
";

/// Version 2: where each graph lives, who else may open it, and the codes that share it. A graph's
/// folder is relative to the graph library, or absolute; empty means the folder named by its id.
const V2: &str = "
ALTER TABLE graphs ADD COLUMN folder TEXT NOT NULL DEFAULT '';
CREATE TABLE members (
    graph TEXT NOT NULL REFERENCES graphs (id) ON DELETE CASCADE,
    account TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK (role IN ('editor', 'viewer')),
    added_at INTEGER NOT NULL,
    PRIMARY KEY (graph, account)
);
CREATE INDEX members_account ON members (account);
CREATE TABLE shares (
    hash TEXT PRIMARY KEY,
    graph TEXT NOT NULL REFERENCES graphs (id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK (role IN ('editor', 'viewer')),
    created_by TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    uses_left INTEGER
);
";

/// Version 3: agents paired with the app's server over MCP, one bearer token each.
const V3: &str = "
CREATE TABLE agent_tokens (
    principal TEXT PRIMARY KEY,
    token_hash TEXT NOT NULL UNIQUE,
    read_only INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
";

/// Version 4: end-to-end encryption keys. The server keeps only public keys and wrapped secrets:
/// each account's public keys, its account key wrapped once per recovery method, each graph's keys
/// wrapped to each member account, each device's signing key with the account's enrollment, and
/// for a sign-in approved elsewhere the waiting device's request key and the account key the
/// approving device sealed to it.
const V4: &str = "
CREATE TABLE account_public_keys (
    account TEXT PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
    exchange BLOB NOT NULL,
    signing BLOB NOT NULL
);
CREATE TABLE account_keys (
    account TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    method TEXT NOT NULL,
    wrapped BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (account, method)
);
CREATE TABLE graph_keys (
    graph TEXT NOT NULL REFERENCES graphs (id) ON DELETE CASCADE,
    account TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    epoch INTEGER NOT NULL,
    wrapped BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (graph, account, epoch)
);
CREATE TABLE device_keys (
    device TEXT PRIMARY KEY REFERENCES devices (id) ON DELETE CASCADE,
    signing BLOB NOT NULL UNIQUE,
    enrollment BLOB NOT NULL
);
ALTER TABLE sign_ins ADD COLUMN request_key BLOB;
ALTER TABLE sign_ins ADD COLUMN sealed_key BLOB;
";

/// Version 5: the graph keys a share link carries, sealed under the secret in the link, which the
/// server never sees.
const V5: &str = "
ALTER TABLE shares ADD COLUMN sealed_keys BLOB;
";

/// Version 6: which accounts redeemed each share code, so removing someone ends the links that would
/// let them back in. For members from before, every code that could have been theirs counts. Codes
/// that are used up go, and with them the graph keys they carried.
const V6: &str = "
CREATE TABLE share_uses (
    share TEXT NOT NULL REFERENCES shares (hash) ON DELETE CASCADE,
    account TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    PRIMARY KEY (share, account)
);
DELETE FROM shares WHERE uses_left <= 0;
INSERT INTO share_uses (share, account)
    SELECT s.hash, m.account FROM members m JOIN shares s ON s.graph = m.graph
    WHERE s.uses_left IS NULL OR s.created_at <= m.added_at;
";

/* === Structs === */

/// What a share code grants: a role on a graph, and the graph keys its link carries, sealed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareGrant {
    pub graph: String,
    pub role: Role,
    pub sealed_keys: Option<Vec<u8>>,
}

/// An account's public keys, which members use to seal graph keys to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountPublicKeys {
    pub exchange: Vec<u8>,
    pub signing: Vec<u8>,
}

/// A graph key wrapped to one member account for one epoch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrappedGraphKey {
    pub account: String,
    pub epoch: u32,
    pub wrapped: Vec<u8>,
}

/// A graph's next key, sealed to everyone who keeps access once someone is removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rekey {
    pub graph: String,
    pub keys: Vec<WrappedGraphKey>,
}

/// The server's control database.
pub struct Control {
    connection: Connection,

    /// Accounts the server's settings make operators, whatever their record says.
    admins: HashSet<String>,
}

/// A person on the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub email: String,
    pub operator: bool,
    pub created_at: i64,
    pub disabled: bool,
}

/// A signed-in device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub account: String,
    pub name: String,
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

/// What a redeemed code grants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub kind: CodeKind,

    /// The account a pairing code adds a device to, or a setup code recovers; `None` for codes
    /// that create one.
    pub account: Option<String>,

    /// The new account's name, for setup and invite codes.
    pub name: String,
    pub operator: bool,
}

/// One recorded action, such as a device signing in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEntry {
    pub at: i64,
    pub account: Option<String>,
    pub action: String,
    pub detail: String,
}

/// A graph on the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphRecord {
    pub id: String,
    pub owner: String,
    pub name: String,
    pub created_at: i64,

    /// Where the graph's folder is: relative to the graph library, or absolute.
    pub folder: String,
}

/// Someone an owner shares graphs with, across all of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub account: String,
    pub name: String,
    pub email: String,

    /// How many of the owner's graphs they can open, and their best role on any.
    pub graphs: u32,
    pub role: Role,

    /// When the first of those graphs was shared with them.
    pub since: i64,

    /// Whether they operate the server.
    pub operator: bool,
}

/// A share code that still lets people join: what it shares, how and until when. The code itself
/// is never stored, only its hash, which names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Share {
    pub hash: String,
    pub graph: String,
    pub graph_name: String,
    pub role: Role,
    pub created_at: i64,
    pub expires_at: i64,
    pub uses_left: Option<i64>,
}

/// Someone a graph is shared with, other than its owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub account: String,
    pub name: String,
    pub role: Role,
    pub added_at: i64,
}

/* === Enums === */

/// What a one-time code is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeKind {
    /// Creates the first operator, or signs back in to the account it names.
    Setup,

    /// Creates a new account.
    Invite,

    /// Adds a device to an existing account.
    Pairing,
}

/// What came of removing someone from an owner's graphs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Removal {
    Removed {
        /// The graphs they lost.
        graphs: Vec<String>,

        /// How many open share codes ended with them, because they had redeemed them.
        links: usize,
    },

    /// None of the graphs was shared with them.
    NotMember,

    /// Nothing changed: a new key was not sealed to exactly the people who remain, or a newer key
    /// exists already. The caller reads the members and keys again and retries.
    Stale,
}

/// Where a sign-in waiting for approval stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignIn {
    Pending,
    Approved {
        account: String,
        device_name: String,

        /// The account key the approving device sealed to the waiting device's request key.
        sealed_key: Option<Vec<u8>>,
    },
    Denied,

    /// Expired, completed already, or never started.
    Expired,
}

/* === Implementations === */

impl CodeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Setup => "setup",
            Self::Invite => "invite",
            Self::Pairing => "pairing",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "setup" => Self::Setup,
            "invite" => Self::Invite,
            "pairing" => Self::Pairing,
            _ => return None,
        })
    }
}

impl Control {
    /// Opens or creates the control database at `path`, bringing it to [`VERSION`].
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::migrate(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::migrate(Connection::open_in_memory()?)
    }

    fn migrate(mut connection: Connection) -> Result<Self> {
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "FULL")?;
        connection.pragma_update(None, "foreign_keys", true)?;
        // Sealed Keys That Are Deleted Leave the File Too, Not Just the Table.
        connection.pragma_update(None, "secure_delete", true)?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        let found: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if found > VERSION {
            return Err(crate::Error::NeedsMigration { found, supported: VERSION });
        }
        for (version, step) in [(1, V1), (2, V2), (3, V3), (4, V4), (5, V5), (6, V6)] {
            if found < version {
                let transaction = connection.transaction()?;
                transaction.execute_batch(step)?;
                transaction.pragma_update(None, "user_version", version)?;
                transaction.commit()?;
            }
        }
        let mut control = Self { connection, admins: HashSet::new() };
        control.drop_expired()?;
        Ok(control)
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

    /// Records whether an account is an operator; false when there is no such account. One made
    /// here is stored as [`MADE_OPERATOR`], so it never counts as the owner, however old it is.
    pub fn set_operator(&mut self, id: &str, operator: bool) -> Result<bool> {
        let operator = if operator { MADE_OPERATOR } else { 0 };
        Ok(self.connection.execute("UPDATE accounts SET operator = ?2 WHERE id = ?1", params![id, operator])? > 0)
    }

    /// `account` with the rights the settings give it.
    fn with_rights(&self, mut account: Account) -> Account {
        account.operator |= self.admins.contains(&account.id);
        account
    }

    /// The account recovery signs back in to: the first operator on record.
    pub fn owner(&self) -> Result<Option<Account>> {
        Ok(self
            .connection
            .query_row(
                "SELECT id, name, email, operator, created_at, disabled_at IS NOT NULL FROM accounts
                 WHERE operator = 1 ORDER BY created_at, rowid LIMIT 1",
                [],
                account,
            )
            .optional()?)
    }

    /// Takes an account back for its owner: enables it and ends every way in to it that exists
    /// now, so whoever holds a lost device is out. Open invites go too, since any operator's
    /// device could have made one.
    pub fn recover_account(&mut self, id: &str) -> Result<()> {
        let at = now();
        let transaction = self.connection.transaction()?;
        transaction.execute("UPDATE accounts SET disabled_at = NULL WHERE id = ?1", [id])?;
        transaction.execute("UPDATE devices SET revoked_at = ?2 WHERE account = ?1 AND revoked_at IS NULL", params![id, at])?;
        transaction.execute("DELETE FROM codes WHERE used_at IS NULL AND (account = ?1 OR kind = 'invite')", [id])?;
        transaction.execute("DELETE FROM sign_ins WHERE account = ?1", [id])?;
        transaction.commit()?;
        Ok(())
    }

    pub fn create_account(&mut self, id: &str, name: &str, email: &str, operator: bool) -> Result<Account> {
        let created_at = now();
        self.connection.execute(
            "INSERT INTO accounts (id, name, email, operator, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, name, email, operator, created_at],
        )?;
        Ok(Account {
            id: id.to_owned(),
            name: name.to_owned(),
            email: email.to_owned(),
            operator,
            created_at,
            disabled: false,
        })
    }

    pub fn account(&self, id: &str) -> Result<Option<Account>> {
        Ok(self
            .connection
            .query_row("SELECT id, name, email, operator, created_at, disabled_at IS NOT NULL FROM accounts WHERE id = ?1", [id], account)
            .optional()?
            .map(|account| self.with_rights(account)))
    }

    /// Every account, by name.
    pub fn accounts(&self) -> Result<Vec<Account>> {
        let mut statement = self
            .connection
            .prepare("SELECT id, name, email, operator, created_at, disabled_at IS NOT NULL FROM accounts ORDER BY name, id")?;
        let rows = statement.query_map([], account)?;
        Ok(rows.map(|row| row.map(|account| self.with_rights(account))).collect::<rusqlite::Result<_>>()?)
    }

    /// Whether any account operates the server, which ends the setup code's use.
    pub fn has_operator(&self) -> Result<bool> {
        Ok(self.connection.query_row("SELECT EXISTS (SELECT 1 FROM accounts WHERE operator = 1)", [], |row| row.get(0))?)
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

    // --- Codes ---

    /// Stores a one-time code by its hash.
    pub fn add_code(
        &mut self, hash: &str, kind: CodeKind, account: Option<&str>, name: &str, operator: bool, expires_at: i64,
    ) -> Result<()> {
        self.connection.execute(
            "INSERT INTO codes (hash, kind, account, name, operator, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![hash, kind.as_str(), account, name, operator, now(), expires_at],
        )?;
        Ok(())
    }

    /// Makes `hash` the only live setup code, replacing any earlier unused one.
    pub fn replace_setup_code(&mut self, hash: &str, expires_at: i64) -> Result<()> {
        let transaction = self.connection.transaction()?;
        transaction.execute("DELETE FROM codes WHERE kind = 'setup' AND used_at IS NULL", [])?;
        transaction.execute(
            "INSERT INTO codes (hash, kind, account, name, operator, created_at, expires_at) VALUES (?1, 'setup', NULL, '', 1, ?2, ?3)
             ON CONFLICT (hash) DO UPDATE SET used_at = NULL, expires_at = excluded.expires_at",
            params![hash, now(), expires_at],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Makes `hash` the one code that signs back in to the existing account `account`, until
    /// `expires_at`, and returns whether it works. A hash seen before stays as it was, so a code
    /// left in the settings neither works twice nor gains time at a restart. `None` withdraws the
    /// code offered earlier.
    pub fn offer_recovery(&mut self, hash: Option<&str>, account: &str, expires_at: i64) -> Result<bool> {
        let at = now();
        let transaction = self.connection.transaction()?;
        transaction
            .execute("DELETE FROM codes WHERE kind = 'setup' AND used_at IS NULL AND (account IS NULL OR hash IS NOT ?1)", params![hash])?;
        let Some(hash) = hash else {
            transaction.commit()?;
            return Ok(false);
        };
        transaction.execute(
            "INSERT INTO codes (hash, kind, account, name, operator, created_at, expires_at) VALUES (?1, 'setup', ?2, '', 1, ?3, ?4)
             ON CONFLICT (hash) DO NOTHING",
            params![hash, account, at, expires_at],
        )?;
        let live = transaction.query_row(
            "SELECT EXISTS (SELECT 1 FROM codes WHERE hash = ?1 AND kind = 'setup' AND used_at IS NULL AND expires_at > ?2)",
            params![hash, at],
            |row| row.get(0),
        )?;
        transaction.commit()?;
        Ok(live)
    }

    /// Uses up the live code with `hash` and returns what it grants; `None` when there is no
    /// unused, unexpired code with that hash. A setup code that would make the first operator is
    /// spent once any exists; one that names an account recovers it.
    pub fn take_code(&mut self, hash: &str) -> Result<Option<Grant>> {
        let at = now();
        let transaction = self.connection.transaction()?;
        let found = transaction
            .query_row(
                "SELECT kind, account, name, operator FROM codes WHERE hash = ?1 AND used_at IS NULL AND expires_at > ?2",
                params![hash, at],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?, row.get::<_, String>(2)?, row.get::<_, bool>(3)?)),
            )
            .optional()?;
        let Some((kind, account, name, operator)) = found else { return Ok(None) };
        let Some(kind) = CodeKind::parse(&kind) else { return Ok(None) };
        if kind == CodeKind::Setup && account.is_none() {
            let operator_exists: bool =
                transaction.query_row("SELECT EXISTS (SELECT 1 FROM accounts WHERE operator = 1)", [], |row| row.get(0))?;
            if operator_exists {
                return Ok(None);
            }
        }
        transaction.execute("UPDATE codes SET used_at = ?2 WHERE hash = ?1", params![hash, at])?;
        transaction.commit()?;
        Ok(Some(Grant { kind, account, name, operator }))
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
        let mut statement =
            self.connection.prepare("SELECT principal, token_hash, read_only, created_at FROM agent_tokens ORDER BY principal")?;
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

    /// Forgets the agent `principal`'s token; false when it had none.
    pub fn remove_agent_token(&mut self, principal: &str) -> Result<bool> {
        Ok(self.connection.execute("DELETE FROM agent_tokens WHERE principal = ?1", params![principal])? > 0)
    }

    // --- Devices ---

    /// Signs a device in to `account` with the token whose hash is `token_hash`.
    pub fn add_device(&mut self, id: &str, account: &str, name: &str, token_hash: &str) -> Result<Device> {
        let at = now();
        self.connection.execute(
            "INSERT INTO devices (id, account, name, token_hash, created_at, last_used_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params![id, account, name, token_hash, at],
        )?;
        Ok(Device {
            id: id.to_owned(),
            account: account.to_owned(),
            name: name.to_owned(),
            created_at: at,
            last_used_at: at,
        })
    }

    /// The live device whose token hashes to `token_hash`, with its enabled account. Devices
    /// unused for longer than `idle_ms` no longer count.
    pub fn device_by_token(&self, token_hash: &str, idle_ms: i64) -> Result<Option<(Device, Account)>> {
        Ok(self
            .connection
            .query_row(
                "SELECT d.id, d.account, d.name, d.created_at, d.last_used_at,
                        a.id, a.name, a.email, a.operator, a.created_at, a.disabled_at IS NOT NULL
                 FROM devices d JOIN accounts a ON a.id = d.account
                 WHERE d.token_hash = ?1 AND d.revoked_at IS NULL AND a.disabled_at IS NULL AND d.last_used_at > ?2",
                params![token_hash, now().saturating_sub(idle_ms)],
                |row| {
                    let device = Device {
                        id: row.get(0)?,
                        account: row.get(1)?,
                        name: row.get(2)?,
                        created_at: row.get(3)?,
                        last_used_at: row.get(4)?,
                    };
                    let account = Account {
                        id: row.get(5)?,
                        name: row.get(6)?,
                        email: row.get(7)?,
                        operator: row.get(8)?,
                        created_at: row.get(9)?,
                        disabled: row.get(10)?,
                    };
                    Ok((device, account))
                },
            )
            .optional()?
            .map(|(device, account)| (device, self.with_rights(account))))
    }

    /// Records that a device called the server now.
    pub fn touch_device(&mut self, id: &str) -> Result<()> {
        self.connection.execute("UPDATE devices SET last_used_at = ?2 WHERE id = ?1", params![id, now()])?;
        Ok(())
    }

    /// Up to `limit` of the account's signed-in devices, newest first, after the device `after`
    /// names by its creation time and id.
    pub fn devices(&self, account: &str, after: Option<(i64, &str)>, limit: usize) -> Result<Vec<Device>> {
        let mut statement = self.connection.prepare(
            "SELECT id, account, name, created_at, last_used_at FROM devices WHERE account = ?1 AND revoked_at IS NULL
               AND (?2 IS NULL OR created_at < ?2 OR (created_at = ?2 AND id > ?3))
             ORDER BY created_at DESC, id LIMIT ?4",
        )?;
        let (created_at, id) = after.unzip();
        let rows = statement.query_map(params![account, created_at, id, limit_of(limit)], |row| {
            Ok(Device {
                id: row.get(0)?,
                account: row.get(1)?,
                name: row.get(2)?,
                created_at: row.get(3)?,
                last_used_at: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Signs out the account's device `id`; returns whether it was signed in.
    pub fn revoke_device(&mut self, account: &str, id: &str) -> Result<bool> {
        Ok(self.connection.execute(
            "UPDATE devices SET revoked_at = ?3 WHERE id = ?1 AND account = ?2 AND revoked_at IS NULL",
            params![id, account, now()],
        )? > 0)
    }

    // --- Sign-ins Approved Elsewhere ---

    /// Starts a sign-in that a signed-in device approves. `request_key` is the waiting device's
    /// one-time public key, which the approving device seals the account key to.
    pub fn begin_sign_in(
        &mut self, request_hash: &str, user_code: &str, device_name: &str, request_key: Option<&[u8]>, expires_at: i64,
    ) -> Result<()> {
        let at = now();
        self.connection.execute("DELETE FROM sign_ins WHERE expires_at <= ?1", [at])?;
        self.connection.execute(
            "INSERT INTO sign_ins (request_hash, user_code, device_name, request_key, created_at, expires_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![request_hash, user_code, device_name, request_key, at, expires_at],
        )?;
        Ok(())
    }

    /// The name and request key of the live, waiting sign-in showing `user_code`.
    pub fn waiting_sign_in(&self, user_code: &str) -> Result<Option<(String, Option<Vec<u8>>)>> {
        Ok(self
            .connection
            .query_row(
                "SELECT device_name, request_key FROM sign_ins WHERE user_code = ?1 AND state = 'pending' AND expires_at > ?2",
                params![user_code, now()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    /// Approves or denies the waiting sign-in showing `user_code` for `account`; returns the
    /// device's name, or `None` when no live sign-in shows that code.
    /// `sealed_key` is the account key sealed to the waiting device, handed to it once.
    pub fn decide_sign_in(&mut self, user_code: &str, account: &str, approve: bool, sealed_key: Option<&[u8]>) -> Result<Option<String>> {
        let state = if approve { "approved" } else { "denied" };
        let transaction = self.connection.transaction()?;
        let name: Option<String> = transaction
            .query_row(
                "SELECT device_name FROM sign_ins WHERE user_code = ?1 AND state = 'pending' AND expires_at > ?2",
                params![user_code, now()],
                |row| row.get(0),
            )
            .optional()?;
        if name.is_some() {
            let sealed_key = sealed_key.filter(|_| approve);
            transaction.execute(
                "UPDATE sign_ins SET state = ?2, account = ?3, sealed_key = ?4 WHERE user_code = ?1",
                params![user_code, state, account, sealed_key],
            )?;
        }
        transaction.commit()?;
        Ok(name)
    }

    /// Where the sign-in with `request_hash` stands. An approved sign-in is reported once, and is
    /// done after that.
    pub fn complete_sign_in(&mut self, request_hash: &str) -> Result<SignIn> {
        let transaction = self.connection.transaction()?;
        let found = transaction
            .query_row(
                "SELECT state, account, device_name, sealed_key FROM sign_ins WHERE request_hash = ?1 AND expires_at > ?2",
                params![request_hash, now()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<Vec<u8>>>(3)?,
                    ))
                },
            )
            .optional()?;
        let outcome = match found {
            Some((state, ..)) if state == "pending" => SignIn::Pending,
            Some((state, ..)) if state == "denied" => SignIn::Denied,
            Some((state, Some(account), device_name, sealed_key)) if state == "approved" => {
                // The Sealed Key Is Handed Out Once, Like the Approval.
                transaction.execute("UPDATE sign_ins SET state = 'done', sealed_key = NULL WHERE request_hash = ?1", [request_hash])?;
                SignIn::Approved { account, device_name, sealed_key }
            }
            _ => SignIn::Expired,
        };
        transaction.commit()?;
        Ok(outcome)
    }

    // --- Graphs ---

    pub fn add_graph(&mut self, id: &str, owner: &str, name: &str, folder: &str) -> Result<GraphRecord> {
        let created_at = now();
        self.connection.execute(
            "INSERT INTO graphs (id, owner, name, created_at, folder) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, owner, name, created_at, folder],
        )?;
        Ok(GraphRecord {
            id: id.to_owned(),
            owner: owner.to_owned(),
            name: name.to_owned(),
            created_at,
            folder: folder.to_owned(),
        })
    }

    /// The live graph `id`, whoever owns it.
    pub fn graph(&self, id: &str) -> Result<Option<GraphRecord>> {
        Ok(self.connection.query_row(&format!("{GRAPH} WHERE id = ?1 AND deleted_at IS NULL"), [id], graph).optional()?)
    }

    /// Whether a graph with `id` ever existed, deleted ones included, so an id is never reused.
    pub fn graph_id_taken(&self, id: &str) -> Result<bool> {
        Ok(self.connection.query_row("SELECT EXISTS (SELECT 1 FROM graphs WHERE id = ?1)", [id], |row| row.get(0))?)
    }

    /// Up to `limit` of the live graphs `account` can open, with its role on each, or of every live
    /// graph as its owner when `account` is `None`, by name, after the graph `after` names by its
    /// name and id.
    pub fn graphs(&self, account: Option<&str>, after: Option<(&str, &str)>, limit: usize) -> Result<Vec<(GraphRecord, Role)>> {
        let mut statement = self.connection.prepare(
            "SELECT id, owner, name, created_at, folder, role FROM (
                 SELECT g.*, 'owner' AS role FROM graphs g WHERE ?1 IS NULL OR g.owner = ?1
                 UNION ALL
                 SELECT g.*, m.role FROM graphs g JOIN members m ON m.graph = g.id WHERE m.account = ?1
             )
             WHERE deleted_at IS NULL AND (?2 IS NULL OR (name, id) > (?2, ?3))
             ORDER BY name, id LIMIT ?4",
        )?;
        let (name, id) = after.unzip();
        let rows = statement.query_map(params![account, name, id, limit_of(limit)], |row| Ok((graph(row)?, role(row, 5)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The deleted graphs, whose folders may still wait to be moved aside.
    pub fn deleted_graphs(&self) -> Result<Vec<GraphRecord>> {
        let mut statement = self.connection.prepare(&format!("{GRAPH} WHERE deleted_at IS NOT NULL"))?;
        let rows = statement.query_map([], graph)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Marks `owner`'s graph `id` deleted; returns whether it was live. Its members and share codes
    /// go with it.
    pub fn delete_graph(&mut self, owner: &str, id: &str) -> Result<bool> {
        let transaction = self.connection.transaction()?;
        let deleted = transaction
            .execute("UPDATE graphs SET deleted_at = ?3 WHERE id = ?1 AND owner = ?2 AND deleted_at IS NULL", params![id, owner, now()])?
            > 0;
        if deleted {
            transaction.execute("DELETE FROM members WHERE graph = ?1", [id])?;
            transaction.execute("DELETE FROM shares WHERE graph = ?1", [id])?;
        }
        transaction.commit()?;
        Ok(deleted)
    }

    // --- Sharing ---

    /// `account`'s role on the live graph `graph`: owner, member, or none.
    pub fn role(&self, graph: &str, account: &str) -> Result<Option<Role>> {
        Ok(self
            .connection
            .query_row(
                "SELECT CASE WHEN g.owner = ?2 THEN 'owner' ELSE m.role END FROM graphs g
                 LEFT JOIN members m ON m.graph = g.id AND m.account = ?2
                 WHERE g.id = ?1 AND g.deleted_at IS NULL",
                params![graph, account],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten()
            .and_then(|role| Role::parse(&role)))
    }

    /// Stores a code that shares `graph` with `role`, usable `uses` times (any number when `None`)
    /// until `expires_at`, with the graph keys its link carries, sealed. Sharing never hands out
    /// ownership.
    #[expect(clippy::too_many_arguments, reason = "one column each")]
    pub fn add_share(
        &mut self, hash: &str, graph: &str, role: Role, created_by: &str, expires_at: i64, uses: Option<i64>, sealed_keys: Option<&[u8]>,
    ) -> Result<()> {
        self.connection.execute(
            "INSERT INTO shares (hash, graph, role, created_by, created_at, expires_at, uses_left, sealed_keys)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![hash, graph, role.as_str(), created_by, now(), expires_at, uses, sealed_keys],
        )?;
        Ok(())
    }

    /// Deletes the share codes that ran out of time, with the graph keys they carried, and returns
    /// how many there were.
    pub fn drop_expired(&mut self) -> Result<usize> {
        Ok(self.connection.execute("DELETE FROM shares WHERE expires_at <= ?1", [now()])?)
    }

    /// Spends one use of a live share code and returns what it grants. The last use deletes the
    /// code, with the graph keys it carried.
    pub fn take_share(&mut self, hash: &str) -> Result<Option<ShareGrant>> {
        let transaction = self.connection.transaction()?;
        let found: Option<(String, String, Option<Vec<u8>>)> = transaction
            .query_row(
                "SELECT s.graph, s.role, s.sealed_keys FROM shares s JOIN graphs g ON g.id = s.graph
                 WHERE s.hash = ?1 AND s.expires_at > ?2 AND (s.uses_left IS NULL OR s.uses_left > 0) AND g.deleted_at IS NULL",
                params![hash, now()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        if found.is_some() {
            transaction.execute("UPDATE shares SET uses_left = uses_left - 1 WHERE hash = ?1 AND uses_left IS NOT NULL", [hash])?;
            transaction.execute("DELETE FROM shares WHERE hash = ?1 AND uses_left <= 0", [hash])?;
        }
        transaction.commit()?;
        Ok(found.and_then(|(graph, role, sealed_keys)| {
            Some(ShareGrant {
                graph,
                role: Role::parse(&role)?,
                sealed_keys,
            })
        }))
    }

    /// Remembers that `account` redeemed the share code with `hash`, while the code still works for
    /// others, so [`Control::remove`] can end it.
    pub fn record_share_use(&mut self, hash: &str, account: &str) -> Result<()> {
        self.connection.execute(
            "INSERT OR IGNORE INTO share_uses (share, account) SELECT hash, ?2 FROM shares WHERE hash = ?1",
            params![hash, account],
        )?;
        Ok(())
    }

    /// Gives `account` `role` on `graph`, keeping the better role when it has one already. The
    /// owner stays the owner.
    pub fn add_member(&mut self, graph: &str, account: &str, role: Role) -> Result<Role> {
        if let Some(had) = self.role(graph, account)?
            && had >= role
        {
            return Ok(had);
        }
        self.connection.execute(
            "INSERT INTO members (graph, account, role, added_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (graph, account) DO UPDATE SET role = excluded.role",
            params![graph, account, role.as_str(), now()],
        )?;
        Ok(role)
    }

    /// Everyone `graph` is shared with, by name.
    pub fn members(&self, graph: &str) -> Result<Vec<Member>> {
        let mut statement = self.connection.prepare(
            "SELECT m.account, a.name, m.role, m.added_at FROM members m JOIN accounts a ON a.id = m.account
             WHERE m.graph = ?1 ORDER BY a.name, m.account",
        )?;
        let rows = statement.query_map([graph], |row| {
            Ok(Member {
                account: row.get(0)?,
                name: row.get(1)?,
                role: role(row, 2)?,
                added_at: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Stops sharing `owner`'s live graph `graph`, or every one when `None`, with `account`, all in
    /// one step: they lose their role and their copies of the graph keys, the share codes they
    /// redeemed end, and each graph in `rekeys` moves to its new key. Either all of it happens or
    /// none does, so nobody who left stays able to read under the newest key. A graph without a
    /// rekey keeps its key, for a device that cannot open it.
    pub fn remove(&mut self, owner: &str, account: &str, graph: Option<&str>, rekeys: &[Rekey]) -> Result<Removal> {
        let transaction = self.connection.transaction()?;
        let graphs: Vec<String> = transaction
            .prepare(
                "SELECT m.graph FROM members m JOIN graphs g ON g.id = m.graph
                 WHERE m.account = ?1 AND g.owner = ?2 AND g.deleted_at IS NULL AND (?3 IS NULL OR g.id = ?3) ORDER BY m.graph",
            )?
            .query_map(params![account, owner, graph], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if graphs.is_empty() {
            return Ok(Removal::NotMember);
        }
        let mut links = 0;
        for graph in &graphs {
            transaction.execute("DELETE FROM members WHERE graph = ?1 AND account = ?2", params![graph, account])?;
            transaction.execute("DELETE FROM graph_keys WHERE graph = ?1 AND account = ?2", params![graph, account])?;
            links += transaction.execute(
                "DELETE FROM shares WHERE graph = ?1 AND hash IN (SELECT share FROM share_uses WHERE account = ?2)",
                params![graph, account],
            )?;
        }
        let mut moved = HashSet::new();
        for Rekey { graph, keys } in rekeys {
            if !graphs.contains(graph) || !moved.insert(graph) || !fits(&transaction, graph, keys)? {
                return Ok(Removal::Stale);
            }
            insert_graph_keys(&transaction, graph, keys)?;
        }
        transaction.commit()?;
        Ok(Removal::Removed { graphs, links })
    }

    /// Everyone `owner` shares a live graph with, by name, after the person `after` names by name
    /// and account id. `query` keeps only names or emails that contain it, case ignored.
    pub fn people(&self, owner: &str, query: &str, after: Option<(&str, &str)>, limit: usize) -> Result<Vec<Person>> {
        let mut statement = self.connection.prepare(
            "SELECT m.account, a.name, a.email, COUNT(*), MAX(CASE m.role WHEN 'editor' THEN 1 ELSE 0 END), MIN(m.added_at), a.operator
             FROM members m JOIN graphs g ON g.id = m.graph JOIN accounts a ON a.id = m.account
             WHERE g.owner = ?1 AND g.deleted_at IS NULL
               AND (?2 = '' OR a.name LIKE ?2 ESCAPE '\\' OR a.email LIKE ?2 ESCAPE '\\')
               AND (?3 IS NULL OR (a.name, m.account) > (?3, ?4))
             GROUP BY m.account, a.name, a.email, a.operator ORDER BY a.name, m.account LIMIT ?5",
        )?;
        let (name, account) = after.unzip();
        let rows = statement.query_map(params![owner, like(query), name, account, limit_of(limit)], |row| {
            let account: String = row.get(0)?;
            Ok(Person {
                operator: row.get::<_, bool>(6)? || self.admins.contains(&account),
                account,
                name: row.get(1)?,
                email: row.get(2)?,
                graphs: row.get(3)?,
                role: if row.get::<_, i64>(4)? == 1 { Role::Editor } else { Role::Viewer },
                since: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The share codes for `owner`'s live graphs that can still be redeemed, newest first, after the
    /// code `after` names by creation time and hash. `query` keeps only codes whose graph name
    /// contains it, case ignored.
    pub fn shares(&self, owner: &str, query: &str, after: Option<(i64, &str)>, limit: usize) -> Result<Vec<Share>> {
        let mut statement = self.connection.prepare(
            "SELECT s.hash, s.graph, g.name, s.role, s.created_at, s.expires_at, s.uses_left
             FROM shares s JOIN graphs g ON g.id = s.graph
             WHERE g.owner = ?1 AND g.deleted_at IS NULL AND s.expires_at > ?2 AND (s.uses_left IS NULL OR s.uses_left > 0)
               AND (?3 = '' OR g.name LIKE ?3 ESCAPE '\\')
               AND (?4 IS NULL OR s.created_at < ?4 OR (s.created_at = ?4 AND s.hash > ?5))
             ORDER BY s.created_at DESC, s.hash LIMIT ?6",
        )?;
        let (created_at, hash) = after.unzip();
        let rows = statement.query_map(params![owner, now(), like(query), created_at, hash, limit_of(limit)], |row| {
            Ok(Share {
                hash: row.get(0)?,
                graph: row.get(1)?,
                graph_name: row.get(2)?,
                role: role(row, 3)?,
                created_at: row.get(4)?,
                expires_at: row.get(5)?,
                uses_left: row.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Withdraws a share code of one of `owner`'s graphs, by its hash; returns whether it existed.
    pub fn remove_share(&mut self, owner: &str, hash: &str) -> Result<bool> {
        Ok(self
            .connection
            .execute("DELETE FROM shares WHERE hash = ?2 AND graph IN (SELECT id FROM graphs WHERE owner = ?1)", params![owner, hash])?
            > 0)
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

fn account(row: &Row<'_>) -> rusqlite::Result<Account> {
    Ok(Account {
        id: row.get(0)?,
        name: row.get(1)?,
        email: row.get(2)?,
        operator: row.get(3)?,
        created_at: row.get(4)?,
        disabled: row.get(5)?,
    })
}

/// The columns [`graph`] reads, in its order.
const GRAPH: &str = "SELECT id, owner, name, created_at, folder FROM graphs";

fn graph(row: &Row<'_>) -> rusqlite::Result<GraphRecord> {
    Ok(GraphRecord {
        id: row.get(0)?,
        owner: row.get(1)?,
        name: row.get(2)?,
        created_at: row.get(3)?,
        folder: row.get(4)?,
    })
}

fn insert_graph_keys(transaction: &Transaction<'_>, graph: &str, keys: &[WrappedGraphKey]) -> Result<()> {
    for key in keys {
        transaction.execute(
            "INSERT INTO graph_keys (graph, account, epoch, wrapped, created_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (graph, account, epoch) DO NOTHING",
            params![graph, key.account, key.epoch, key.wrapped, now()],
        )?;
    }
    Ok(())
}

/// Whether `keys` is one new key for `graph`, above every epoch it has, with a copy for exactly
/// the owner and members who have public keys.
fn fits(transaction: &Transaction<'_>, graph: &str, keys: &[WrappedGraphKey]) -> Result<bool> {
    let newest: Option<u32> = transaction.query_row("SELECT MAX(epoch) FROM graph_keys WHERE graph = ?1", [graph], |row| row.get(0))?;
    let Some(epoch) = keys.first().map(|key| key.epoch).filter(|epoch| newest.is_none_or(|newest| *epoch > newest)) else {
        return Ok(false);
    };
    let remain: HashSet<String> = transaction
        .prepare(
            "SELECT k.account FROM account_public_keys k
             WHERE k.account IN (SELECT owner FROM graphs WHERE id = ?1 UNION SELECT account FROM members WHERE graph = ?1)",
        )?
        .query_map([graph], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let sealed: HashSet<String> = keys.iter().map(|key| key.account.clone()).collect();
    Ok(keys.iter().all(|key| key.epoch == epoch) && sealed.len() == keys.len() && sealed == remain)
}

fn role(row: &Row<'_>, index: usize) -> rusqlite::Result<Role> {
    let text: String = row.get(index)?;
    Role::parse(&text).ok_or_else(|| rusqlite::Error::InvalidColumnType(index, text, rusqlite::types::Type::Text))
}

/// End-to-end encryption keys. Nothing here opens a graph: the server stores what devices sealed.
impl Control {
    /// Sets an account's public keys once. Changing them would let the server swap in a key it
    /// controls, so a second, different set is refused.
    pub fn set_account_public_keys(&mut self, account: &str, keys: &AccountPublicKeys) -> Result<bool> {
        let existing = self.account_public_keys(account)?;
        match existing {
            Some(existing) => Ok(existing == *keys),
            None => {
                self.connection.execute(
                    "INSERT INTO account_public_keys (account, exchange, signing) VALUES (?1, ?2, ?3)",
                    params![account, keys.exchange, keys.signing],
                )?;
                Ok(true)
            }
        }
    }

    pub fn account_public_keys(&self, account: &str) -> Result<Option<AccountPublicKeys>> {
        Ok(self
            .connection
            .query_row("SELECT exchange, signing FROM account_public_keys WHERE account = ?1", [account], |row| {
                Ok(AccountPublicKeys {
                    exchange: row.get(0)?,
                    signing: row.get(1)?,
                })
            })
            .optional()?)
    }

    /// Stores the account key wrapped for one recovery method, replacing that method's earlier copy.
    pub fn put_account_key(&mut self, account: &str, method: &str, wrapped: &[u8]) -> Result<()> {
        self.connection.execute(
            "INSERT INTO account_keys (account, method, wrapped, created_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (account, method) DO UPDATE SET wrapped = excluded.wrapped, created_at = excluded.created_at",
            params![account, method, wrapped, now()],
        )?;
        Ok(())
    }

    /// The account key's wrapped copies by method.
    pub fn account_keys(&self, account: &str) -> Result<Vec<(String, Vec<u8>)>> {
        let mut statement = self.connection.prepare("SELECT method, wrapped FROM account_keys WHERE account = ?1 ORDER BY method")?;
        let rows = statement.query_map([account], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn delete_account_key(&mut self, account: &str, method: &str) -> Result<bool> {
        Ok(self.connection.execute("DELETE FROM account_keys WHERE account = ?1 AND method = ?2", params![account, method])? > 0)
    }

    /// Stores graph keys wrapped to member accounts. An existing (graph, account, epoch) keeps
    /// its first value, so a later upload cannot replace a key members already use.
    pub fn put_graph_keys(&mut self, graph: &str, keys: &[WrappedGraphKey]) -> Result<()> {
        let transaction = self.connection.transaction()?;
        insert_graph_keys(&transaction, graph, keys)?;
        transaction.commit()?;
        Ok(())
    }

    /// The keys of `graph` wrapped to `account`, every epoch, oldest first.
    pub fn graph_keys(&self, graph: &str, account: &str) -> Result<Vec<WrappedGraphKey>> {
        let mut statement =
            self.connection.prepare("SELECT account, epoch, wrapped FROM graph_keys WHERE graph = ?1 AND account = ?2 ORDER BY epoch")?;
        let rows = statement.query_map(params![graph, account], |row| {
            Ok(WrappedGraphKey {
                account: row.get(0)?,
                epoch: row.get(1)?,
                wrapped: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The public keys of `graph`'s owner and members, by account; accounts without keys are left out.
    pub fn member_keys(&self, graph: &str) -> Result<Vec<(String, AccountPublicKeys)>> {
        let mut statement = self.connection.prepare(
            "SELECT k.account, k.exchange, k.signing FROM account_public_keys k
             WHERE k.account IN (SELECT owner FROM graphs WHERE id = ?1 UNION SELECT account FROM members WHERE graph = ?1)
             ORDER BY k.account",
        )?;
        let rows = statement.query_map([graph], |row| {
            Ok((
                row.get(0)?,
                AccountPublicKeys {
                    exchange: row.get(1)?,
                    signing: row.get(2)?,
                },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The newest epoch of `graph`, if it has keys.
    pub fn graph_epoch(&self, graph: &str) -> Result<Option<u32>> {
        Ok(self.connection.query_row("SELECT MAX(epoch) FROM graph_keys WHERE graph = ?1", [graph], |row| row.get(0))?)
    }

    /// Records a device's signing key with its account's signature over it.
    pub fn enroll_device(&mut self, device: &str, signing: &[u8], enrollment: &[u8]) -> Result<()> {
        self.connection.execute(
            "INSERT INTO device_keys (device, signing, enrollment) VALUES (?1, ?2, ?3)
             ON CONFLICT (device) DO UPDATE SET signing = excluded.signing, enrollment = excluded.enrollment",
            params![device, signing, enrollment],
        )?;
        Ok(())
    }

    /// The account and revocation state of the device that enrolled `signing`.
    pub fn device_for_signer(&self, signing: &[u8]) -> Result<Option<(String, String, bool)>> {
        Ok(self
            .connection
            .query_row(
                "SELECT d.id, d.account, d.revoked_at IS NOT NULL FROM device_keys k JOIN devices d ON d.id = k.device WHERE k.signing = ?1",
                [signing],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?)
    }
}

/* === Tests === */

/// `limit` for SQL, where a negative limit means no limit.
fn limit_of(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(-1)
}

/// A `LIKE` pattern that finds `query` anywhere, its wildcards taken literally; empty for an empty
/// query, which keeps every row.
fn like(query: &str) -> String {
    let query = query.trim();
    if query.is_empty() {
        return String::new();
    }
    let mut pattern = String::from("%");
    for character in query.chars() {
        if matches!(character, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(character);
    }
    pattern.push('%');
    pattern
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;

    #[test]
    fn a_setup_code_makes_the_first_operator_once() {
        let mut control = Control::open_in_memory().unwrap();
        control.add_code("h1", CodeKind::Setup, None, "Operator", true, now() + DAY).unwrap();
        let grant = control.take_code("h1").unwrap().unwrap();
        assert_eq!((grant.kind, grant.operator), (CodeKind::Setup, true));
        assert_eq!(control.take_code("h1").unwrap(), None, "a code is used once");
        control.create_account("a1", "Dana", "", true).unwrap();
        control.add_code("h2", CodeKind::Setup, None, "Operator", true, now() + DAY).unwrap();
        assert_eq!(control.take_code("h2").unwrap(), None, "a setup code is spent once an operator exists");
    }

    #[test]
    fn a_recovery_code_works_once_however_often_it_is_offered() {
        let mut control = Control::open_in_memory().unwrap();
        control.create_account("a", "Dana", "", true).unwrap();
        control.create_account("b", "Ana", "", true).unwrap();
        assert_eq!(control.owner().unwrap().unwrap().id, "a", "the first operator owns the server");
        let later = now() + 60_000;
        assert!(control.offer_recovery(Some("one"), "a", later).unwrap());
        assert!(control.offer_recovery(Some("one"), "a", later).unwrap(), "a restart keeps an unused code");
        let grant = control.take_code("one").unwrap().unwrap();
        assert_eq!((grant.kind, grant.account.as_deref()), (CodeKind::Setup, Some("a")));
        assert!(!control.offer_recovery(Some("one"), "a", later).unwrap(), "a used code stays used");
        assert_eq!(control.take_code("one").unwrap(), None);

        // An Expired Code Gains No Time, and Changing or Removing a Code Withdraws the Last One.
        assert!(!control.offer_recovery(Some("late"), "a", now() - 1).unwrap());
        assert!(!control.offer_recovery(Some("late"), "a", later).unwrap());
        assert!(control.offer_recovery(Some("two"), "a", later).unwrap());
        assert!(control.offer_recovery(Some("three"), "a", later).unwrap());
        assert_eq!(control.take_code("two").unwrap(), None);
        assert!(!control.offer_recovery(None, "a", later).unwrap());
        assert_eq!(control.take_code("three").unwrap(), None);
    }

    #[test]
    fn recovering_an_account_ends_every_other_way_in() {
        let mut control = Control::open_in_memory().unwrap();
        let later = now() + 60_000;
        control.create_account("a", "Dana", "", true).unwrap();
        control.create_account("b", "Ana", "", false).unwrap();
        control.add_device("lost", "a", "Lost", "lost-token").unwrap();
        control.add_device("hers", "b", "Ana's PC", "her-token").unwrap();
        control.add_code("pair", CodeKind::Pairing, Some("a"), "", false, later).unwrap();
        control.add_code("her-pair", CodeKind::Pairing, Some("b"), "", false, later).unwrap();
        control.add_code("invite", CodeKind::Invite, None, "Eve", true, later).unwrap();
        control.set_disabled("a", true).unwrap();
        control.recover_account("a").unwrap();
        assert!(!control.account("a").unwrap().unwrap().disabled);
        assert!(control.device_by_token("lost-token", 60_000).unwrap().is_none());
        assert_eq!(control.take_code("pair").unwrap(), None);
        assert_eq!(control.take_code("invite").unwrap(), None);
        assert!(control.device_by_token("her-token", 60_000).unwrap().is_some(), "other people stay signed in");
        assert!(control.take_code("her-pair").unwrap().is_some());
    }

    #[test]
    fn admins_are_operators_only_while_the_settings_name_them() {
        let mut control = Control::open_in_memory().unwrap();
        control.create_account("a", "Ana", "", false).unwrap();
        control.add_device("d", "a", "PC", "token").unwrap();
        assert_eq!(control.set_admins(&["a".into(), "nobody".into()]).unwrap(), ["nobody"]);
        assert!(control.account("a").unwrap().unwrap().operator);
        assert!(control.accounts().unwrap()[0].operator);
        assert!(control.device_by_token("token", 60_000).unwrap().unwrap().1.operator);
        assert!(!control.has_operator().unwrap(), "the settings make no owner");
        control.set_admins(&[]).unwrap();
        assert!(!control.account("a").unwrap().unwrap().operator);
        assert!(control.set_operator("a", true).unwrap());
        assert!(control.account("a").unwrap().unwrap().operator, "what the record says stays");
        assert!(!control.set_operator("nobody", true).unwrap());
        control.create_account("z", "Dana", "", true).unwrap();
        assert_eq!(control.owner().unwrap().unwrap().id, "z", "an older account made an admin does not own the server");
    }

    #[test]
    fn expired_codes_grant_nothing() {
        let mut control = Control::open_in_memory().unwrap();
        control.add_code("h", CodeKind::Invite, None, "Sam", false, now() - 1).unwrap();
        assert_eq!(control.take_code("h").unwrap(), None);
    }

    #[test]
    fn device_tokens_find_their_account_until_revoked_or_disabled() {
        let mut control = Control::open_in_memory().unwrap();
        control.create_account("a1", "Dana", "", true).unwrap();
        control.add_device("d1", "a1", "Laptop", "t1").unwrap();
        control.add_device("d2", "a1", "Desktop", "t2").unwrap();
        assert_eq!(control.device_by_token("t1", DAY).unwrap().unwrap().1.name, "Dana");
        assert!(control.revoke_device("a1", "d1").unwrap());
        assert!(control.device_by_token("t1", DAY).unwrap().is_none());
        assert_eq!(control.devices("a1", None, usize::MAX).unwrap().len(), 1);
        control.set_disabled("a1", true).unwrap();
        assert!(control.device_by_token("t2", DAY).unwrap().is_none(), "disabling signs every device out");
    }

    #[test]
    fn a_sign_in_is_approved_once() {
        let mut control = Control::open_in_memory().unwrap();
        control.create_account("a1", "Dana", "", false).unwrap();
        control.begin_sign_in("r1", "ABCD-EFGH", "Phone", Some(&[7; 32]), now() + DAY).unwrap();
        assert_eq!(control.complete_sign_in("r1").unwrap(), SignIn::Pending);
        assert_eq!(control.waiting_sign_in("ABCD-EFGH").unwrap(), Some(("Phone".into(), Some(vec![7; 32]))));
        assert_eq!(control.decide_sign_in("ABCD-EFGH", "a1", true, Some(&[8; 48])).unwrap().as_deref(), Some("Phone"));
        assert_eq!(control.waiting_sign_in("ABCD-EFGH").unwrap(), None, "no longer waiting");
        assert_eq!(control.decide_sign_in("ABCD-EFGH", "a1", true, Some(&[8; 48])).unwrap(), None, "decided already");
        assert_eq!(
            control.complete_sign_in("r1").unwrap(),
            SignIn::Approved {
                account: "a1".into(),
                device_name: "Phone".into(),
                sealed_key: Some(vec![8; 48]),
            }
        );
        assert_eq!(control.complete_sign_in("r1").unwrap(), SignIn::Expired, "an approval is handed out once");
    }

    #[test]
    fn lists_page_by_their_order() {
        let mut control = Control::open_in_memory().unwrap();
        control.create_account("a1", "Dana", "", false).unwrap();
        for (id, name) in [("g1", "B"), ("g2", "A"), ("g3", "B"), ("g4", "C")] {
            control.add_graph(id, "a1", name, "").unwrap();
        }
        let first = control.graphs(Some("a1"), None, 2).unwrap();
        assert_eq!(first.iter().map(|(graph, _)| graph.id.as_str()).collect::<Vec<_>>(), ["g2", "g1"]);
        let last = first.last().unwrap();
        let rest = control.graphs(Some("a1"), Some((&last.0.name, &last.0.id)), 10).unwrap();
        assert_eq!(rest.iter().map(|(graph, _)| graph.id.as_str()).collect::<Vec<_>>(), ["g3", "g4"]);
        for id in ["d1", "d2", "d3"] {
            control.add_device(id, "a1", id, id).unwrap();
        }
        let all = control.devices("a1", None, usize::MAX).unwrap();
        let first = control.devices("a1", None, 2).unwrap();
        let next = first.last().map(|device| (device.created_at, device.id.as_str()));
        let rest = control.devices("a1", next, 2).unwrap();
        let paged: Vec<_> = first.iter().chain(&rest).map(|device| device.id.clone()).collect();
        assert_eq!(paged, all.iter().map(|device| device.id.clone()).collect::<Vec<_>>());
    }

    #[test]
    fn graphs_belong_to_their_owner() {
        let mut control = Control::open_in_memory().unwrap();
        control.create_account("a1", "Dana", "", false).unwrap();
        control.create_account("a2", "Sam", "", false).unwrap();
        control.add_graph("g1", "a1", "Notes", "").unwrap();
        control.add_graph("g2", "a2", "Recipes", "").unwrap();
        assert_eq!(control.graphs(Some("a1"), None, usize::MAX).unwrap().len(), 1);
        assert_eq!(control.graphs(None, None, usize::MAX).unwrap().len(), 2);
        assert!(!control.delete_graph("a2", "g1").unwrap(), "only the owner deletes a graph");
        assert!(control.delete_graph("a1", "g1").unwrap());
        assert!(control.graph("g1").unwrap().is_none());
        assert!(control.graph_id_taken("g1").unwrap());
    }

    #[test]
    fn a_share_code_makes_a_member_who_sees_the_graph() {
        let mut control = Control::open_in_memory().unwrap();
        control.create_account("a1", "Dana", "", false).unwrap();
        control.create_account("a2", "Sam", "", false).unwrap();
        control.add_graph("g1", "a1", "Notes", "Notes").unwrap();
        control.add_share("s1", "g1", Role::Viewer, "a1", now() + DAY, Some(1), Some(b"sealed")).unwrap();
        let grant = control.take_share("s1").unwrap().unwrap();
        assert_eq!((grant.graph.as_str(), grant.role, grant.sealed_keys.as_deref()), ("g1", Role::Viewer, Some(&b"sealed"[..])));
        assert_eq!(control.take_share("s1").unwrap(), None, "a single-use code is spent");
        assert_eq!(control.add_member("g1", "a2", Role::Viewer).unwrap(), Role::Viewer);
        assert_eq!(control.add_member("g1", "a2", Role::Editor).unwrap(), Role::Editor, "a better role replaces a worse one");
        assert_eq!(control.add_member("g1", "a2", Role::Viewer).unwrap(), Role::Editor, "and is kept");
        assert_eq!(control.add_member("g1", "a1", Role::Viewer).unwrap(), Role::Owner, "the owner stays the owner");
        assert_eq!(control.role("g1", "a2").unwrap(), Some(Role::Editor));
        let seen = control.graphs(Some("a2"), None, 10).unwrap();
        assert_eq!(seen.iter().map(|(graph, role)| (graph.id.as_str(), *role)).collect::<Vec<_>>(), [("g1", Role::Editor)]);
        assert_eq!(control.members("g1").unwrap().iter().map(|member| member.name.as_str()).collect::<Vec<_>>(), ["Sam"]);
        let removed = Removal::Removed { graphs: vec!["g1".into()], links: 0 };
        assert_eq!(control.remove("a1", "a2", Some("g1"), &[]).unwrap(), removed);
        assert_eq!(control.remove("a1", "a2", Some("g1"), &[]).unwrap(), Removal::NotMember);
        assert_eq!(control.role("g1", "a2").unwrap(), None);
        control.add_share("s2", "g1", Role::Editor, "a1", now() + DAY, None, None).unwrap();
        assert!(control.delete_graph("a1", "g1").unwrap());
        assert_eq!(control.take_share("s2").unwrap(), None, "a deleted graph shares nothing");
        assert_eq!(control.deleted_graphs().unwrap().len(), 1);
    }

    #[test]
    fn an_owner_sees_and_withdraws_their_people_and_share_codes() {
        let mut control = Control::open_in_memory().unwrap();
        for (id, name) in [("a1", "Dana"), ("a2", "Sam"), ("a3", "Kim")] {
            control.create_account(id, name, "", false).unwrap();
        }
        control.add_graph("g1", "a1", "Notes", "Notes").unwrap();
        control.add_graph("g2", "a1", "Work", "Work").unwrap();
        control.add_graph("g3", "a3", "Kim's", "Kims").unwrap();
        control.add_member("g1", "a2", Role::Viewer).unwrap();
        control.add_member("g2", "a2", Role::Editor).unwrap();
        control.add_member("g3", "a2", Role::Editor).unwrap();
        let people = control.people("a1", "", None, usize::MAX).unwrap();
        assert_eq!(people.len(), 1, "only people sharing the owner's graphs: {people:?}");
        assert_eq!((people[0].name.as_str(), people[0].graphs, people[0].role), ("Sam", 2, Role::Editor));
        let removed = Removal::Removed {
            graphs: vec!["g1".into(), "g2".into()],
            links: 0,
        };
        assert_eq!(control.remove("a1", "a2", None, &[]).unwrap(), removed);
        assert!(control.people("a1", "", None, usize::MAX).unwrap().is_empty());
        assert_eq!(control.role("g3", "a2").unwrap(), Some(Role::Editor), "another owner's sharing stays");

        control.add_share("s1", "g1", Role::Viewer, "a1", now() + DAY, Some(1), None).unwrap();
        control.add_share("s2", "g2", Role::Editor, "a1", now() - 1, None, None).unwrap();
        control.add_share("s3", "g3", Role::Editor, "a3", now() + DAY, None, None).unwrap();
        let shares = control.shares("a1", "", None, usize::MAX).unwrap();
        assert_eq!(shares.iter().map(|share| (share.hash.as_str(), share.graph_name.as_str())).collect::<Vec<_>>(), [("s1", "Notes")]);
        assert!(!control.remove_share("a1", "s3").unwrap(), "another owner's code is out of reach");
        assert!(control.remove_share("a1", "s1").unwrap());
        assert_eq!(control.take_share("s1").unwrap(), None, "a withdrawn code shares nothing");
        assert!(control.shares("a1", "", None, usize::MAX).unwrap().is_empty());
    }

    #[test]
    fn removing_someone_ends_their_links_and_moves_the_graph_to_a_new_key_at_once() {
        let mut control = Control::open_in_memory().unwrap();
        for id in ["a1", "a2", "a3"] {
            control.create_account(id, id, "", false).unwrap();
            let keys = AccountPublicKeys {
                exchange: vec![1; 32],
                signing: vec![2; 32],
            };
            control.set_account_public_keys(id, &keys).unwrap();
        }
        control.add_graph("g1", "a1", "Notes", "Notes").unwrap();
        let key = |account: &str, epoch: u32| WrappedGraphKey {
            account: account.into(),
            epoch,
            wrapped: vec![7; 80],
        };
        control.add_share("theirs", "g1", Role::Editor, "a1", now() + DAY, None, Some(b"sealed")).unwrap();
        control.add_share("other", "g1", Role::Editor, "a1", now() + DAY, None, Some(b"sealed")).unwrap();
        for (account, share) in [("a2", "theirs"), ("a3", "other")] {
            control.take_share(share).unwrap().unwrap();
            control.record_share_use(share, account).unwrap();
            control.add_member("g1", account, Role::Editor).unwrap();
        }
        control.put_graph_keys("g1", &[key("a1", 5), key("a2", 5), key("a3", 5)]).unwrap();

        // A Key That Misses Someone, Still Reaches Them or Is Not New Changes Nothing.
        let rekey = |keys: Vec<WrappedGraphKey>| [Rekey { graph: "g1".into(), keys }];
        for keys in [
            vec![key("a1", 6)],
            vec![key("a1", 6), key("a2", 6), key("a3", 6)],
            vec![key("a1", 5), key("a3", 5)],
            vec![key("a1", 6), key("a3", 7)],
            vec![],
        ] {
            assert_eq!(control.remove("a1", "a2", Some("g1"), &rekey(keys)).unwrap(), Removal::Stale);
            assert_eq!(control.role("g1", "a2").unwrap(), Some(Role::Editor));
            assert_eq!(control.graph_epoch("g1").unwrap(), Some(5));
        }
        assert_eq!(control.remove("a3", "a2", Some("g1"), &[]).unwrap(), Removal::NotMember, "only the owner removes");

        let removed = control.remove("a1", "a2", Some("g1"), &rekey(vec![key("a1", 6), key("a3", 6)])).unwrap();
        assert_eq!(removed, Removal::Removed { graphs: vec!["g1".into()], links: 1 });
        assert_eq!(control.graph_epoch("g1").unwrap(), Some(6));
        assert!(control.graph_keys("g1", "a2").unwrap().is_empty(), "their copies are gone");
        assert_eq!(control.take_share("theirs").unwrap(), None, "the link they joined with no longer works");
        assert!(control.take_share("other").unwrap().is_some(), "a link only others used still does");
    }

    #[test]
    fn members_from_before_version_6_lose_the_links_that_could_have_been_theirs() {
        let connection = Connection::open_in_memory().unwrap();
        for step in [V1, V2, V3, V4, V5] {
            connection.execute_batch(step).unwrap();
        }
        connection.pragma_update(None, "user_version", 5).unwrap();
        let later = now() + DAY;
        connection
            .execute_batch(&format!(
                "INSERT INTO accounts (id, name, created_at) VALUES ('a1', 'Dana', 1), ('a2', 'Sam', 1);
                 INSERT INTO graphs (id, owner, name, created_at) VALUES ('g1', 'a1', 'Notes', 1);
                 INSERT INTO members (graph, account, role, added_at) VALUES ('g1', 'a2', 'editor', 10);
                 INSERT INTO shares (hash, graph, role, created_by, created_at, expires_at, uses_left, sealed_keys) VALUES
                    ('spent', 'g1', 'editor', 'a1', 5, {later}, 0, x'01'),
                    ('open', 'g1', 'editor', 'a1', 5, {later}, NULL, x'01'),
                    ('newer', 'g1', 'editor', 'a1', 20, {later}, 1, x'01');"
            ))
            .unwrap();
        let mut control = Control::migrate(connection).unwrap();
        assert_eq!(control.take_share("spent").unwrap(), None);
        let removed = Removal::Removed { graphs: vec!["g1".into()], links: 1 };
        assert_eq!(control.remove("a1", "a2", Some("g1"), &[]).unwrap(), removed);
        assert_eq!(control.take_share("open").unwrap(), None, "the link they may have joined with is gone");
        assert!(control.take_share("newer").unwrap().is_some(), "one made for someone else after they joined stays");
    }

    #[test]
    fn a_spent_or_expired_share_code_leaves_no_keys_behind() {
        let mut control = Control::open_in_memory().unwrap();
        control.create_account("a1", "Dana", "", false).unwrap();
        control.add_graph("g1", "a1", "Notes", "Notes").unwrap();
        control.add_share("once", "g1", Role::Viewer, "a1", now() + DAY, Some(1), Some(b"sealed")).unwrap();
        control.add_share("late", "g1", Role::Viewer, "a1", now() - 1, None, Some(b"sealed")).unwrap();
        control.add_share("open", "g1", Role::Viewer, "a1", now() + DAY, Some(2), Some(b"sealed")).unwrap();
        for hash in ["once", "open"] {
            assert_eq!(control.take_share(hash).unwrap().unwrap().sealed_keys.as_deref(), Some(&b"sealed"[..]));
        }
        assert_eq!(control.drop_expired().unwrap(), 1);
        let left: Vec<String> = control
            .connection
            .prepare("SELECT hash FROM shares")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(left, ["open"]);
    }

    #[test]
    fn people_and_share_codes_come_in_searchable_pages() {
        let mut control = Control::open_in_memory().unwrap();
        control.create_account("o", "Owner", "", false).unwrap();
        control.add_graph("g1", "o", "Notes", "Notes").unwrap();
        control.add_graph("g2", "o", "100% Work", "Work").unwrap();
        for (id, name, email) in [("a1", "Dana", "dana@example.org"), ("a2", "Sam", ""), ("a3", "Ana", ""), ("a4", "Dan_", "")] {
            control.create_account(id, name, email, false).unwrap();
            control.add_member("g1", id, Role::Viewer).unwrap();
        }
        let names = |people: Vec<Person>| people.into_iter().map(|person| person.name).collect::<Vec<_>>();
        let first = control.people("o", "", None, 2).unwrap();
        assert_eq!(names(first.clone()), ["Ana", "Dan_"]);
        let last = first.last().map(|person| (person.name.as_str(), person.account.as_str()));
        assert_eq!(names(control.people("o", "", last, 2).unwrap()), ["Dana", "Sam"]);
        assert_eq!(names(control.people("o", "DAN", None, 10).unwrap()), ["Dan_", "Dana"], "case is ignored");
        assert_eq!(names(control.people("o", "dan_", None, 10).unwrap()), ["Dan_"], "an underscore is literal");
        assert_eq!(names(control.people("o", "example.org", None, 10).unwrap()), ["Dana"], "emails match too");

        for (hash, graph) in [("s1", "g1"), ("s2", "g2"), ("s3", "g1")] {
            control.add_share(hash, graph, Role::Viewer, "o", now() + DAY, None, None).unwrap();
        }
        let hashes = |shares: Vec<Share>| shares.into_iter().map(|share| share.hash).collect::<Vec<_>>();
        let first = control.shares("o", "", None, 2).unwrap();
        assert_eq!(first.len(), 2);
        let last = first.last().map(|share| (share.created_at, share.hash.as_str()));
        let rest = control.shares("o", "", last, 2).unwrap();
        let mut all = hashes(first);
        all.extend(hashes(rest));
        all.sort();
        assert_eq!(all, ["s1", "s2", "s3"], "the pages cover every code once");
        assert_eq!(hashes(control.shares("o", "100%", None, 10).unwrap()), ["s2"], "a percent sign is literal");
    }

    #[test]
    fn a_version_1_database_gains_folders_and_members() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("control.db");
        {
            let connection = Connection::open(&path).unwrap();
            connection.execute_batch(V1).unwrap();
            connection.pragma_update(None, "user_version", 1).unwrap();
            connection.execute("INSERT INTO accounts (id, name, created_at) VALUES ('a1', 'Dana', 1)", []).unwrap();
            connection.execute("INSERT INTO graphs (id, owner, name, created_at) VALUES ('g1', 'a1', 'Notes', 1)", []).unwrap();
        }
        let control = Control::open(&path).unwrap();
        let record = control.graph("g1").unwrap().unwrap();
        assert_eq!(record.folder, "", "an older graph keeps the folder named by its id");
        assert_eq!(control.role("g1", "a1").unwrap(), Some(Role::Owner));
    }

    #[test]
    fn an_agent_has_one_token_until_it_is_unpaired() {
        let mut control = Control::open_in_memory().unwrap();
        control.set_agent_token("agent:claude-code", "h1", false).unwrap();
        control.set_agent_token("agent:claude-code", "h2", true).unwrap();
        let tokens = control.agent_tokens().unwrap();
        assert_eq!(tokens.len(), 1, "pairing again replaces the token");
        assert_eq!((tokens[0].token_hash.as_str(), tokens[0].read_only), ("h2", true));
        assert!(control.remove_agent_token("agent:claude-code").unwrap());
        assert!(!control.remove_agent_token("agent:claude-code").unwrap());
        assert!(control.agent_tokens().unwrap().is_empty());
    }

    #[test]
    fn encryption_keys_are_stored_but_never_replaced_silently() {
        let mut control = Control::open_in_memory().unwrap();
        control.create_account("a1", "Dana", "", false).unwrap();
        control.add_device("d1", "a1", "Laptop", "t1").unwrap();
        control.add_graph("g1", "a1", "Notes", "").unwrap();
        let keys = AccountPublicKeys {
            exchange: vec![1; 32],
            signing: vec![2; 32],
        };
        assert!(control.set_account_public_keys("a1", &keys).unwrap());
        assert!(control.set_account_public_keys("a1", &keys).unwrap(), "the same keys again are fine");
        assert!(
            !control
                .set_account_public_keys(
                    "a1",
                    &AccountPublicKeys {
                        exchange: vec![9; 32],
                        signing: vec![2; 32]
                    }
                )
                .unwrap()
        );
        assert_eq!(control.account_public_keys("a1").unwrap(), Some(keys));

        control.put_account_key("a1", "password", b"first").unwrap();
        control.put_account_key("a1", "password", b"second").unwrap();
        control.put_account_key("a1", "kit", b"kit").unwrap();
        assert_eq!(control.account_keys("a1").unwrap(), [("kit".to_owned(), b"kit".to_vec()), ("password".to_owned(), b"second".to_vec())]);
        assert!(control.delete_account_key("a1", "kit").unwrap());

        let wrapped = |epoch, bytes: &[u8]| WrappedGraphKey {
            account: "a1".into(),
            epoch,
            wrapped: bytes.to_vec(),
        };
        control.put_graph_keys("g1", &[wrapped(0, b"k0")]).unwrap();
        control.put_graph_keys("g1", &[wrapped(0, b"evil"), wrapped(1, b"k1")]).unwrap();
        assert_eq!(control.graph_keys("g1", "a1").unwrap(), [wrapped(0, b"k0"), wrapped(1, b"k1")]);
        assert_eq!(control.graph_epoch("g1").unwrap(), Some(1));
        assert_eq!(control.graph_epoch("g2").unwrap(), None);

        control.enroll_device("d1", &[3; 32], &[4; 64]).unwrap();
        assert_eq!(control.device_for_signer(&[3; 32]).unwrap(), Some(("d1".into(), "a1".into(), false)));
        control.revoke_device("a1", "d1").unwrap();
        assert!(control.device_for_signer(&[3; 32]).unwrap().unwrap().2);
    }
}
