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
use kastalia_engine::Error;
use kastalia_engine::sync::account::{self, SignedIn};
use kastalia_engine::sync::{Destination, Identity, ServerAddress, graphs_on, join_server, reason};
use kastalia_registry::{
    Auth, FILE, Graph, Keychain, Registry, Remote, Saved, Secrets, Server, Session as Memory, config_dir, identity_key, library_dir, policy,
};
use kastalia_server::plans;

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
    pub id: NodeId,
    pub address: ServerAddress,
    pub identity: Arc<Identity>,
}

/// A login as its server sees it.
#[derive(Clone, Debug)]
pub struct Session {
    /// The name the server lists this device under.
    pub device: String,
    pub saved: Saved,

    /// The account's plan and what it uses, on a server with a login service.
    pub plan: Option<String>,

    /// Whether that service has to hear from the person again before their plan counts.
    pub login_again: bool,
}

/// Secrets that last as long as this command, which counts as kept: a machine's token brings them
/// back at its next run.
#[derive(Default)]
struct Kept(Memory);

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
        Self::with(Keychain::default())
    }

    pub fn with(keychain: Keychain) -> Self {
        Self::at(&config_dir(), library_dir(), Box::new(keychain))
    }

    /// Servers of this command's own in `folder`, which the app and other commands never see.
    pub fn for_one_run(folder: &Path) -> Self {
        Self::at(folder, folder.join("graphs"), Box::new(Kept::default()))
    }

    fn at(config: &Path, library: PathBuf, secrets: Box<dyn Secrets>) -> Self {
        Self {
            list: config.join(FILE),
            library,
            secrets,
        }
    }

    /// Keeps a sign-in to the server `title` at `url` where the app looks for it, and ends the one this
    /// device had there before. A sign-in that cannot be kept is ended on the server too, so that none
    /// is left that nobody uses.
    pub async fn sign_in(&self, url: &str, title: &str, signed_in: &SignedIn) -> Result<Server, String> {
        let server = Server {
            url: url.to_owned(),
            account: signed_in.identity.id.clone(),
            name: signed_in.identity.profile(&signed_in.account).name,
            title: title.to_owned(),
            ..Server::default()
        };
        let earlier = self.secrets.get(&server.secret_key()).filter(|earlier| *earlier != signed_in.token);
        let recorded = self.record(&server, &signed_in.token, &signed_in.identity.to_text());
        let unused = if recorded.is_ok() { earlier } else { Some(signed_in.token.clone()) };
        if let Some(token) = unused
            && let Err(error) = end(&ServerAddress { url: url.to_owned(), token }).await
        {
            eprintln!("kastalia: the server still lists a login this device does not use; sign it out in the app: {}", reason(error));
        }
        recorded.map(|()| server)
    }

    /// The server accounts this device is signed in to, on the server called `host` and for the account
    /// `user` when those are given.
    pub fn logins(&self, host: Option<&str>, user: Option<&str>) -> Result<Vec<Server>, String> {
        let mut servers = self.registry()?.servers;
        servers.retain(|server| {
            let is_user = |user: &str| server.name.eq_ignore_ascii_case(user) || server.account == user;
            host.is_none_or(|host| is_called(server, host)) && user.is_none_or(is_user)
        });
        Ok(servers)
    }

    /// Asks `server` whether this device's sign-in still holds.
    pub async fn session(&self, server: &Server) -> Result<Session, String> {
        if server.logged_out {
            return Err("logged out in the app; log in again".to_owned());
        }
        let (address, identity) = self.current(server).await?;
        let devices = account::devices(&address, &identity).await.map_err(reason)?;
        let device = devices.into_iter().find(|device| device.current);
        let info = account::server_info(&address).await.map_err(reason)?;
        let plan = match info.provider.is_empty() {
            true => None,
            false => Some(account::plan(&address, false).await.map_err(reason)?),
        };
        Ok(Session {
            device: device.map_or_else(|| "unnamed".to_owned(), |device| device.name),
            saved: self.secrets.place(&server.secret_key()).unwrap_or(Saved::Session),
            login_again: plan.as_ref().is_some_and(|plan| plan.login_again),
            plan: plan.as_ref().map(plans::describe),
        })
    }

    /// Signs this device out of `server`, there and here, and forgets the account's keys. Returns why
    /// the server may still take the login when it could not be told.
    pub async fn sign_out(&self, server: &Server) -> Result<Option<String>, String> {
        let text = |error: kastalia_registry::Error| error.to_string();
        let key = identity_key(&server.url, &server.account);
        if self.identity(&server.url, &server.account).is_some_and(|identity| identity.keys.phrase.is_none()) {
            return Err("this account has no Recovery Phrase, so its keys on this device may be the only way into it; use \
                        Remove Server in the app if you no longer need it"
                .to_owned());
        }
        let there = match self.address(server) {
            Ok(address) => end(&address).await.err().map(reason),
            Err(missing) => Some(missing),
        };
        let mut registry = self.registry()?;
        for secret in [server.secret_key(), key] {
            self.secrets.delete(&secret).map_err(text)?;
        }
        registry.sign_out(&server.url, &server.account);
        registry.save(&self.list).map_err(text)?;
        Ok(there)
    }

    /// The graph `named` by name or id on the signed-in servers, or only on the one whose name or
    /// address is `on`. `None` when this device is signed in to no server, or none has it.
    pub async fn find(&self, named: &str, on: Option<&str>) -> Result<Option<Found>, String> {
        let Some(graph) = self.on_server(named, on).await? else { return Ok(None) };
        Ok(Some(self.copy_of(&graph)?.map_or_else(|| Found::There(graph), Found::Here)))
    }

    /// This device's copy of `graph`.
    pub fn copy_of(&self, graph: &Distant) -> Result<Option<Target>, String> {
        Ok(copy(&self.registry()?, graph))
    }

    /// Like [`Servers::find`], whether or not this device has a copy.
    pub async fn on_server(&self, named: &str, on: Option<&str>) -> Result<Option<Distant>, String> {
        let (mut found, problems) = self.on_servers(on).await?;
        let is_id = |graph: &Distant| graph.id.to_string() == named;
        let exact = found.iter().any(|graph| is_id(graph) || graph.name == named);
        found.retain(|graph| is_id(graph) || if exact { graph.name == named } else { graph.name.eq_ignore_ascii_case(named) });
        // One Graph on Several Servers Is the Same Graph, Preferably From the One Its Copy Here Follows.
        let registry = self.registry()?;
        found.sort_by_key(|graph| (graph.id, copy(&registry, graph).is_none()));
        found.dedup_by_key(|graph| graph.id);
        match found.as_slice() {
            [] if problems.is_empty() => Ok(None),
            [] => Err(format!("cannot look for {named} on every server: {}", problems.join("; "))),
            [graph] => Ok(Some(graph.clone())),
            several => {
                let choices: Vec<String> =
                    several.iter().map(|graph| format!("  {}  {} on {}", graph.id, graph.name, graph.server.label())).collect();
                Err(format!("several graphs are named {named}; name one by its id:\n{}", choices.join("\n")))
            }
        }
    }

    /// The graphs on the signed-in servers, and which of them could not be asked.
    async fn on_servers(&self, on: Option<&str>) -> Result<(Vec<Distant>, Vec<String>), String> {
        let registry = self.registry()?;
        let servers: Vec<&Server> = registry.signed_in().filter(|server| on.is_none_or(|on| is_called(server, on))).collect();
        if let (Some(on), true) = (on, servers.is_empty()) {
            return Err(format!(
                "this device is not logged in to a server called {on}; add it in the app with File > Add Server, or run `kastalia auth login`"
            ));
        }
        let (mut found, mut problems) = (Vec::new(), Vec::new());
        for server in servers {
            match self.graphs(server).await {
                Ok(graphs) => found.extend(graphs),
                Err(error) => problems.push(format!("{}: {error}", server.label())),
            }
        }
        Ok((found, problems))
    }

    /// Downloads `graph` into `folder`, which must not exist yet, and returns its database.
    pub async fn download(&self, graph: &Distant, folder: &Path) -> Result<PathBuf, String> {
        let identity = Some(Arc::clone(&graph.identity));
        let joined = join_server(&graph.address, graph.id, folder, identity).await.map_err(reason)?;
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
        registry.set_remote(&name, Some(remote)).map_err(text)?;
        registry.save(&self.list).map_err(text)?;
        registry.get(&name).cloned().map(Target::from).ok_or_else(|| "the graph list lost the graph".to_owned())
    }

    /// The server accounts `graph` syncs with, as this device is signed in to them, without those the
    /// organization does not allow.
    pub async fn destinations(&self, graph: &Graph) -> Result<Vec<Destination>, String> {
        let registry = self.registry()?;
        let mut destinations = Vec::new();
        for remote in graph.remotes.iter().filter(|remote| remote.is_server()) {
            let known = registry.server(&remote.url, &remote.account);
            let address = match known.filter(|server| !server.logged_out).map(|server| (server, self.address(server))) {
                Some((server, Ok(address))) => {
                    // The Keys May Have Changed Since. What Is Wrong Otherwise, the Sync Says.
                    if let Err(error) = self.current(server).await {
                        tracing::debug!(error, "cannot check the account before syncing");
                    }
                    Some(address)
                }
                _ => None,
            };
            destinations.push(Destination {
                url: remote.url.clone(),
                account: remote.account.clone(),
                token: address.map(|address| address.token),
                identity: self.identity(&remote.url, &remote.account),
                name: known.map_or_else(|| remote.host().to_owned(), |server| server.label().to_owned()),
            });
        }
        Ok(destinations)
    }

    /// The graphs of the account signed in to `server`.
    pub async fn graphs(&self, server: &Server) -> Result<Vec<Distant>, String> {
        let (address, identity) = self.current(server).await?;
        let listed = graphs_on(&address, &identity).await.map_err(reason)?;
        let distant = |graph: kastalia_engine::sync::ServerGraph| {
            Some(Distant {
                id: NodeId::parse(&graph.id)?,
                name: graph.name,
                server: server.clone(),
                address: address.clone(),
                identity: Arc::clone(&identity),
            })
        };
        Ok(listed.into_iter().filter_map(distant).collect())
    }

    /// How to reach `server` and this device's keys there, brought up to date when another device
    /// changed them.
    async fn current(&self, server: &Server) -> Result<(ServerAddress, Arc<Identity>), String> {
        let address = self.address(server)?;
        let held = self.identity(&server.url, &server.account);
        let held = held.ok_or("this device has no keys for the account; run `kastalia auth login`")?;
        let newer = match account::refresh(&address, &held).await {
            Ok((_, newer)) => newer,
            Err(Error::SignIn) => return Err("the server logged this device out; log in again".to_owned()),
            Err(error) => return Err(reason(error)),
        };
        let Some(newer) = newer else { return Ok((address, held)) };
        let key = identity_key(&server.url, &server.account);
        self.secrets.set(&key, &newer.to_text()).map_err(|error| error.to_string())?;
        Ok((address, Arc::new(newer)))
    }

    /// Keeps a sign-in where the app looks for it.
    fn record(&self, server: &Server, token: &str, identity: &str) -> Result<(), String> {
        let text = |error: kastalia_registry::Error| error.to_string();
        let mut registry = self.registry()?;
        // The Login Goes Last, Because It Is What Says This Device Is Logged In.
        for (key, secret) in [(identity_key(&server.url, &server.account), identity), (server.secret_key(), token)] {
            if self.secrets.set(&key, secret).map_err(text)? == Saved::Session {
                return Err("this machine has nowhere to keep the login: its keychain stopped answering".to_owned());
            }
        }
        registry.sign_in(server.clone());
        registry.save(&self.list).map_err(text)
    }

    /// How to reach `server` as this device.
    fn address(&self, server: &Server) -> Result<ServerAddress, String> {
        policy::check_server(&server.url)?;
        let token = self
            .secrets
            .get(&server.secret_key())
            .ok_or("this device's login is not in the keychain; add the server again in the app, or run `kastalia auth login`")?;
        Ok(ServerAddress { url: server.url.clone(), token })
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

impl Secrets for Kept {
    fn get(&self, key: &str) -> Option<String> {
        self.0.get(key)
    }

    fn set(&self, key: &str, secret: &str) -> kastalia_registry::Result<Saved> {
        self.0.set(key, secret).map(|_| Saved::Keychain)
    }

    fn delete(&self, key: &str) -> kastalia_registry::Result<()> {
        self.0.delete(key)
    }

    fn place(&self, key: &str) -> Option<Saved> {
        self.0.place(key).map(|_| Saved::Keychain)
    }
}

/* === Private Functions === */

/// Ends the sign-in whose token `address` carries; one the server no longer takes has ended.
pub async fn end(address: &ServerAddress) -> kastalia_engine::Result<()> {
    match account::sign_out_here(address).await {
        Err(Error::SignIn) => Ok(()),
        ended => ended,
    }
}

/// This device's copy of `graph` in the app's list.
fn copy(registry: &Registry, graph: &Distant) -> Option<Target> {
    registry.synced(&graph.server.url, &graph.server.account, &graph.id.to_string(), &graph.name).cloned().map(Target::from)
}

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
    use kastalia_crypto::phrase::RecoveryPhrase;
    use kastalia_engine::sync::account::NewKeys;
    use kastalia_engine::sync::{follow_all, sharing};
    use kastalia_engine::{Access, Graph as Open, Host, Outcome};
    use std::time::Duration;

    const LIMIT: Duration = Duration::from_secs(30);

    /// Someone signed in to a server on their laptop, which holds the graph Plans.
    struct Laptop {
        servers: Servers,
        server: Server,
        phrase: RecoveryPhrase,
    }

    async fn laptop(folder: &Path) -> Laptop {
        let config = kastalia_server::Config::local(folder.join("server"));
        let server = tokio::task::spawn_blocking(move || kastalia_server::Server::open(config)).await.unwrap().unwrap();
        let code = server.setup_code().unwrap().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { server.serve_on(listener, std::future::pending()).await });
        let phrase = RecoveryPhrase::generate().unwrap();
        let signed_in = account::create(&nobody(&url), &code, &phrase, "Ana", "Laptop").await.unwrap();
        let servers = Servers::for_one_run(folder);
        let server = servers.sign_in(&url, "Team Server", &signed_in).await.unwrap();
        let (address, identity) = servers.current(&server).await.unwrap();
        sharing::publish(&address, &identity, &NodeId::generate().to_string(), "Plans", "Ana").await.unwrap();
        Laptop { servers, server, phrase }
    }

    fn nobody(url: &str) -> ServerAddress {
        ServerAddress {
            url: url.to_owned(),
            token: String::new(),
        }
    }

    /// Whether the server still takes the login `token`.
    async fn is_taken(server: &Server, token: &str) -> bool {
        let address = ServerAddress {
            url: server.url.clone(),
            token: token.to_owned(),
        };
        match account::sign_out(&address, "no-such-device").await {
            Err(Error::SignIn) => false,
            Ok(()) | Err(_) => true,
        }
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
        let servers = laptop(folder.path()).await.servers;
        assert!(servers.find("Nothing", None).await.unwrap().is_none());
        assert!(servers.find("Plans", Some("elsewhere")).await.unwrap_err().contains("not logged in"));
        let Some(Found::There(distant)) = servers.find("plans", Some("team server")).await.unwrap() else {
            panic!("the graph has no copy here yet")
        };

        // Kept: a Copy in the Library, in the App's List, That Follows the Server.
        let kept = servers.keep(&distant).await.unwrap();
        assert_eq!(kept.path, folder.path().join("graphs").join("Plans").join("graph.db"));
        let Some(Found::Here(found)) = servers.find("Plans", None).await.unwrap() else { panic!("the copy is found") };
        assert_eq!(found, kept);
        let destinations = servers.destinations(kept.registered.as_ref().unwrap()).await.unwrap();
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
    async fn a_machine_added_from_another_device_uses_its_graphs() {
        let folder = tempfile::tempdir().unwrap();
        let Laptop { servers: laptop, server, .. } = laptop(folder.path()).await;
        let (address, identity) = laptop.current(&server).await.unwrap();
        let machine = Servers::for_one_run(&folder.path().join("build"));
        assert!(machine.find("Plans", None).await.unwrap().is_none(), "signed in nowhere");

        // The Machine Shows a Code, Which Is Typed on the Laptop.
        let shown = account::show_code(&nobody(&server.url)).await.unwrap();
        let code = shown.text();
        let waiting = tokio::spawn(shown.wait("Build Machine"));
        account::approve(&address, &code).await.unwrap().add(&identity).await.unwrap();
        let signed_in = waiting.await.unwrap().unwrap().unwrap();
        machine.sign_in(&server.url, "Team Server", &signed_in).await.unwrap();
        let Some(Found::There(distant)) = machine.find("Plans", None).await.unwrap() else { panic!("listed for the machine") };
        assert!(machine.keep(&distant).await.unwrap().path.is_file());
        assert_eq!(machine.session(&server).await.unwrap().device, "Build Machine");

        // Logging Out Ends the Login There and Here.
        let [login] = machine.logins(Some("team server"), Some("ana")).unwrap().try_into().unwrap();
        assert_eq!(machine.sign_out(&login).await.unwrap(), None);
        assert!(machine.logins(None, None).unwrap().is_empty());
        assert!(!is_taken(&server, &signed_in.token).await);
        assert!(machine.identity(&server.url, &server.account).is_none(), "the keys are gone too");
        assert!(laptop.session(&server).await.is_ok(), "other devices stay logged in");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_phrase_logs_in_and_new_keys_arrive_by_themselves() {
        let folder = tempfile::tempdir().unwrap();
        let Laptop { servers: laptop, server, phrase } = laptop(folder.path()).await;
        let machine = Servers::for_one_run(&folder.path().join("build"));
        let sign_in = async || {
            let proven = account::with_phrase(&nobody(&server.url), &phrase).await.unwrap();
            proven.finish("Build Machine").await.unwrap()
        };
        let first = sign_in().await;
        machine.sign_in(&server.url, "Team Server", &first).await.unwrap();

        // Logging In Again Replaces the Login and Ends the Earlier One.
        let second = sign_in().await;
        machine.sign_in(&server.url, "Team Server", &second).await.unwrap();
        assert!(!is_taken(&server, &first.token).await);
        assert!(is_taken(&server, &second.token).await);

        // A Login That Cannot Be Kept Ends at Once.
        let refused = sign_in().await;
        let nowhere = Servers::at(&folder.path().join("nowhere"), folder.path().join("none"), Box::new(Memory::default()));
        assert!(nowhere.sign_in(&server.url, "Team Server", &refused).await.unwrap_err().contains("nowhere to keep"));
        assert!(!is_taken(&server, &refused.token).await);

        // The Laptop Gets New Account Keys, Which the Machine Picks Up.
        let (address, identity) = laptop.current(&server).await.unwrap();
        let change = NewKeys {
            proof: Some(&phrase),
            phrase: &phrase,
            account: true,
            lost: None,
        };
        let changed = account::change_keys(&address, &identity, change).await.unwrap();
        machine.session(&server).await.unwrap();
        let held = machine.identity(&server.url, &server.account).unwrap();
        assert!(held.keys == changed.keys && held.keys != second.identity.keys);
        assert!(matches!(machine.find("Plans", None).await.unwrap(), Some(Found::There(_))));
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
        let identity = Identity::of_this_device("server", "ana", "device").unwrap();
        let secrets = Memory::default();
        secrets.set(&gone.secret_key(), "token").unwrap();
        secrets.set(&identity_key(&gone.url, &gone.account), &identity.to_text()).unwrap();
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
        let [login] = servers.logins(None, None).unwrap().try_into().unwrap();
        assert!(servers.session(&login).await.is_err());

        let destinations = servers.destinations(registry.get("Notes").unwrap()).await.unwrap();
        let path = database.clone();
        let host = tokio::task::spawn_blocking(move || Host::spawn(Open::create(path).unwrap()).unwrap().0).await.unwrap();
        let replicas = follow_all(&host, &database, &destinations).await.unwrap();
        let started = std::time::Instant::now();
        assert!(replicas[0].as_ref().unwrap().caught_up(LIMIT * 4).await.is_err());
        assert!(started.elapsed() < LIMIT);
    }
}
