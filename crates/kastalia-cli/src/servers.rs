/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The servers this device is signed in to, for commands: finding a graph on them, copying it here
// and keeping it in step. The sign-in is the app's own, from the graph list and the keychain, so a
// command run by the same person on the same machine needs no setup. Graphs arrive encrypted and are
// opened here; no key is ever sent to a server.

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};
use std::sync::Arc;

// Third Party Imports

// Local Imports
use crate::target::Target;
use kastalia_domain::NodeId;
use kastalia_engine::sync::{Destination, Identity, ServerAddress, graphs_on, join_server};
use kastalia_registry::{
    Auth, FILE, Graph, Keychain, Registry, Remote, Saved, Secrets, Server, config_dir, identity_key, library_dir, policy,
};

/* === Structs === */

/// The signed-in servers, and where a graph copied from one goes.
pub struct Servers {
    list: PathBuf,
    library: PathBuf,
    secrets: Box<dyn Secrets>,
}

/// A graph on a server that has no copy on this device.
#[derive(Clone, Debug)]
pub struct Distant {
    pub name: String,
    pub server: Server,
    id: NodeId,
    address: ServerAddress,
}

/* === Enums === */

/// Where a graph on a server was found.
#[derive(Clone, Debug)]
pub enum Found {
    /// This device has a copy, perhaps under another name.
    Here(Target),
    There(Distant),
}

/* === Implementations === */

impl Servers {
    /// The app's servers, for the person running this command.
    pub fn of_this_device() -> Self {
        Self::at(&config_dir(), library_dir(), Box::new(Keychain::default()))
    }

    fn at(config: &Path, library: PathBuf, secrets: Box<dyn Secrets>) -> Self {
        Self {
            list: config.join(FILE),
            library,
            secrets,
        }
    }

    /// The graph `named` by name or id on the signed-in servers, or only on the one whose name or
    /// address is `on`. `None` when this device is signed in to no server, or none has it.
    pub async fn find(&self, named: &str, on: Option<&str>) -> Result<Option<Found>, String> {
        let registry = self.registry()?;
        let servers: Vec<&Server> = registry.servers.iter().filter(|server| on.is_none_or(|on| is_called(server, on))).collect();
        if let (Some(on), true) = (on, servers.is_empty()) {
            return Err(format!("this device is not signed in to a server called {on}; add it in the app with File > Add Server"));
        }
        let (mut found, mut problems) = (Vec::new(), Vec::new());
        for server in servers {
            match self.graphs(server).await {
                Ok(graphs) => found.extend(graphs),
                Err(error) => problems.push(format!("{}: {error}", server.label())),
            }
        }
        let is_id = |graph: &Distant| graph.id.to_string() == named;
        let exact = found.iter().any(|graph| is_id(graph) || graph.name == named);
        found.retain(|graph| is_id(graph) || if exact { graph.name == named } else { graph.name.eq_ignore_ascii_case(named) });
        let copy = |graph: &Distant| {
            registry.synced(&graph.server.url, &graph.server.account, &graph.id.to_string(), &graph.name).cloned().map(Target::from)
        };
        // One Graph on Several Servers Is the Same Graph, Preferably From the One Its Copy Here Follows.
        found.sort_by_key(|graph| (graph.id, copy(graph).is_none()));
        found.dedup_by_key(|graph| graph.id);
        match found.as_slice() {
            [] if problems.is_empty() => Ok(None),
            [] => Err(format!("cannot look for {named} on every server: {}", problems.join("; "))),
            [graph] => Ok(Some(copy(graph).map_or_else(|| Found::There(graph.clone()), Found::Here))),
            several => {
                let choices: Vec<String> =
                    several.iter().map(|graph| format!("  {}  {} on {}", graph.id, graph.name, graph.server.label())).collect();
                Err(format!("several graphs are named {named}; name one by its id:\n{}", choices.join("\n")))
            }
        }
    }

    /// Downloads `graph` into `folder`, which must not exist yet, and returns its database.
    pub async fn download(&self, graph: &Distant, folder: &Path) -> Result<PathBuf, String> {
        let identity = self.identity(&graph.server.url, &graph.server.account);
        let joined = join_server(&graph.address, graph.id, folder, identity).await.map_err(|error| error.to_string())?;
        Ok(joined.database)
    }

    /// Downloads `graph` into the Graph Library and adds it to the app's list, as Sync Here in the
    /// app does.
    pub async fn keep(&self, graph: &Distant) -> Result<Target, String> {
        let text = |error: kastalia_registry::Error| error.to_string();
        let name = self.registry()?.free_name_in(&graph.name, &self.library).map_err(text)?;
        let database = self.download(graph, &self.library.join(&name)).await?;
        // Read Again, Because the App May Have Changed the List During the Download.
        let mut registry = self.registry()?;
        let name = if registry.get(&name).is_some() { registry.free_name(&graph.name) } else { name };
        let remote = Remote {
            url: graph.server.url.clone(),
            account: graph.server.account.clone(),
            auth: Auth::Token,
            name: graph.server.name.clone(),
            graph: graph.id.to_string(),
        };
        registry.add(&name, &database).map_err(text)?;
        registry.set_stopped(&remote.url, &remote.account, &remote.graph, false);
        registry.set_remote(&name, Some(remote.clone())).map_err(text)?;
        if !matches!(self.secrets.set(&remote.secret_key(&name), &graph.address.token), Ok(Saved::Keychain)) {
            tracing::debug!("the graph uses its server account's sign-in");
        }
        registry.save(&self.list).map_err(text)?;
        registry.get(&name).cloned().map(Target::from).ok_or_else(|| "the graph list lost the graph".to_owned())
    }

    /// The server accounts `graph` syncs with, as this device is signed in to them, without those the
    /// organization does not allow.
    pub fn destinations(&self, graph: &Graph) -> Result<Vec<Destination>, String> {
        let registry = self.registry()?;
        let destination = |remote: &Remote| {
            let known = registry.server(&remote.url, &remote.account);
            let allowed = policy::check_server(&remote.url).is_ok();
            let token = known.and_then(|server| self.secrets.get(&server.secret_key()));
            Destination {
                url: remote.url.clone(),
                account: remote.account.clone(),
                token: token.or_else(|| self.secrets.get(&remote.secret_key(&graph.name))).filter(|_| allowed),
                identity: self.identity(&remote.url, &remote.account),
                name: known.map_or_else(|| remote.host().to_owned(), |server| server.label().to_owned()),
            }
        };
        Ok(graph.remotes.iter().filter(|remote| remote.is_server()).map(destination).collect())
    }

    /// The graphs of the account signed in to `server`.
    async fn graphs(&self, server: &Server) -> Result<Vec<Distant>, String> {
        policy::check_server(&server.url)?;
        let token = self
            .secrets
            .get(&server.secret_key())
            .ok_or("this device's sign-in is not in the keychain; add the server again in the app with File > Add Server")?;
        let address = ServerAddress { url: server.url.clone(), token };
        let listed = graphs_on(&address).await.map_err(|error| error.to_string())?;
        let distant = |graph: kastalia_engine::sync::ServerGraph| {
            Some(Distant {
                id: NodeId::parse(&graph.id)?,
                name: graph.name,
                server: server.clone(),
                address: address.clone(),
            })
        };
        Ok(listed.into_iter().filter_map(distant).collect())
    }

    /// The keys the app keeps for an account on this device. Never made here: a device gets them when
    /// it signs in or is approved.
    fn identity(&self, url: &str, account: &str) -> Option<Arc<Identity>> {
        Identity::from_text(&self.secrets.get(&identity_key(url, account))?).ok().map(Arc::new)
    }

    fn registry(&self) -> Result<Registry, String> {
        Registry::load(&self.list).map(|loaded| loaded.registry).map_err(|error| format!("{}: {error}", self.list.display()))
    }
}

/* === Private Functions === */

/// Whether `server` goes by `name`: its own name, its address, or its address without the scheme.
fn is_called(server: &Server, name: &str) -> bool {
    let name = name.trim_end_matches('/');
    let address = server.url.trim_end_matches('/');
    let host = address.split_once("://").map_or(address, |(_, rest)| rest);
    [server.label(), address, host].iter().any(|known| known.eq_ignore_ascii_case(name))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use kastalia_engine::sync::follow_all;
    use kastalia_engine::{Access, Graph as Open, Host, Outcome};
    use kastalia_protocol::server::v1::{self as pb, account_service_client::AccountServiceClient};
    use kastalia_registry::Session;
    use kastalia_transport::web::{Transport, server_transport};
    use std::time::Duration;

    const LIMIT: Duration = Duration::from_secs(30);

    fn accounts(address: &ServerAddress) -> AccountServiceClient<Transport> {
        let (transport, origin) = server_transport(address).unwrap();
        AccountServiceClient::with_origin(transport, origin)
    }

    /// A server with one signed-in person, and this device's list and secrets as the app leaves them.
    async fn signed_in(folder: &Path) -> (Servers, ServerAddress) {
        let config = kastalia_server::Config::local(&folder.join("server"));
        let server = tokio::task::spawn_blocking(move || kastalia_server::Server::open(config)).await.unwrap().unwrap();
        let code = server.setup_code().unwrap().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { server.serve_on(listener, std::future::pending()).await });
        let nobody = ServerAddress { url: url.clone(), token: String::new() };
        let request = pb::RedeemCodeRequest {
            code,
            device_name: "Laptop".into(),
            name: "Ana".into(),
        };
        let signed_in = accounts(&nobody).redeem_code(request).await.unwrap().into_inner().signed_in.unwrap();
        let account = signed_in.account.unwrap();
        let known = Server {
            url: url.clone(),
            account: account.id.clone(),
            name: account.name,
            title: "Team Server".into(),
            ..Server::default()
        };
        let secrets = Session::default();
        secrets.set(&known.secret_key(), &signed_in.token).unwrap();
        secrets.set(&identity_key(&url, &account.id), &Identity::generate().unwrap().to_text()).unwrap();
        let mut registry = Registry::default();
        registry.sign_in(known);
        registry.save(&folder.join(FILE)).unwrap();
        let address = ServerAddress { url, token: signed_in.token };
        (Servers::at(folder, folder.join("graphs"), Box::new(secrets)), address)
    }

    async fn on<R: Send + 'static>(host: &Host, call: impl for<'w> FnOnce(&mut Open<'w>) -> R + Send + 'static) -> R {
        match host.run("local".to_owned(), Access::Write, call).await {
            Some(Outcome::Ran(result)) => result,
            _ => panic!("the graph's owner is gone"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_graph_on_a_server_is_downloaded_kept_and_synced() {
        let folder = tempfile::tempdir().unwrap();
        let (servers, address) = signed_in(folder.path()).await;
        let request = pb::CreateGraphRequest { name: "Plans".into(), id: String::new() };
        accounts(&address).create_graph(request).await.unwrap();
        assert!(servers.find("Nothing", None).await.unwrap().is_none());
        assert!(servers.find("Plans", Some("elsewhere")).await.unwrap_err().contains("not signed in"));
        let Some(Found::There(distant)) = servers.find("plans", Some("team server")).await.unwrap() else {
            panic!("the graph has no copy here yet")
        };

        // Kept: a Copy in the Library, in the App's List, That Follows the Server.
        let kept = servers.keep(&distant).await.unwrap();
        assert_eq!(kept.path, folder.path().join("graphs").join("Plans").join("graph.db"));
        let Some(Found::Here(found)) = servers.find("Plans", None).await.unwrap() else { panic!("the copy is found") };
        assert_eq!(found, kept);
        let destinations = servers.destinations(kept.registered.as_ref().unwrap()).unwrap();
        assert!(matches!(destinations.as_slice(), [to] if to.token.is_some() && to.identity.is_some() && to.name == "Team Server"));
        let path = kept.path.clone();
        let (host, thread) = tokio::task::spawn_blocking(move || Host::spawn(Open::open(path).unwrap()).unwrap()).await.unwrap();
        on(&host, |graph| graph.create_page("Roadmap", &["one step".into()]).unwrap()).await;
        let replicas = follow_all(&host, &kept.path, &destinations).await.unwrap();
        replicas[0].as_ref().unwrap().caught_up(LIMIT).await.unwrap();
        drop((replicas, host));
        tokio::task::spawn_blocking(move || thread.join().unwrap().close().unwrap()).await.unwrap();

        // A Copy That Is Not Kept Holds What Was Synced and Leaves the List Alone.
        let before = std::fs::read_to_string(folder.path().join(FILE)).unwrap();
        let database = servers.download(&distant, &folder.path().join("once")).await.unwrap();
        assert!(Open::open_read_only(&database).unwrap().page("Roadmap").is_some());
        assert_eq!(std::fs::read_to_string(folder.path().join(FILE)).unwrap(), before);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_unreachable_server_is_reported_at_once() {
        let folder = tempfile::tempdir().unwrap();
        let mut registry = Registry::default();
        let gone = Server {
            url: "http://127.0.0.1:1".into(),
            account: "ana".into(),
            ..Server::default()
        };
        let secrets = Session::default();
        secrets.set(&gone.secret_key(), "token").unwrap();
        registry.sign_in(gone.clone());
        let database = registry.create_in("Notes", folder.path()).unwrap().path.clone();
        let remote = Remote {
            url: gone.url,
            account: gone.account,
            auth: Auth::Token,
            ..Remote::default()
        };
        registry.set_remote("Notes", Some(remote)).unwrap();
        registry.save(&folder.path().join(FILE)).unwrap();
        let servers = Servers::at(folder.path(), folder.path().join("graphs"), Box::new(secrets));
        assert!(servers.find("Plans", None).await.unwrap_err().contains("127.0.0.1:1"));

        let destinations = servers.destinations(registry.get("Notes").unwrap()).unwrap();
        let path = database.clone();
        let host = tokio::task::spawn_blocking(move || Host::spawn(Open::create(path).unwrap()).unwrap().0).await.unwrap();
        let replicas = follow_all(&host, &database, &destinations).await.unwrap();
        let started = std::time::Instant::now();
        assert!(replicas[0].as_ref().unwrap().caught_up(LIMIT * 4).await.is_err());
        assert!(started.elapsed() < LIMIT);
    }
}
