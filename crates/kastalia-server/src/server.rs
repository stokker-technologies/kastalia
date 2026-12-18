/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The server's state: the account database, the hosted graphs and the sync service that serves
// them. Each account is a synthetic device key on the sync service, derived from the server's own
// secret, so the sync service's per-graph access list decides who may read and push: the owner
// account is put on its graphs' lists as their owner.

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// Third Party Imports
use sha2::{Digest, Sha256};

// Local Imports
use crate::config::Config;
use crate::secret;
use kastalia_domain::NodeId;
use kastalia_engine::sync::{HostService, Hosted, Role};
use kastalia_engine::{Graph, Host};
use kastalia_runtime::files_folder;
use kastalia_storage::control::{Account, CodeKind, Control, Device, GraphRecord};
use kastalia_transport::{EndpointId, SecretKey};

/* === Constants === */

/// The account database in the data folder.
const CONTROL: &str = "control.db";

/// The server's own secret, from which every account's key derives.
const KEY: &str = "server.key";

/// The folder of hosted graphs, one subfolder per graph id.
const GRAPHS: &str = "graphs";

/// Where deleted graphs go, so an operator can still recover one by hand.
const DELETED: &str = "deleted";

/// How long a printed setup code works.
const SETUP_CODE_LIFE: Duration = Duration::from_secs(24 * 60 * 60);

/// Seen-at updates are written at most this often per device.
const TOUCH_EVERY: i64 = 60_000;

/* === Type Aliases === */

pub type Result<T, E = Error> = std::result::Result<T, E>;

/* === Structs === */

/// A running server's state; clones share it.
#[derive(Clone)]
pub struct Server {
    shared: Arc<Shared>,
}

/// Who a call comes from: a signed-in device of an enabled account.
#[derive(Clone, Debug)]
pub struct Session {
    pub account: Account,
    pub device: Device,
}

struct Shared {
    config: Config,
    control: Mutex<Control>,
    sync: HostService,
    secret: [u8; 32],

    /// The job queue to each hosted graph's owner thread, and the thread, which ends and lets go of
    /// the graph once every queue to it is dropped.
    hosts: Mutex<HashMap<String, (Host, JoinHandle<Graph<'static>>)>>,
}

/* === Enums === */

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Storage(#[from] kastalia_storage::Error),

    #[error(transparent)]
    Engine(#[from] kastalia_engine::Error),

    #[error(transparent)]
    Runtime(#[from] kastalia_runtime::Error),

    #[error("{0}")]
    Invalid(String),
}

/* === Implementations === */

impl Server {
    /// Opens the data folder, creating it on first start, and starts hosting every graph in it.
    /// Blocks on the graphs' own executors, so call it off the async threads.
    pub fn open(config: Config) -> Result<Self> {
        std::fs::create_dir_all(config.data.join(GRAPHS))?;
        let secret = load_secret(&config.data.join(KEY))?;
        let control = Control::open(config.data.join(CONTROL))?;
        let own_key = SecretKey::from_bytes(&derive(&secret, "server")).public();
        let server = Self {
            shared: Arc::new(Shared {
                sync: HostService::new(own_key, &config.name),
                control: Mutex::new(control),
                hosts: Mutex::new(HashMap::new()),
                secret,
                config,
            }),
        };
        let records = server.control().graphs(None)?;
        for record in records {
            if let Err(error) = server.host(&record) {
                tracing::error!(graph = %record.id, %error, "cannot open a hosted graph; it stays offline");
            }
        }
        Ok(server)
    }

    pub fn config(&self) -> &Config {
        &self.shared.config
    }

    pub(crate) fn sync(&self) -> &HostService {
        &self.shared.sync
    }

    pub(crate) fn control(&self) -> MutexGuard<'_, Control> {
        self.shared.control.lock().expect("control lock")
    }

    /// The setup code for the first operator, when there is none yet: the configured owner code,
    /// or a new one that works for a day. `None` once an operator exists.
    pub fn setup_code(&self) -> Result<Option<String>> {
        let mut control = self.control();
        if control.has_operator()? {
            return Ok(None);
        }
        let (code, expires_at) = match &self.shared.config.owner_code {
            Some(code) => (code.clone(), i64::MAX),
            None => (secret::code(3), now() + millis(SETUP_CODE_LIFE)),
        };
        control.replace_setup_code(&secret::hash_code(&code), expires_at)?;
        Ok(Some(code))
    }

    /// Mints a one-time code of `kind` that works for `life`.
    pub fn mint_code(&self, kind: CodeKind, account: Option<&str>, name: &str, operator: bool, life: Duration) -> Result<(String, i64)> {
        let code = secret::code(2);
        let expires_at = now() + millis(life);
        self.control().add_code(&secret::hash_code(&code), kind, account, name, operator, expires_at)?;
        Ok((code, expires_at))
    }

    /// Signs a new device in to `account` and returns it with its token, which is never stored.
    pub fn sign_in_device(&self, account: &str, device_name: &str) -> Result<(Device, String)> {
        let token = secret::token();
        let name = clean_name(device_name, "Device");
        let id = uuid::Uuid::new_v4().simple().to_string();
        let mut control = self.control();
        let device = control.add_device(&id, account, &name, &secret::hash(&token))?;
        control.audit(Some(account), Some(&id), "device.sign_in", &name)?;
        Ok((device, token))
    }

    /// The session a bearer token belongs to, if it is live. An error means the account
    /// database could not answer, not that the token is bad.
    pub fn authenticate(&self, token: &str) -> Result<Option<Session>> {
        let idle = millis(self.shared.config.device_idle);
        let mut control = self.control();
        let Some((device, account)) = control.device_by_token(&secret::hash(token), idle)? else {
            return Ok(None);
        };
        // Last Use Only Decides When an Idle Device Expires: A Failed Update Retries Next Call.
        if now() - device.last_used_at > TOUCH_EVERY
            && let Err(error) = control.touch_device(&device.id)
        {
            tracing::debug!(%error, "cannot record a device's last use");
        }
        Ok(Some(Session { account, device }))
    }

    /// The device key `account` has on the sync service.
    pub fn account_key(&self, account: &str) -> EndpointId {
        SecretKey::from_bytes(&derive(&self.shared.secret, &format!("account:{account}"))).public()
    }

    /// Creates a graph named `name` owned by `owner` and starts hosting it. `id` keeps the id of a
    /// graph the owner already has, so its replica can follow this one.
    pub fn create_graph(&self, owner: &Account, name: &str, id: Option<NodeId>) -> Result<GraphRecord> {
        let name = clean_name(name, "Untitled");
        if let Some(id) = id
            && self.control().graph_id_taken(&id.to_string())?
        {
            return Err(Error::Invalid("a graph with this id exists on the server".into()));
        }
        let staging = self.shared.config.data.join(GRAPHS).join(format!(".new-{}", uuid::Uuid::new_v4().simple()));
        let mut graph = Graph::create(&staging)?;
        let workspace = graph.workspace_mut()?;
        if let Some(id) = id {
            workspace.store_mut().adopt_graph_id(id)?;
        }
        workspace.start_hosting()?;
        workspace.store_mut().set_peer(&self.account_key(&owner.id).to_string(), &owner.name, Role::Owner)?;
        let id = graph.id().to_string();
        drop(graph);
        std::fs::rename(&staging, self.graph_folder(&id))?;
        let record = {
            let mut control = self.control();
            let record = control.add_graph(&id, &owner.id, &name)?;
            control.audit(Some(&owner.id), None, "graph.create", &id)?;
            record
        };
        self.host(&record)?;
        Ok(record)
    }

    /// Stops hosting `owner`'s graph `id` and moves its folder aside. `false` when they own no
    /// such graph.
    pub fn delete_graph(&self, owner: &str, id: &str) -> Result<bool> {
        if !self.control().delete_graph(owner, id)? {
            return Ok(false);
        }
        if let Some(graph) = NodeId::parse(id) {
            self.shared.sync.unshare(graph);
        }
        let removed = self.shared.hosts.lock().expect("hosts lock").remove(id);
        drop(removed.map(|(host, _)| host));
        let deleted = self.shared.config.data.join(DELETED);
        std::fs::create_dir_all(&deleted)?;
        let folder = self.graph_folder(id);
        // The Owner Thread Lets Go of the Folder Once Its Last Job Ends.
        for _ in 0..50 {
            match std::fs::rename(&folder, deleted.join(format!("{id}-{}", now()))) {
                Ok(()) => break,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
        self.control().audit(Some(owner), None, "graph.delete", id)?;
        Ok(true)
    }

    fn graph_folder(&self, id: &str) -> PathBuf {
        self.shared.config.data.join(GRAPHS).join(id)
    }

    /// Opens a recorded graph and serves it on the sync service.
    fn host(&self, record: &GraphRecord) -> Result<()> {
        let id = NodeId::parse(&record.id).ok_or_else(|| Error::Invalid(format!("bad graph id {}", record.id)))?;
        let folder = self.graph_folder(&record.id);
        let mut graph = Graph::open(&folder)?;
        // Keep the Owner's Name and Role Current, Such as After a Rename.
        if let Some(owner) = self.control().account(&record.owner)? {
            graph.workspace_mut()?.store_mut().set_peer(&self.account_key(&owner.id).to_string(), &owner.name, Role::Owner)?;
        }
        let (host, thread) = Host::spawn(graph)?;
        let database = folder.join("graph.db");
        self.shared.sync.share(Hosted {
            id,
            name: record.name.clone(),
            files: files_folder(&database),
            database,
            host: host.clone(),
        })?;
        self.shared.hosts.lock().expect("hosts lock").insert(record.id.clone(), (host, thread));
        Ok(())
    }

    /// Stops serving every graph, which ends their live streams, so a graceful shutdown is not held
    /// open by devices that follow along.
    pub(crate) fn stop_serving(&self) {
        for id in self.shared.hosts.lock().expect("hosts lock").keys() {
            if let Some(graph) = NodeId::parse(id) {
                self.shared.sync.unshare(graph);
            }
        }
    }

    /// Closes every graph and waits up to `patience` for each to let go of its files. Blocks.
    pub fn close(&self, patience: Duration) {
        self.stop_serving();
        let hosts: Vec<_> = self.shared.hosts.lock().expect("hosts lock").drain().collect();
        let deadline = Instant::now() + patience;
        for (id, (host, thread)) in hosts {
            drop(host);
            while !thread.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            match thread.is_finished() {
                true => drop(thread.join()),
                false => tracing::warn!(graph = %id, "a graph was still busy at shutdown"),
            }
        }
    }
}

/* === Public Functions === */

/// Milliseconds since the Unix epoch.
pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
}

/* === Private Functions === */

fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

/// A name as people typed it, trimmed and capped, or `fallback` when empty.
pub(crate) fn clean_name(name: &str, fallback: &str) -> String {
    let name: String = name.trim().chars().filter(|letter| !letter.is_control()).take(80).collect();
    if name.is_empty() { fallback.to_owned() } else { name }
}

fn derive(secret: &[u8; 32], label: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(secret);
    hasher.update(label.as_bytes());
    hasher.finalize().into()
}

/// The server's secret, made on first start. Losing it changes every account's key, so graphs
/// would no longer recognise their owners: back it up with the data folder.
fn load_secret(path: &Path) -> Result<[u8; 32]> {
    match std::fs::read(path) {
        Ok(bytes) => bytes.try_into().map_err(|_| Error::Invalid(format!("{} is not a 32-byte key", path.display()))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut secret = [0_u8; 32];
            secret[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
            secret[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
            let staging = path.with_extension("new");
            std::fs::write(&staging, secret)?;
            restrict(&staging)?;
            std::fs::rename(&staging, path)?;
            Ok(secret)
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(unix)]
fn restrict(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn restrict(_: &Path) -> std::io::Result<()> {
    Ok(())
}
