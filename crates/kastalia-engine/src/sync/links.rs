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
use kastalia_protocol::server::v1::{self as server_pb, account_service_client::AccountServiceClient};
use kastalia_transport::web::{ServerAddress, Transport};

// Local Imports
use super::PRINCIPAL;
use super::replica::{Replica, ReplicaOptions, Status};
use super::sealed::{self, Identity};
use crate::error::{Error, Result};
use crate::host::{Access, Host, Outcome};

/* === Type Aliases === */

/// A graph as a server lists it.
pub type ServerGraph = server_pb::Graph;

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
}

/* === Public Functions === */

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

/// Every graph the signed-in account is on, following the server's pages.
pub async fn all_graphs(client: &mut AccountServiceClient<Transport>) -> std::result::Result<Vec<ServerGraph>, tonic::Status> {
    let (mut graphs, mut page_token) = (Vec::new(), String::new());
    loop {
        let request = server_pb::ListGraphsRequest { page_size: 0, page_token };
        let page = client.list_graphs(request).await?.into_inner();
        graphs.extend(page.graphs);
        if page.next_page_token.is_empty() {
            return Ok(graphs);
        }
        page_token = page.next_page_token;
    }
}

/// The graphs the account signed in at `server` is on.
pub async fn graphs_on(server: &ServerAddress) -> Result<Vec<ServerGraph>> {
    all_graphs(&mut sealed::account_client(server)?).await.map_err(sealed::status)
}
