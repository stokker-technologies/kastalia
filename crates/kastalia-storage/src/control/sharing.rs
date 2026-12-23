/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Graphs, their members, share links and sealed keys. A graph's owner decides all of it by signing
// a member list, whose signature the caller checks; here the tables follow the list in the same step
// that stores it. Only joining through a link adds someone before the owner's next list names them.

/* === Imports === */

// Standard Library Imports
use std::collections::HashSet;

// Third Party Imports
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

// Local Imports
use super::{Control, Keys, insert_account, limit_of};
use crate::Role;
use crate::error::Result;
use crate::store::now;

/* === Structs === */

/// A graph on the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphRecord {
    pub id: String,
    pub owner: String,

    /// The name, sealed under the graph's key.
    pub name: Vec<u8>,
    pub created_at: i64,

    /// Where the graph's folder is: relative to the graph library, or absolute.
    pub folder: String,

    /// The member list its owner signed, and that list's version; 0 before the first one.
    pub list: Vec<u8>,
    pub version: i64,
}

/// A graph key of one epoch, sealed to an account or a share link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphKey {
    pub graph: String,
    pub holder: String,
    pub epoch: u32,
    pub sealed: Vec<u8>,
}

/// Someone who may open a graph besides its owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub account: String,
    pub role: Role,
    pub added_at: i64,

    /// The link they joined with, while it is open.
    pub link: Option<String>,

    /// Set until the owner's member list names them.
    pub joined: Option<Joined>,

    /// When one of their devices last called the server; `None` when none ever signed in.
    pub last_used_at: Option<i64>,
}

/// What someone who joined through a link left for the graph's owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Joined {
    /// The link that they joined with, even when it is closed by now.
    pub link: String,

    /// That link's public key.
    pub public: Vec<u8>,

    /// The link key's signature over their account.
    pub signature: Vec<u8>,

    /// Their name, sealed under the graph's key.
    pub name: Vec<u8>,
}

/// An open share link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub id: String,
    pub graph: String,
    pub public: Vec<u8>,
    pub role: Role,
    pub created_at: i64,
    pub expires_at: i64,
    pub uses_left: Option<u32>,
}

/// A change of one graph as its owner signed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub graph: String,

    /// The next member list with what it says, or `None` to change only the name.
    pub list: Option<ListedGraph>,

    /// The new name, sealed; `None` leaves it.
    pub name: Option<Vec<u8>>,

    /// Sealed keys for whoever lacks them. Copies the server has already stay as they are.
    pub keys: Vec<GraphKey>,

    /// The public keys of links that are new on the list.
    pub links: Vec<NewLink>,

    /// The machines that are new on the list.
    pub machines: Vec<NewMachine>,

    /// Accounts that joined through a link and stay off the list.
    pub removed: Vec<String>,
}

/// What a signed member list says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedGraph {
    pub signed: Vec<u8>,
    pub version: i64,
    pub epoch: u32,
    pub members: Vec<ListedMember>,
    pub links: Vec<ListedLink>,
}

/// A member as a list names them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedMember {
    pub account: String,
    pub role: Role,
    pub expires_at: Option<i64>,
}

/// A link as a list names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedLink {
    pub id: String,
    pub role: Role,
    pub expires_at: i64,
    pub uses: Option<u32>,
}

/// The public key of a link that is new on a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewLink {
    pub id: String,
    pub public: Vec<u8>,
}

/// A machine that is new on a list. Its account exists for that one graph and ends with its entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewMachine {
    pub account: String,

    /// Its account key's public half.
    pub public: Vec<u8>,

    /// What it trusts about the graph, sealed to it by the owner.
    pub pin: Vec<u8>,
}

/* === Enums === */

/// What came of [`Control::change_graphs`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Changed {
    Done,

    /// One of the graphs does not exist or belongs to someone else.
    NotOwner,

    /// Nothing changed: the members, links or keys are not what the owner's device knew. It reads
    /// them again and retries.
    Stale,
}

/* === Implementations === */

impl Control {
    // --- Graphs ---

    /// Records a graph without a member list, whose folder is `folder`.
    pub fn add_graph(&mut self, id: &str, owner: &str, folder: &str) -> Result<()> {
        self.connection.execute(
            "INSERT INTO graphs (id, owner, name, created_at, folder) VALUES (?1, ?2, x'', ?3, ?4)",
            params![id, owner, now(), folder],
        )?;
        Ok(())
    }

    /// The live graph `id`, whoever owns it.
    pub fn graph(&self, id: &str) -> Result<Option<GraphRecord>> {
        Ok(self.connection.query_row(&format!("{GRAPH} WHERE id = ?1 AND deleted_at IS NULL"), [id], graph).optional()?)
    }

    /// Whether a graph with `id` ever existed, deleted ones included, so an id is never reused.
    pub fn graph_id_taken(&self, id: &str) -> Result<bool> {
        Ok(self.connection.query_row("SELECT EXISTS (SELECT 1 FROM graphs WHERE id = ?1)", [id], |row| row.get(0))?)
    }

    /// Up to `limit` of the live graphs `account` can open, with its role on each, oldest first,
    /// after the graph `after` names by its creation time and id.
    pub fn graphs(&self, account: &str, after: Option<(i64, &str)>, limit: usize) -> Result<Vec<(GraphRecord, Role)>> {
        let mut statement = self.connection.prepare(
            "SELECT * FROM (
                 SELECT id, owner, name, created_at, folder, list, version, deleted_at, 'owner' AS role FROM graphs WHERE owner = ?1
                 UNION ALL
                 SELECT g.id, g.owner, g.name, g.created_at, g.folder, g.list, g.version, g.deleted_at, m.role
                 FROM graphs g JOIN members m ON m.graph = g.id WHERE m.account = ?1 AND (m.expires_at IS NULL OR m.expires_at > ?5)
             )
             WHERE deleted_at IS NULL AND (?2 IS NULL OR (created_at, id) > (?2, ?3))
             ORDER BY created_at, id LIMIT ?4",
        )?;
        let (created_at, id) = after.unzip();
        let rows = statement.query_map(params![account, created_at, id, limit_of(limit), now()], |row| Ok((graph(row)?, role(row, 8)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every live graph.
    pub fn all_graphs(&self) -> Result<Vec<GraphRecord>> {
        self.graphs_where("deleted_at IS NULL")
    }

    /// The deleted graphs, whose folders may still wait to be moved aside.
    pub fn deleted_graphs(&self) -> Result<Vec<GraphRecord>> {
        self.graphs_where("deleted_at IS NOT NULL")
    }

    fn graphs_where(&self, condition: &str) -> Result<Vec<GraphRecord>> {
        let mut statement = self.connection.prepare(&format!("{GRAPH} WHERE {condition} ORDER BY created_at, id"))?;
        let rows = statement.query_map([], graph)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Marks `owner`'s graph `id` deleted; returns whether it was live. Its members, links and keys
    /// go with it.
    pub fn delete_graph(&mut self, owner: &str, id: &str) -> Result<bool> {
        let transaction = self.connection.transaction()?;
        let deleted = transaction.execute(
            "UPDATE graphs SET deleted_at = ?3, name = x'', list = x'' WHERE id = ?1 AND owner = ?2 AND deleted_at IS NULL",
            params![id, owner, now()],
        )? > 0;
        if deleted {
            for table in ["members", "links", "graph_keys", "pins"] {
                transaction.execute(&format!("DELETE FROM {table} WHERE graph = ?1"), [id])?;
            }
            transaction.execute(END_MACHINES, [])?;
        }
        transaction.commit()?;
        Ok(deleted)
    }

    // --- Members ---

    /// `account`'s role on the live graph `graph`: owner, member, or none.
    pub fn role(&self, graph: &str, account: &str) -> Result<Option<Role>> {
        Ok(self
            .connection
            .query_row(
                "SELECT CASE WHEN g.owner = ?2 THEN 'owner' ELSE m.role END FROM graphs g
                 LEFT JOIN members m ON m.graph = g.id AND m.account = ?2 AND (m.expires_at IS NULL OR m.expires_at > ?3)
                 WHERE g.id = ?1 AND g.deleted_at IS NULL",
                params![graph, account, now()],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten()
            .and_then(|role| Role::parse(&role)))
    }

    /// Everyone but its owner who may open `graph`, in the order they were added.
    pub fn members(&self, graph: &str) -> Result<Vec<Member>> {
        let mut statement = self.connection.prepare(
            "SELECT m.account, m.role, m.added_at, m.link, l.id IS NOT NULL, m.joined_with, m.name, m.link_key,
                 (SELECT MAX(last_used_at) FROM devices WHERE account = m.account)
             FROM members m LEFT JOIN links l ON l.id = m.link WHERE m.graph = ?1 ORDER BY m.added_at, m.account",
        )?;
        let rows = statement.query_map([graph], |row| {
            let (link, open): (Option<String>, bool) = (row.get(3)?, row.get(4)?);
            let signature: Option<Vec<u8>> = row.get(5)?;
            Ok(Member {
                account: row.get(0)?,
                role: role(row, 1)?,
                added_at: row.get(2)?,
                joined: match (&link, signature) {
                    (Some(link), Some(signature)) => Some(Joined {
                        link: link.clone(),
                        signature,
                        name: row.get(6)?,
                        public: row.get(7)?,
                    }),
                    _ => None,
                },
                link: link.filter(|_| open),
                last_used_at: row.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Whom the live share link `id` lets in, and to which graph.
    pub fn link(&self, id: &str) -> Result<Option<Link>> {
        open_link(&self.connection, id)
    }

    /// The open share links of `graph`, newest first.
    pub fn links(&self, graph: &str) -> Result<Vec<Link>> {
        let mut statement =
            self.connection.prepare(&format!("{LINK} WHERE graph = ?1 AND expires_at > ?2 ORDER BY created_at DESC, id"))?;
        let rows = statement.query_map(params![graph, now()], link)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Lets `account` in to the graph of the live link `joined` names, whose signature the caller
    /// checked, and returns the graph with their role. The last use of a link deletes it, with the
    /// keys sealed to it, once the newcomer has its own copies in `keys`. Someone who is on the graph
    /// already keeps the better role and spends no use.
    pub fn join(&mut self, account: &str, joined: &Joined) -> Result<Option<(String, Role)>> {
        let had = match open_link(&self.connection, &joined.link)? {
            Some(link) => self.role(&link.graph, account)?.map(|role| (link, role)),
            None => return Ok(None),
        };
        if let Some((link, role)) = had
            && role >= link.role
        {
            return Ok(Some((link.graph, role)));
        }
        let transaction = self.connection.transaction()?;
        let Some(link) = open_link(&transaction, &joined.link)? else { return Ok(None) };
        transaction.execute(
            "INSERT INTO members (graph, account, role, added_at, link, joined_with, name, link_key)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT (graph, account) DO UPDATE SET role = excluded.role, link = excluded.link,
                 joined_with = excluded.joined_with, name = excluded.name, link_key = excluded.link_key",
            params![link.graph, account, link.role.as_str(), now(), link.id, joined.signature, joined.name, link.public],
        )?;
        // The Newcomer Has Read the Link's Keys Already: They Sealed Their Name With Them.
        transaction.execute("UPDATE links SET uses_left = uses_left - 1 WHERE id = ?1 AND uses_left IS NOT NULL", [&link.id])?;
        if transaction.execute("DELETE FROM links WHERE id = ?1 AND uses_left <= 0", [&link.id])? > 0 {
            transaction.execute("DELETE FROM graph_keys WHERE holder = ?1", [&link.id])?;
        }
        transaction.commit()?;
        Ok(Some((link.graph, link.role)))
    }

    /// Applies `owner`'s signed `changes`, all of them or none. Members and links a list leaves out
    /// are gone with their keys, and everyone it names must hold the key it names.
    pub fn change_graphs(&mut self, owner: &str, changes: &[Change]) -> Result<Changed> {
        let transaction = self.connection.transaction()?;
        for change in changes {
            let outcome = apply(&transaction, owner, change)?;
            if outcome != Changed::Done {
                return Ok(outcome);
            }
        }
        transaction.commit()?;
        Ok(Changed::Done)
    }

    /// A mark that changes with whatever a device checks about `graph`: its member list, who joined or
    /// whose access ended since, and the keys of its owner and members.
    pub fn members_mark(&self, graph: &str) -> Result<String> {
        Ok(self.connection.query_row(
            "SELECT g.version || '.' || (SELECT COUNT(*) FROM members WHERE graph = g.id) || '.' ||
                 (SELECT COUNT(*) FROM members WHERE graph = g.id AND joined_with IS NOT NULL) || '.' ||
                 (SELECT COALESCE(SUM(number), 0) FROM accounts
                  WHERE id = g.owner OR id IN (SELECT account FROM members WHERE graph = g.id))
             FROM graphs g WHERE g.id = ?1",
            [graph],
            |row| row.get(0),
        )?)
    }

    // --- Keys ---

    /// The copies of `graph`'s keys sealed to `holder`, oldest epoch first: to the account's keys
    /// after `number` changes, which is 0 for a link.
    pub fn graph_keys(&self, graph: &str, holder: &str, number: i64) -> Result<Vec<GraphKey>> {
        self.keys_where("graph = ?1 AND holder = ?2 AND number = ?3", params![graph, holder, number])
    }

    /// Every copy of a graph key sealed to `account` since its keys had changed `number` times.
    pub fn account_graph_keys(&self, account: &str, number: i64) -> Result<Vec<GraphKey>> {
        self.keys_where("holder = ?1 AND number >= ?2", params![account, number])
    }

    fn keys_where(&self, condition: &str, values: &[&dyn rusqlite::ToSql]) -> Result<Vec<GraphKey>> {
        let mut statement = self
            .connection
            .prepare(&format!("SELECT graph, holder, epoch, sealed FROM graph_keys WHERE {condition} ORDER BY graph, epoch"))?;
        let rows = statement.query_map(values, |row| {
            Ok(GraphKey {
                graph: row.get(0)?,
                holder: row.get(1)?,
                epoch: row.get(2)?,
                sealed: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Keeps copies of graph keys an account sealed to itself; `number` is how often its keys changed.
    /// Copies for a graph it is not on, or newer than its owner's, are left out.
    pub fn put_graph_keys(&mut self, number: i64, keys: &[GraphKey]) -> Result<()> {
        let transaction = self.connection.transaction()?;
        for key in keys {
            insert_own_key(&transaction, key, number)?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// What `account`'s devices sealed to remember about `graph`, its owner and newest list, under its
    /// keys after `number` changes.
    pub fn pin(&self, graph: &str, account: &str, number: i64) -> Result<Option<Vec<u8>>> {
        let query = "SELECT sealed FROM pins WHERE graph = ?1 AND account = ?2 AND number = ?3";
        Ok(self.connection.query_row(query, params![graph, account, number], |row| row.get(0)).optional()?)
    }

    /// Every pin sealed for `account` since its keys had changed `number` times, by graph.
    pub fn account_pins(&self, account: &str, number: i64) -> Result<Vec<(String, Vec<u8>)>> {
        let mut statement =
            self.connection.prepare("SELECT graph, sealed FROM pins WHERE account = ?1 AND number >= ?2 ORDER BY graph, number")?;
        let rows = statement.query_map(params![account, number], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn put_pin(&mut self, graph: &str, account: &str, number: i64, sealed: &[u8]) -> Result<()> {
        insert_pin(&self.connection, graph, account, number, sealed)
    }
}

/* === Private Functions === */

/// Deletes the accounts of machines that are on no graph any more, which signs them out.
pub(super) const END_MACHINES: &str = "DELETE FROM accounts WHERE kind = 'machine' AND id NOT IN (SELECT account FROM members)";

fn apply(transaction: &Transaction<'_>, owner: &str, change: &Change) -> Result<Changed> {
    let graph = &change.graph;
    let version: Option<i64> = transaction
        .query_row("SELECT version FROM graphs WHERE id = ?1 AND owner = ?2 AND deleted_at IS NULL", [graph, owner], |row| row.get(0))
        .optional()?;
    let Some(version) = version else { return Ok(Changed::NotOwner) };
    if let Some(name) = &change.name {
        transaction.execute("UPDATE graphs SET name = ?2 WHERE id = ?1", params![graph, name])?;
    }
    let Some(list) = &change.list else { return Ok(Changed::Done) };
    // Only the Owner's Own Copies Say Which Key Is Newest: Members Choose the Epochs of Theirs.
    let newest: Option<u32> =
        transaction.query_row("SELECT MAX(epoch) FROM graph_keys WHERE graph = ?1 AND holder = ?2", [graph, owner], |row| row.get(0))?;
    if list.version != version + 1 || newest.is_some_and(|newest| list.epoch < newest) {
        return Ok(Changed::Stale);
    }
    transaction.execute("UPDATE graphs SET list = ?2, version = ?3 WHERE id = ?1", params![graph, list.signed, list.version])?;

    // --- Members ---
    let known: Vec<(String, bool, Option<String>)> = transaction
        .prepare("SELECT account, joined_with IS NOT NULL, link FROM members WHERE graph = ?1")?
        .query_map([graph], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let named: HashSet<&str> = list.members.iter().map(|member| member.account.as_str()).collect();
    let open: HashSet<&str> = list.links.iter().map(|link| link.id.as_str()).collect();
    for (account, joined, link) in &known {
        if named.contains(account.as_str()) {
            continue;
        }
        // Someone Who Joined After the Owner Looked Must Not Vanish Unseen, and a Link That Let a
        // Removed Person In Must Not Let Them Back.
        let unseen = *joined && !change.removed.contains(account);
        if unseen || link.as_deref().is_some_and(|link| open.contains(link)) {
            return Ok(Changed::Stale);
        }
        for table in ["members", "pins"] {
            transaction.execute(&format!("DELETE FROM {table} WHERE graph = ?1 AND account = ?2"), [graph, account])?;
        }
        transaction.execute("DELETE FROM graph_keys WHERE graph = ?1 AND holder = ?2", [graph, account])?;
    }
    transaction.execute(END_MACHINES, [])?;
    for machine in &change.machines {
        let taken = "SELECT EXISTS (SELECT 1 FROM accounts WHERE id = ?1)";
        let Some(member) = list.members.iter().find(|member| member.account == machine.account) else { return Ok(Changed::Stale) };
        if transaction.query_row(taken, [&machine.account], |row| row.get::<_, bool>(0))? {
            return Ok(Changed::Stale);
        }
        let keys = Keys {
            account: machine.public.clone(),
            phrase: None,
            profile: Vec::new(),
        };
        insert_account(transaction, &machine.account, "machine", 0, &keys, now())?;
        transaction.execute(
            "INSERT INTO members (graph, account, role, added_at) VALUES (?1, ?2, ?3, ?4)",
            params![graph, machine.account, member.role.as_str(), now()],
        )?;
        insert_pin(transaction, graph, &machine.account, 0, &machine.pin)?;
    }
    for member in &list.members {
        let kept = transaction.execute(
            "UPDATE members SET role = ?3, expires_at = ?4, joined_with = NULL, name = NULL, link_key = NULL WHERE graph = ?1 AND account = ?2",
            params![graph, member.account, member.role.as_str(), member.expires_at],
        )?;
        if kept == 0 {
            return Ok(Changed::Stale);
        }
    }

    // --- Links ---
    let stored: HashSet<String> = transaction
        .prepare("SELECT id FROM links WHERE graph = ?1")?
        .query_map([graph], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for id in stored.iter().filter(|id| !open.contains(id.as_str())) {
        transaction.execute("DELETE FROM links WHERE id = ?1", [id])?;
        transaction.execute("DELETE FROM graph_keys WHERE holder = ?1", [id])?;
    }
    for link in list.links.iter().filter(|link| !stored.contains(&link.id)) {
        // A Link That Is Neither Here nor New Was Used Up Since the Owner Looked.
        let Some(new) = change.links.iter().find(|new| new.id == link.id) else { return Ok(Changed::Stale) };
        transaction.execute(
            "INSERT INTO links (id, graph, public, role, created_at, expires_at, uses_left) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![link.id, graph, new.public, link.role.as_str(), now(), link.expires_at, link.uses],
        )?;
    }

    // --- Keys ---
    let holders: Vec<(String, i64)> = transaction
        .prepare(
            "SELECT id, number FROM accounts WHERE id IN (SELECT owner FROM graphs WHERE id = ?1 UNION SELECT account FROM members WHERE graph = ?1)
             UNION ALL SELECT id, 0 FROM links WHERE graph = ?1",
        )?
        .query_map([graph], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for key in &change.keys {
        let Some((_, number)) = holders.iter().find(|(holder, _)| *holder == key.holder) else { return Ok(Changed::Stale) };
        if key.graph != *graph || key.epoch > list.epoch {
            return Ok(Changed::Stale);
        }
        insert_graph_key(transaction, key, *number)?;
    }
    let mut has_key =
        transaction.prepare("SELECT EXISTS (SELECT 1 FROM graph_keys WHERE graph = ?1 AND holder = ?2 AND number = ?3 AND epoch = ?4)")?;
    for (holder, number) in &holders {
        if !has_key.query_row(params![graph, holder, number, list.epoch], |row| row.get::<_, bool>(0))? {
            return Ok(Changed::Stale);
        }
    }
    Ok(Changed::Done)
}

/// Stores one sealed copy; one that is there already stays, so it cannot be swapped for another.
pub(super) fn insert_graph_key(transaction: &Transaction<'_>, key: &GraphKey, number: i64) -> Result<()> {
    transaction.execute(
        "INSERT INTO graph_keys (graph, holder, number, epoch, sealed) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO NOTHING",
        params![key.graph, key.holder, number, key.epoch, key.sealed],
    )?;
    Ok(())
}

/// Stores a copy an account sealed to itself, unless it is not on the graph or claims a newer key than
/// the graph's owner has.
pub(super) fn insert_own_key(transaction: &Transaction<'_>, key: &GraphKey, number: i64) -> Result<()> {
    transaction.execute(
        "INSERT INTO graph_keys (graph, holder, number, epoch, sealed)
         SELECT ?1, ?2, ?3, ?4, ?5 FROM graphs g WHERE g.id = ?1 AND g.deleted_at IS NULL AND (g.owner = ?2 OR (
             EXISTS (SELECT 1 FROM members WHERE graph = ?1 AND account = ?2)
             AND ?4 <= (SELECT MAX(epoch) FROM graph_keys WHERE graph = ?1 AND holder = g.owner)))
         ON CONFLICT DO NOTHING",
        params![key.graph, key.holder, number, key.epoch, key.sealed],
    )?;
    Ok(())
}

/// Stores a pin of an account that is on the graph.
pub(super) fn insert_pin(connection: &Connection, graph: &str, account: &str, number: i64, sealed: &[u8]) -> Result<()> {
    connection.execute(
        "INSERT INTO pins (graph, account, number, sealed)
         SELECT ?1, ?2, ?3, ?4 FROM graphs g WHERE g.id = ?1 AND g.deleted_at IS NULL
             AND (g.owner = ?2 OR EXISTS (SELECT 1 FROM members WHERE graph = ?1 AND account = ?2))
         ON CONFLICT (graph, account, number) DO UPDATE SET sealed = excluded.sealed",
        params![graph, account, number, sealed],
    )?;
    Ok(())
}

/// The columns [`graph`] reads, in its order.
const GRAPH: &str = "SELECT id, owner, name, created_at, folder, list, version FROM graphs";

fn graph(row: &Row<'_>) -> rusqlite::Result<GraphRecord> {
    Ok(GraphRecord {
        id: row.get(0)?,
        owner: row.get(1)?,
        name: row.get(2)?,
        created_at: row.get(3)?,
        folder: row.get(4)?,
        list: row.get(5)?,
        version: row.get(6)?,
    })
}

/// The columns [`link`] reads, in its order.
const LINK: &str = "SELECT id, graph, public, role, created_at, expires_at, uses_left FROM links";

fn link(row: &Row<'_>) -> rusqlite::Result<Link> {
    Ok(Link {
        id: row.get(0)?,
        graph: row.get(1)?,
        public: row.get(2)?,
        role: role(row, 3)?,
        created_at: row.get(4)?,
        expires_at: row.get(5)?,
        uses_left: row.get(6)?,
    })
}

fn open_link(connection: &Connection, id: &str) -> Result<Option<Link>> {
    Ok(connection.query_row(&format!("{LINK} WHERE id = ?1 AND expires_at > ?2"), params![id, now()], link).optional()?)
}

fn role(row: &Row<'_>, index: usize) -> rusqlite::Result<Role> {
    let text: String = row.get(index)?;
    Role::parse(&text).ok_or_else(|| rusqlite::Error::InvalidColumnType(index, text, rusqlite::types::Type::Text))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::Keys;

    const LATER: i64 = i64::MAX / 2;

    /// A database where Ana owns the graph `g` with the key of epoch 1, and Kim and Eve have
    /// accounts.
    fn shared() -> Control {
        let mut control = Control::open_in_memory().unwrap();
        for id in ["ana", "kim", "eve"] {
            let keys = Keys {
                account: id.as_bytes().to_vec(),
                phrase: None,
                profile: vec![],
            };
            control.create_account(id, &keys, None, None).unwrap();
        }
        control.add_graph("g", "ana", "").unwrap();
        assert_eq!(control.change_graphs("ana", &[next(1, &[], &[], &["ana"])]).unwrap(), Changed::Done);
        control
    }

    /// The list of `version` and as many key epochs, with `members` as editors and `links`, handing
    /// the newest key to `keys`.
    fn next(version: i64, members: &[&str], links: &[&str], keys: &[&str]) -> Change {
        let epoch = u32::try_from(version).unwrap();
        Change {
            graph: "g".into(),
            list: Some(ListedGraph {
                signed: vec![1],
                version,
                epoch,
                members: members
                    .iter()
                    .map(|account| ListedMember {
                        account: (*account).into(),
                        role: Role::Editor,
                        expires_at: None,
                    })
                    .collect(),
                links: links
                    .iter()
                    .map(|id| ListedLink {
                        id: (*id).into(),
                        role: Role::Editor,
                        expires_at: LATER,
                        uses: Some(2),
                    })
                    .collect(),
            }),
            name: None,
            keys: keys.iter().map(|holder| key(holder, epoch)).collect(),
            links: links.iter().map(|id| NewLink { id: (*id).into(), public: vec![2] }).collect(),
            machines: vec![],
            removed: vec![],
        }
    }

    fn key(holder: &str, epoch: u32) -> GraphKey {
        GraphKey {
            graph: "g".into(),
            holder: holder.into(),
            epoch,
            sealed: vec![3],
        }
    }

    fn joined(link: &str) -> Joined {
        Joined {
            link: link.into(),
            public: vec![2],
            signature: vec![4],
            name: vec![5],
        }
    }

    /// `account` joins through `link` with the graph keys up to `epoch`.
    fn join(control: &mut Control, account: &str, link: &str, epoch: u32) -> Option<(String, Role)> {
        let role = control.join(account, &joined(link)).unwrap()?;
        control.put_graph_keys(0, &(1..=epoch).map(|epoch| key(account, epoch)).collect::<Vec<_>>()).unwrap();
        Some(role)
    }

    #[test]
    fn a_link_lets_people_in_until_its_uses_are_spent() {
        let mut control = shared();
        assert_eq!(control.change_graphs("ana", &[next(2, &[], &["l"], &["ana", "l"])]).unwrap(), Changed::Done);
        assert_eq!(control.role("g", "kim").unwrap(), None);
        let mark = control.members_mark("g").unwrap();
        assert_eq!(join(&mut control, "kim", "l", 2), Some(("g".into(), Role::Editor)));
        assert_ne!(control.members_mark("g").unwrap(), mark, "devices look again");
        assert_eq!(join(&mut control, "kim", "l", 2), Some(("g".into(), Role::Editor)));
        assert_eq!(control.link("l").unwrap().unwrap().uses_left, Some(1), "coming twice spends one use");
        assert!(control.members("g").unwrap()[0].joined.is_some(), "until the owner's list names them");
        assert_eq!(control.graphs("kim", None, 10).unwrap().len(), 1);

        // The Last Use Takes the Link and Its Keys Away.
        join(&mut control, "eve", "l", 2).unwrap();
        assert_eq!((control.link("l").unwrap(), control.graph_keys("g", "l", 0).unwrap()), (None, vec![]));
        assert_eq!(control.join("ana", &joined("l")).unwrap(), None);
    }

    #[test]
    fn a_machine_exists_as_long_as_its_entry() {
        let mut control = shared();
        let mut change = next(2, &["robot"], &[], &["ana", "robot"]);
        assert_eq!(control.change_graphs("ana", std::slice::from_ref(&change)).unwrap(), Changed::Stale, "nobody knows it yet");
        change.machines = vec![NewMachine {
            account: "robot".into(),
            public: vec![7],
            pin: vec![8],
        }];
        assert_eq!(control.change_graphs("ana", &[change]).unwrap(), Changed::Done);
        let robot = control.account("robot").unwrap().unwrap();
        assert!(robot.machine && !robot.operator && robot.keys.account == [7]);
        assert_eq!(control.role("g", "robot").unwrap(), Some(Role::Editor));
        assert_eq!(control.pin("g", "robot", 0).unwrap(), Some(vec![8]));
        assert_eq!(control.members("g").unwrap()[0].last_used_at, None, "it never ran");

        // Another Machine Cannot Take the Same Account.
        let mut again = next(3, &["robot"], &[], &["ana", "robot"]);
        again.machines = vec![NewMachine {
            account: "robot".into(),
            public: vec![9],
            pin: vec![8],
        }];
        assert_eq!(control.change_graphs("ana", &[again]).unwrap(), Changed::Stale);

        // Off the List, It Is Gone With Its Keys.
        assert_eq!(control.change_graphs("ana", &[next(3, &[], &[], &["ana"])]).unwrap(), Changed::Done);
        assert_eq!(control.account("robot").unwrap(), None);
        assert_eq!(control.graph_keys("g", "robot", 0).unwrap(), vec![]);
    }

    #[test]
    fn a_list_is_taken_only_when_it_fits_what_the_server_has() {
        let mut control = shared();
        assert_eq!(control.change_graphs("kim", &[next(2, &[], &[], &["kim"])]).unwrap(), Changed::NotOwner);
        control.change_graphs("ana", &[next(2, &[], &["l"], &["ana", "l"])]).unwrap();
        join(&mut control, "kim", "l", 2).unwrap();
        let stale = |control: &mut Control, change: Change| {
            let before = control.members_mark("g").unwrap();
            assert_eq!(control.change_graphs("ana", &[change]).unwrap(), Changed::Stale);
            assert_eq!(control.members_mark("g").unwrap(), before, "nothing changed");
        };
        stale(&mut control, next(2, &["kim"], &[], &["ana", "kim"]));
        stale(&mut control, next(3, &["eve"], &[], &["ana", "eve"]));
        stale(&mut control, next(3, &[], &[], &["ana"]));
        stale(&mut control, next(3, &["kim"], &[], &["ana"]));
        stale(&mut control, next(3, &["kim"], &[], &["ana", "kim", "eve"]));
        let foreign = GraphKey { graph: "other".into(), ..key("kim", 3) };
        let mut change = next(3, &["kim"], &[], &["ana", "kim"]);
        change.keys.push(foreign);
        stale(&mut control, change);

        // Naming Kim With a Key for Everyone Is What It Waits For.
        assert_eq!(control.change_graphs("ana", &[next(3, &["kim"], &[], &["ana", "kim"])]).unwrap(), Changed::Done);
        assert!(control.members("g").unwrap()[0].joined.is_none());
        assert_eq!(control.graph("g").unwrap().unwrap().version, 3);
    }

    #[test]
    fn removing_someone_takes_their_keys_and_the_link_they_came_with() {
        let mut control = shared();
        control.change_graphs("ana", &[next(2, &[], &["l"], &["ana", "l"])]).unwrap();
        join(&mut control, "kim", "l", 2).unwrap();
        control.change_graphs("ana", &[next(3, &["kim"], &["l"], &["ana", "kim", "l"])]).unwrap();
        control.put_pin("g", "kim", 0, b"pin").unwrap();
        let mut keeps_link = next(4, &[], &["l"], &["ana", "l"]);
        keeps_link.removed = vec!["kim".into()];
        assert_eq!(control.change_graphs("ana", &[keeps_link]).unwrap(), Changed::Stale, "it would let them back in");
        assert_eq!(control.change_graphs("ana", &[next(4, &[], &[], &["ana"])]).unwrap(), Changed::Done);
        assert_eq!(control.role("g", "kim").unwrap(), None);
        assert_eq!((control.graph_keys("g", "kim", 0).unwrap(), control.pin("g", "kim", 0).unwrap()), (vec![], None));
        assert_eq!(control.join("kim", &joined("l")).unwrap(), None);
    }

    #[test]
    fn copies_people_seal_to_themselves_cannot_hold_up_the_owner() {
        let mut control = shared();
        control.change_graphs("ana", &[next(2, &[], &["l"], &["ana", "l"])]).unwrap();
        join(&mut control, "kim", "l", 2).unwrap();
        control.put_graph_keys(0, &[key("kim", u32::MAX), key("eve", 1)]).unwrap();
        assert_eq!(control.graph_keys("g", "kim", 0).unwrap().len(), 2, "none newer than the owner's");
        assert!(control.graph_keys("g", "eve", 0).unwrap().is_empty(), "Eve is not on the graph");
        let mut removal = next(3, &[], &[], &["ana"]);
        removal.removed = vec!["kim".into()];
        assert_eq!(control.change_graphs("ana", &[removal]).unwrap(), Changed::Done);
    }

    #[test]
    fn devices_look_again_when_someones_time_is_up() {
        let mut control = shared();
        control.change_graphs("ana", &[next(2, &[], &["l"], &["ana", "l"])]).unwrap();
        join(&mut control, "kim", "l", 2).unwrap();
        control.change_graphs("ana", &[next(3, &["kim"], &[], &["ana", "kim"])]).unwrap();
        let mark = control.members_mark("g").unwrap();
        control.connection.execute("UPDATE members SET expires_at = 1", []).unwrap();
        control.drop_expired().unwrap();
        assert_ne!(control.members_mark("g").unwrap(), mark);
    }

    #[test]
    fn several_graphs_change_together_or_not_at_all() {
        let mut control = shared();
        control.add_graph("h", "kim", "").unwrap();
        let other = Change {
            graph: "h".into(),
            ..next(1, &[], &[], &[])
        };
        assert_eq!(control.change_graphs("ana", &[next(2, &[], &[], &["ana"]), other]).unwrap(), Changed::NotOwner);
        assert_eq!(control.graph("g").unwrap().unwrap().version, 1);
        let renamed = Change {
            list: None,
            name: Some(vec![9]),
            ..next(1, &[], &[], &[])
        };
        assert_eq!(control.change_graphs("ana", &[renamed]).unwrap(), Changed::Done);
        assert_eq!(control.graph("g").unwrap().unwrap().name, [9]);
    }

    #[test]
    fn a_deleted_graph_leaves_only_its_id() {
        let mut control = shared();
        control.change_graphs("ana", &[next(2, &[], &["l"], &["ana", "l"])]).unwrap();
        join(&mut control, "kim", "l", 2).unwrap();
        assert!(!control.delete_graph("kim", "g").unwrap());
        assert!(control.delete_graph("ana", "g").unwrap());
        assert!(control.graph("g").unwrap().is_none() && control.graph_id_taken("g").unwrap());
        assert!(control.graphs("kim", None, 10).unwrap().is_empty() && control.links("g").unwrap().is_empty());
        assert!(control.account_graph_keys("ana", 0).unwrap().is_empty());
        assert_eq!(control.deleted_graphs().unwrap()[0].list, [0; 0]);
    }

    #[test]
    fn lists_page_by_their_order() {
        let mut control = shared();
        for id in ["b", "c", "a"] {
            control.add_graph(id, "ana", "").unwrap();
        }
        control.connection.execute("UPDATE graphs SET created_at = 7 WHERE id <> 'g'", []).unwrap();
        let ids = |after: Option<(i64, &str)>| {
            let page = control.graphs("ana", after, 2).unwrap();
            page.into_iter().map(|(graph, _)| graph.id).collect::<Vec<_>>()
        };
        assert_eq!(ids(None), ["a", "b"]);
        assert_eq!(ids(Some((7, "b"))), ["c", "g"]);
        assert!(control.graphs("kim", None, 2).unwrap().is_empty());
    }
}
