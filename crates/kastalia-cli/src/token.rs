/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A run with a machine's token, such as a CI job. The token in `KASTALIA_TOKEN` signs in to the one
// graph it opens, for this run only: the copy, the login and the keys are gone when the run ends, and
// the app and other commands on the machine never see them.

/* === Imports === */

// Standard Library Imports
use std::path::Path;
use std::time::Duration;

// Third Party Imports
use tempfile::TempDir;

// Local Imports
use crate::auth::device_name;
use crate::servers::{Distant, Servers, end};
use kastalia_engine::sync::{Destination, Replica, ServerAddress, ShareLink, account, reason};
use kastalia_registry::{Server, policy};

/* === Constants === */

/// Where a job finds its token.
pub const VARIABLE: &str = "KASTALIA_TOKEN";

/// How long a run may take to send its last changes, attached files included, before it fails.
const SEND: Duration = Duration::from_secs(600);

/* === Structs === */

/// A login that lasts as long as this command.
pub struct Run {
    pub servers: Servers,
    server: Server,
    address: ServerAddress,

    /// Deleted at the end, so no readable copy stays on the machine.
    _folder: TempDir,
}

/* === Implementations === */

impl Run {
    /// Logs in with the token in the environment, when there is one and `graph` is not a folder or
    /// file on this machine.
    pub async fn from_environment(graph: Option<&Path>) -> Result<Option<Self>, String> {
        let token = std::env::var(VARIABLE).unwrap_or_default();
        if token.trim().is_empty() || graph.is_some_and(Path::exists) {
            return Ok(None);
        }
        Self::begin(&token).await.map(Some).map_err(|error| format!("{VARIABLE}: {error}"))
    }

    async fn begin(token: &str) -> Result<Self, String> {
        let token = ShareLink::parse(token).ok_or("not a token; `kastalia share GRAPH --machine NAME` makes one")?;
        policy::check_server(&token.url)?;
        let address = ServerAddress {
            url: token.url.clone(),
            token: String::new(),
        };
        let signed_in = account::with_token(&address, &token.secret, &device_name()).await.map_err(reason)?;
        let folder = tempfile::Builder::new().prefix("kastalia-").tempdir().map_err(|error| error.to_string())?;
        let servers = Servers::for_one_run(folder.path());
        let server = servers.sign_in(&token.url, "", &signed_in).await?;
        let address = ServerAddress { url: token.url, token: signed_in.token };
        Ok(Self {
            servers,
            server,
            address,
            _folder: folder,
        })
    }

    /// The graph the token opens. `named` only has to agree, so a script says which graph it means.
    pub async fn graph(&self, named: Option<&str>) -> Result<Distant, String> {
        let graph = self.servers.graphs(&self.server).await?.pop();
        let graph = graph.ok_or_else(|| format!("{VARIABLE}: the token opens no graph any more"))?;
        match named {
            Some(named) if !graph.name.eq_ignore_ascii_case(named) && graph.id.to_string() != named => {
                Err(format!("the token in {VARIABLE} opens the graph {}, not {named}", graph.name))
            }
            _ => Ok(graph),
        }
    }

    /// Waits until the server has every change of the graph at `database`: its copy here is about to
    /// be deleted.
    pub async fn send(&self, database: &Path, destinations: &[Destination], replicas: &[Replica]) -> Result<(), String> {
        for (to, replica) in destinations.iter().zip(replicas) {
            let sent = replica.sent(database, to, SEND).await;
            sent.map_err(|reason| format!("some changes did not reach {}, and are lost: {reason}", to.name))?;
        }
        Ok(())
    }

    /// Logs out. A login that cannot be ended ends by itself a day later.
    pub async fn end(&self) {
        if let Err(error) = end(&self.address).await {
            tracing::debug!(error = reason(error), "cannot log out");
        }
    }
}
