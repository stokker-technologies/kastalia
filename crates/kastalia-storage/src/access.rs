/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Who a hosted graph is shared with: the devices on its access list with their roles, and the
// invites that add them. Both live in the graph's own database, never sync, and hold only a hash
// of each invite's secret.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fmt;

// Third Party Imports
use rusqlite::{OptionalExtension, params};

// Local Imports
use crate::error::Result;
use crate::store::{Store, now};

/* === Structs === */

/// A device the graph is shared with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    /// The device's public key, as text.
    pub key: String,

    /// The name its person chose to show.
    pub name: String,

    pub role: Role,

    /// The invite it joined through.
    pub invite: Option<String>,

    /// When it joined, in Unix milliseconds.
    pub joined_at: i64,
}

/// An invite to a hosted graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invite {
    pub id: String,
    pub role: Role,
    pub created_at: i64,

    /// When it stops working, in Unix milliseconds; `None` never.
    pub expires_at: Option<i64>,

    /// How many more devices can join with it; `None` without a limit.
    pub uses_left: Option<i64>,

    pub revoked: bool,
}

/* === Enums === */

/// What a device may do with a graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    Viewer,
    Editor,
    Owner,
}

/* === Implementations === */

impl Role {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Editor => "editor",
            Self::Owner => "owner",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "viewer" => Self::Viewer,
            "editor" => Self::Editor,
            "owner" => Self::Owner,
            _ => return None,
        })
    }

    /// Whether the role may change the graph.
    pub const fn can_edit(self) -> bool {
        matches!(self, Self::Editor | Self::Owner)
    }
}

impl fmt::Display for Role {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl Store {
    /// Stores a new invite under `id` with the hash of its secret. An owner invite is refused by
    /// the schema: ownership is never handed out by link.
    pub fn create_invite(&mut self, id: &str, secret_hash: &str, role: Role, expires_at: Option<i64>, uses: Option<i64>) -> Result<Invite> {
        let created_at = now();
        self.connection.execute(
            "INSERT INTO invites (id, secret_hash, role, created_at, expires_at, uses_left) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, secret_hash, role.as_str(), created_at, expires_at, uses],
        )?;
        Ok(Invite {
            id: id.to_owned(),
            role,
            created_at,
            expires_at,
            uses_left: uses,
            revoked: false,
        })
    }

    /// Every invite, newest first.
    pub fn invites(&self) -> Result<Vec<Invite>> {
        let mut statement = self.connection.prepare(
            "SELECT id, role, created_at, expires_at, uses_left, revoked_at IS NOT NULL FROM invites ORDER BY created_at DESC, id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(Invite {
                id: row.get(0)?,
                role: Role::parse(&row.get::<_, String>(1)?).unwrap_or(Role::Viewer),
                created_at: row.get(2)?,
                expires_at: row.get(3)?,
                uses_left: row.get(4)?,
                revoked: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Stops an invite from adding devices, and removes the devices it added.
    pub fn revoke_invite(&mut self, id: &str) -> Result<()> {
        let transaction = self.connection.transaction()?;
        transaction.execute("UPDATE invites SET revoked_at = ?2 WHERE id = ?1 AND revoked_at IS NULL", params![id, now()])?;
        transaction.execute("DELETE FROM peers WHERE invite = ?1 AND role <> 'owner'", [id])?;
        transaction.commit()?;
        Ok(())
    }

    /// Adds the device `key` with the invite's role when `id` names a live invite whose secret
    /// hashes to `secret_hash`, using one of its uses; `None` when it does not. A device already on
    /// the list keeps the higher of its role and the invite's.
    pub fn redeem(&mut self, id: &str, secret_hash: &str, key: &str, name: &str) -> Result<Option<Role>> {
        let at = now();
        let transaction = self.connection.transaction()?;
        let role: Option<String> = transaction
            .query_row(
                "SELECT role FROM invites WHERE id = ?1 AND secret_hash = ?2 AND revoked_at IS NULL
                 AND (expires_at IS NULL OR expires_at > ?3) AND (uses_left IS NULL OR uses_left > 0)",
                params![id, secret_hash, at],
                |row| row.get(0),
            )
            .optional()?;
        let Some(role) = role.as_deref().and_then(Role::parse) else { return Ok(None) };
        let existing: Option<String> =
            transaction.query_row("SELECT role FROM peers WHERE key = ?1", [key], |row| row.get(0)).optional()?;
        let role = existing.as_deref().and_then(Role::parse).map_or(role, |existing| existing.max(role));
        transaction.execute("UPDATE invites SET uses_left = uses_left - 1 WHERE id = ?1 AND uses_left IS NOT NULL", [id])?;
        transaction.execute(
            "INSERT INTO peers (key, name, role, invite, joined_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (key) DO UPDATE SET name = excluded.name, role = excluded.role",
            params![key, name, role.as_str(), id, at],
        )?;
        transaction.commit()?;
        Ok(Some(role))
    }

    /// Every device on the access list, by name.
    pub fn peers(&self) -> Result<Vec<Peer>> {
        let mut statement = self.connection.prepare("SELECT key, name, role, invite, joined_at FROM peers ORDER BY name, key")?;
        let rows = statement.query_map([], peer)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The device `key` on the access list, if it is there.
    pub fn peer(&self, key: &str) -> Result<Option<Peer>> {
        peer_in(&self.connection, key)
    }

    /// Puts the device `key` on the list with `role`, such as the host's own device as owner.
    pub fn set_peer(&mut self, key: &str, name: &str, role: Role) -> Result<()> {
        self.connection.execute(
            "INSERT INTO peers (key, name, role, invite, joined_at) VALUES (?1, ?2, ?3, NULL, ?4)
             ON CONFLICT (key) DO UPDATE SET name = excluded.name, role = excluded.role",
            params![key, name, role.as_str(), now()],
        )?;
        Ok(())
    }

    /// Takes the device `key` off the list.
    pub fn remove_peer(&mut self, key: &str) -> Result<()> {
        self.connection.execute("DELETE FROM peers WHERE key = ?1", [key])?;
        Ok(())
    }
}

/* === Private Functions === */

pub(crate) fn peer_in(connection: &rusqlite::Connection, key: &str) -> Result<Option<Peer>> {
    Ok(connection.query_row("SELECT key, name, role, invite, joined_at FROM peers WHERE key = ?1", [key], peer).optional()?)
}

fn peer(row: &rusqlite::Row<'_>) -> rusqlite::Result<Peer> {
    Ok(Peer {
        key: row.get(0)?,
        name: row.get(1)?,
        role: Role::parse(&row.get::<_, String>(2)?).unwrap_or(Role::Viewer),
        invite: row.get(3)?,
        joined_at: row.get(4)?,
    })
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invites_grant_their_role_until_used_up_or_revoked() {
        let mut store = Store::open_in_memory().unwrap();
        store.create_invite("a", "hash", Role::Editor, None, Some(1)).unwrap();
        assert_eq!(store.redeem("a", "wrong", "dev1", "Ana").unwrap(), None);
        assert_eq!(store.redeem("a", "hash", "dev1", "Ana").unwrap(), Some(Role::Editor));
        assert_eq!(store.redeem("a", "hash", "dev2", "Bo").unwrap(), None);
        assert_eq!(store.peer("dev1").unwrap().map(|peer| peer.role), Some(Role::Editor));

        store.create_invite("b", "hash", Role::Viewer, Some(now() - 1), None).unwrap();
        assert_eq!(store.redeem("b", "hash", "dev2", "Bo").unwrap(), None);

        store.create_invite("c", "hash", Role::Viewer, None, None).unwrap();
        assert_eq!(store.redeem("c", "hash", "dev1", "Ana").unwrap(), Some(Role::Editor));
        assert_eq!(store.redeem("c", "hash", "dev2", "Bo").unwrap(), Some(Role::Viewer));
        store.revoke_invite("c").unwrap();
        assert_eq!(store.peer("dev2").unwrap(), None);
        assert_eq!(store.peers().unwrap().len(), 1);
        assert!(store.invites().unwrap().iter().any(|invite| invite.id == "c" && invite.revoked));
    }

    #[test]
    fn an_owner_invite_is_refused() {
        let mut store = Store::open_in_memory().unwrap();
        assert!(store.create_invite("x", "hash", Role::Owner, None, None).is_err());
    }
}
