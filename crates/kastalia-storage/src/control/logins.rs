/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Logins at an outside provider: which account each one opens, the plan the provider names for it,
// and the token that asks for the plan again. The server knows a login only by the provider's
// address and the id the provider gives the person.

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use rusqlite::{OptionalExtension, Row, params};

// Local Imports
use super::{Control, DELETE_AFTER};
use crate::error::Result;
use crate::store::now;

/* === Constants === */

/// What version 8 added to version 7.
pub(super) const SCHEMA: &str = "
CREATE TABLE logins (
    issuer TEXT NOT NULL,
    subject TEXT NOT NULL,
    account TEXT NOT NULL UNIQUE REFERENCES accounts (id) ON DELETE CASCADE,
    earlier TEXT REFERENCES accounts (id) ON DELETE SET NULL,
    token TEXT NOT NULL,
    plan TEXT NOT NULL DEFAULT '',
    checked_at INTEGER NOT NULL,
    lapsed INTEGER NOT NULL DEFAULT 0,
    ended_at INTEGER,
    PRIMARY KEY (issuer, subject)
);
ALTER TABLE sign_ins ADD COLUMN wanted TEXT REFERENCES accounts (id) ON DELETE CASCADE;
";

const LOGIN: &str = "SELECT issuer, subject, account, token, plan, checked_at, lapsed, ended_at FROM logins";

/* === Structs === */

/// Who logged in at the provider, and what it says about them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Who {
    pub issuer: String,
    pub subject: String,

    /// Asks the provider again later; empty when it gave none.
    pub token: String,

    /// The plan the provider names; empty without one.
    pub plan: String,
}

/// A login and the account it opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Login {
    pub who: Who,
    pub account: String,
    pub checked_at: i64,

    /// Whether the provider no longer answers for the login, so the person has to log in again.
    pub lapsed: bool,

    /// When the account's last plan ended.
    pub ended_at: Option<i64>,
}

/* === Implementations === */

impl Control {
    /// The login of the person `subject` at `issuer`, once it has an account.
    pub fn login(&self, issuer: &str, subject: &str) -> Result<Option<Login>> {
        let sql = format!("{LOGIN} WHERE issuer = ?1 AND subject = ?2");
        Ok(self.connection.query_row(&sql, [issuer, subject], login).optional()?)
    }

    /// The login that opens `account`.
    pub fn login_of(&self, account: &str) -> Result<Option<Login>> {
        Ok(self.connection.query_row(&format!("{LOGIN} WHERE account = ?1"), [account], login).optional()?)
    }

    /// The logins the provider was last asked about before `before`.
    pub fn logins_to_check(&self, before: i64) -> Result<Vec<Login>> {
        let mut statement = self.connection.prepare(&format!("{LOGIN} WHERE checked_at < ?1 AND lapsed = 0"))?;
        let rows = statement.query_map([before], login)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Makes `who` open `account` from now on. An account it opened before is deleted in
    /// [`DELETE_AFTER`], unless [`Control::take_back_login`] brings it back.
    pub fn set_login(&mut self, who: &Who, account: &str) -> Result<()> {
        let at = now();
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "UPDATE accounts SET delete_at = ?4 WHERE id <> ?3 AND delete_at IS NULL
             AND id = (SELECT account FROM logins WHERE issuer = ?1 AND subject = ?2)",
            params![who.issuer, who.subject, account, at + DELETE_AFTER],
        )?;
        transaction.execute(
            "INSERT INTO logins (issuer, subject, account, token, plan, checked_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (issuer, subject) DO UPDATE SET
                 earlier = account, account = excluded.account, token = excluded.token, plan = excluded.plan,
                 checked_at = excluded.checked_at, lapsed = 0, ended_at = NULL",
            params![who.issuer, who.subject, account, who.token, who.plan, at],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Gives the login that made a new account back to `account`, the one it opened before; the newer
    /// one then waits to be deleted instead.
    pub fn take_back_login(&mut self, account: &str) -> Result<()> {
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "UPDATE accounts SET delete_at = ?2 WHERE delete_at IS NULL AND id = (SELECT account FROM logins WHERE earlier = ?1)",
            params![account, now() + DELETE_AFTER],
        )?;
        transaction.execute("UPDATE logins SET account = earlier, earlier = account WHERE earlier = ?1", [account])?;
        transaction.commit()?;
        Ok(())
    }

    /// Records what the provider says about the login of `account` now: its plan, and the token for
    /// the next time.
    pub fn renew_login(&mut self, account: &str, token: &str, plan: &str) -> Result<()> {
        self.connection.execute(
            "UPDATE logins SET token = ?2, plan = ?3, checked_at = ?4, lapsed = 0,
                 ended_at = CASE WHEN ?3 <> '' THEN NULL WHEN plan <> '' THEN ?4 ELSE ended_at END
             WHERE account = ?1",
            params![account, token, plan, now()],
        )?;
        Ok(())
    }

    /// Records that the provider no longer answers for the login of `account`, which ends its plan.
    pub fn lapse_login(&mut self, account: &str) -> Result<()> {
        self.connection.execute(
            "UPDATE logins SET token = '', plan = '', checked_at = ?2, lapsed = 1,
                 ended_at = CASE WHEN plan <> '' THEN ?2 ELSE ended_at END
             WHERE account = ?1",
            params![account, now()],
        )?;
        Ok(())
    }

    // --- Plans ---

    /// The live graphs `account` owns, oldest first.
    pub fn owned_graphs(&self, account: &str) -> Result<Vec<String>> {
        let mut statement =
            self.connection.prepare("SELECT id FROM graphs WHERE owner = ?1 AND deleted_at IS NULL ORDER BY created_at, id")?;
        let rows = statement.query_map([account], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The people besides `account` who may open a graph it owns. Machines do not count.
    pub fn people_on_graphs_of(&self, account: &str) -> Result<Vec<String>> {
        let mut statement = self.connection.prepare(
            "SELECT DISTINCT m.account FROM members m JOIN graphs g ON g.id = m.graph JOIN accounts a ON a.id = m.account
             WHERE g.owner = ?1 AND g.deleted_at IS NULL AND a.kind = 'person'",
        )?;
        let rows = statement.query_map([account], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The people whose graphs nobody synced since `since`, and who do not run the server.
    pub fn unused_accounts(&self, since: i64) -> Result<Vec<String>> {
        let mut statement = self.connection.prepare(
            "SELECT a.id FROM accounts a WHERE a.kind = 'person' AND a.operator = 0 AND a.created_at < ?1
               AND NOT EXISTS (
                 SELECT 1 FROM devices d WHERE d.last_used_at >= ?1 AND (
                   d.account = a.id
                   OR d.account IN (SELECT m.account FROM members m JOIN graphs g ON g.id = m.graph WHERE g.owner = a.id)))",
        )?;
        let rows = statement.query_map([since], |row| row.get(0))?;
        let unused: Vec<String> = rows.collect::<rusqlite::Result<_>>()?;
        Ok(unused.into_iter().filter(|id| !self.is_admin(id)).collect())
    }

    // --- Sign-ins of a Login ---

    /// Makes the sign-in `request` one for `account` alone, whose login the waiting device showed.
    pub fn want_sign_in(&mut self, request: &str, account: &str) -> Result<()> {
        self.connection.execute("UPDATE sign_ins SET wanted = ?2 WHERE request = ?1", [request, account])?;
        Ok(())
    }

    /// The sign-ins that wait for a device of `account`, whose code nobody typed yet.
    pub fn wanted(&self, account: &str) -> Result<Vec<String>> {
        let sql = "SELECT request FROM sign_ins WHERE wanted = ?1 AND state = 'waiting' AND expires_at > ?2";
        let mut query = self.connection.prepare(sql)?;
        let requests = query.query_map(params![account, now()], |row| row.get(0))?;
        Ok(requests.collect::<rusqlite::Result<_>>()?)
    }
}

/* === Private Functions === */

fn login(row: &Row<'_>) -> rusqlite::Result<Login> {
    Ok(Login {
        who: Who {
            issuer: row.get(0)?,
            subject: row.get(1)?,
            token: row.get(3)?,
            plan: row.get(4)?,
        },
        account: row.get(2)?,
        checked_at: row.get(5)?,
        lapsed: row.get(6)?,
        ended_at: row.get(7)?,
    })
}
