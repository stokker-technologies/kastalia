/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Following every server a graph is on, for programs without a window: `kastalia serve` keeps a
// graph in step while it runs, and `kastalia export` catches up once before it reads the graph.

/* === Imports === */

// Standard Library Imports
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

// Third Party Imports
use kastalia_transport::web::ServerAddress;

// Local Imports
use super::account::Identity;
use super::replica::{Replica, ReplicaOptions, Status};
use super::sharing::Pin;
use super::{PRINCIPAL, Role};
use crate::error::{Error, Result};
use crate::host::{Access, Host, Outcome};

/* === Constants === */

/// How often a command that is about to end looks whether its changes went up.
const SENT_EVERY: Duration = Duration::from_millis(100);

/* === Structs === */

/// A server account a graph syncs with.
#[derive(Clone, Debug)]
pub struct Destination {
    pub url: String,
    pub account: String,

    /// This device's token for the account, or `None` when it is signed out. The graph then keeps
    /// what it knows of the server, for when the device signs in again.
    pub token: Option<String>,
    pub identity: Option<Arc<Identity>>,

    /// The server's name, for messages.
    pub name: String,
}

/* === Implementations === */

impl Destination {
    fn address(&self) -> Option<ServerAddress> {
        Some(ServerAddress {
            url: self.url.clone(),
            token: self.token.clone()?,
        })
    }
}

impl Replica {
    /// Waits, at most `limit`, until this device holds everything the server has and has sent all
    /// it may send. The error says what is in the way.
    pub async fn caught_up(&self, limit: Duration) -> std::result::Result<(), String> {
        let (mut stats, mut status) = (self.stats(), self.status());
        let waiting = async {
            loop {
                // A Refusal Stands Until Someone Acts, and an Unreachable Server Is Not Waited Out.
                match &*status.borrow_and_update() {
                    Status::SignIn => return Err("this device is signed out of it; sign in again".to_owned()),
                    Status::Refused { reason } | Status::Waiting { reason, .. } => return Err(reason.clone()),
                    Status::Online { refusal: Some(reason), pending: 0, .. } => return Err(reason.clone()),
                    Status::Connecting | Status::Online { .. } => {}
                }
                if stats.borrow_and_update().synced_at.is_some() {
                    return Ok(());
                }
                let changed = tokio::select! {
                    changed = stats.changed() => changed,
                    changed = status.changed() => changed,
                };
                if changed.is_err() {
                    return Err("the graph was closed".to_owned());
                }
            }
        };
        tokio::time::timeout(limit, waiting).await.unwrap_or_else(|_| Err("it took too long to catch up".to_owned()))
    }

    /// Waits, at most `limit`, until the server has every change of the graph at `database` that it
    /// was sent through `to`, attached files included. The error says why some stayed here.
    pub async fn sent(&self, database: &Path, to: &Destination, limit: Duration) -> std::result::Result<(), String> {
        let status = self.status();
        let sending = async {
            loop {
                let (path, server, account) = (database.to_owned(), to.url.clone(), to.account.clone());
                let unsent = tokio::task::spawn_blocking(move || unsent(&path, &server, &account)).await;
                if unsent.map_err(|error| error.to_string())?.map_err(|error| error.to_string())? == 0 {
                    return Ok(());
                }
                match &*status.borrow() {
                    Status::SignIn => return Err("the server ended this login".to_owned()),
                    Status::Refused { reason } => return Err(reason.clone()),
                    Status::Online { refusal: Some(reason), .. } => return Err(reason.clone()),
                    Status::Online { role: Role::Viewer, .. } => return Err("this login may only read the graph".to_owned()),
                    // Away for a Moment, or Still Sending.
                    Status::Connecting | Status::Online { .. } | Status::Waiting { .. } => {}
                }
                tokio::time::sleep(SENT_EVERY).await;
            }
        };
        let waited = tokio::time::timeout(limit, sending).await;
        waited.unwrap_or_else(|_| {
            Err(match &*self.status().borrow() {
                Status::Waiting { reason, .. } => reason.clone(),
                _ => "it took too long to send them".to_owned(),
            })
        })
    }
}

/* === Public Functions === */

/// What the graph at `database` remembers about its owner and members for the account `account` on
/// `server`; `None` when it never synced there.
pub fn pin_at(database: &Path, server: &str, account: &str) -> Result<Option<Pin>> {
    Ok(kastalia_storage::Log::open(database)?.pin_for(server, account)?.and_then(|pin| Pin::from_bytes(&pin)))
}

/// How many changes of the graph at `database` the account `account` on `server` does not have yet.
pub fn unsent(database: &Path, server: &str, account: &str) -> Result<i64> {
    Ok(kastalia_storage::Log::open(database)?.pending_for(server, account)?)
}

/// Follows every one of `destinations` for the graph `host` owns, whose database is `database`. The
/// answer has one entry per destination, `None` where this device is signed out. A graph this device
/// hosts follows nobody, so its answer is empty.
pub async fn follow_all(host: &Host, database: &Path, destinations: &[Destination]) -> Result<Vec<Option<Replica>>> {
    let entries: Vec<(String, String)> = destinations.iter().map(|to| (to.url.clone(), to.account.clone())).collect();
    let linked = host
        .run(PRINCIPAL.to_owned(), Access::Write, move |graph| {
            let store = graph.workspace_mut()?.store_mut();
            if store.is_hosting() {
                return Ok::<_, Error>(None);
            }
            let entries: Vec<(&str, &str)> = entries.iter().map(|(url, account)| (url.as_str(), account.as_str())).collect();
            Ok(Some((store.graph_id(), store.reconcile_links(&entries)?)))
        })
        .await;
    let linked = match linked {
        Some(Outcome::Ran(linked)) => linked?,
        Some(Outcome::Declined) | None => return Err(Error::Sync("the graph was closed".into())),
    };
    let Some((graph, links)) = linked else { return Ok(Vec::new()) };
    let addresses: Vec<_> = destinations.iter().map(Destination::address).collect();
    let follow = |((to, link), address): ((&Destination, i64), &Option<ServerAddress>)| {
        let server = address.clone()?;
        // The Other Servers May Hold a File This One Lacks.
        let sources = addresses.iter().flatten().filter(|other| other.url != server.url || other.token != server.token).cloned().collect();
        let options = ReplicaOptions {
            check_interval: None,
            graph,
            server,
            link,
            sources,
            database: database.to_path_buf(),
            identity: to.identity.clone(),
        };
        Some(Replica::start(host.clone(), options, &to.name))
    };
    Ok(destinations.iter().zip(links).zip(&addresses).map(follow).collect())
}
