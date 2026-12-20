/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The server's state: the account database, the hosted graphs and the sync service that serves
// them. The account database decides who may open each graph: its owner, and the accounts it is
// shared with, each with a role. Graphs live in the graph library, one folder each.

/* === Imports === */

// Standard Library Imports
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// Third Party Imports
use tokio_util::sync::CancellationToken;
use tonic::Status;

// Local Imports
use crate::agents::Agents;
use crate::config::Config;
use crate::graphs::GraphRoutes;
use crate::secret;
use kastalia_domain::NodeId;
use kastalia_engine::sync::{Caller, Gate, HostService, Hosted};
use kastalia_engine::{Graph, Host};
use kastalia_runtime::files_folder;
use kastalia_storage::Role;
use kastalia_storage::control::{Account, CodeKind, Control, Device, GraphRecord, Member, Person, Share};

/* === Constants === */

/// The account database in the data folder.
const CONTROL: &str = "control.db";

/// The account of the person whose PC runs the server the app embeds.
const LOCAL_OWNER: &str = "local";

/// How long a share code works unless its maker asks otherwise.
pub(crate) const SHARE_LIFE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The longest a share code can work, in days.
const MAX_SHARE_DAYS: u32 = 365;

/// The name prefix of a graph folder still being made.
const STAGING: &str = ".new-";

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
    control: Arc<Mutex<Control>>,
    sync: HostService,
    graphs: GraphRoutes,
    agents: Arc<Agents>,

    /// Cancelled when the server stops serving, which ends agents' open MCP sessions.
    stop: CancellationToken,

    /// The job queue to each hosted graph's owner thread, and the thread, which ends and lets go of
    /// the graph once every queue to it is dropped.
    hosts: Mutex<HashMap<String, (Host, JoinHandle<Graph<'static>>)>>,
}

/// Admits signed-in accounts to the graphs they own or that are shared with them.
struct Members {
    control: Arc<Mutex<Control>>,
}

/// A graph shared from the process that has it open; dropping it stops sharing it, which ends the
/// streams of the devices that follow it.
pub struct SharedGraph {
    sync: HostService,
    id: NodeId,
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

    #[error("no such graph of yours")]
    NotFound,
}

/* === Implementations === */

impl Server {
    /// Opens the data folder, creating it on first start, and starts hosting every graph in it
    /// unless the graphs are attached instead. Blocks on the graphs' own executors, so call it off
    /// the async threads.
    pub fn open(config: Config) -> Result<Self> {
        let mut control = match config.in_memory() {
            true => Control::open_in_memory()?,
            false => {
                std::fs::create_dir_all(&config.library)?;
                Control::open(config.data.join(CONTROL))?
            }
        };
        for id in control.set_admins(&config.admins)? {
            tracing::warn!(%id, "no account has this admin id");
        }
        let agents = Arc::new(Agents::load(control.agent_tokens()?));
        let control = Arc::new(Mutex::new(control));
        let server = Self {
            shared: Arc::new(Shared {
                sync: HostService::new(&config.name, Members { control: Arc::clone(&control) }),
                control,
                graphs: GraphRoutes::default(),
                agents,
                stop: CancellationToken::new(),
                hosts: Mutex::new(HashMap::new()),
                config,
            }),
        };
        if server.shared.config.in_memory() {
            return Ok(server);
        }
        server.tidy()?;
        if !server.shared.config.open_graphs {
            return Ok(server);
        }
        let records = server.control().graphs(None, None, usize::MAX)?;
        for (record, _) in records {
            if let Err(error) = server.host(&record) {
                tracing::error!(graph = %record.id, %error, "cannot open a hosted graph; it stays offline");
            }
        }
        Ok(server)
    }

    /// Starts the scheduled backups the settings ask for, until the server stops serving.
    pub fn start_backups(&self) -> Result<()> {
        let config = &self.shared.config;
        if let Some(settings) = config.backup.clone() {
            crate::backup::schedule(settings, config.data.clone(), config.library.clone(), self.shared.stop.clone())?;
        }
        Ok(())
    }

    pub fn config(&self) -> &Config {
        &self.shared.config
    }

    /// The sync service, which serves shared graphs to the devices that follow them.
    pub fn sync(&self) -> &HostService {
        &self.shared.sync
    }

    pub(crate) fn agents(&self) -> &Arc<Agents> {
        &self.shared.agents
    }

    pub(crate) fn stopping(&self) -> &CancellationToken {
        &self.shared.stop
    }

    pub(crate) fn graph_routes(&self) -> &GraphRoutes {
        &self.shared.graphs
    }

    pub(crate) fn control(&self) -> MutexGuard<'_, Control> {
        self.shared.control.lock().expect("control lock")
    }

    /// The setup code for the first operator, when there is none yet: the configured owner code
    /// or a new one, either for a day. `None` once an operator exists.
    pub fn setup_code(&self) -> Result<Option<String>> {
        let mut control = self.control();
        if control.has_operator()? {
            return Ok(None);
        }
        let code = match &self.shared.config.owner_code {
            Some(code) => code.clone(),
            None => secret::code(3),
        };
        control.replace_setup_code(&secret::hash_code(&code), now() + millis(SETUP_CODE_LIFE))?;
        Ok(Some(code))
    }

    /// Lets the configured owner code sign back in as the owner of a server that has one, and
    /// returns whether it works: once, within a day of the first start that sees it. Without a
    /// configured code, withdraws the one offered earlier.
    pub fn offer_recovery(&self) -> Result<bool> {
        let mut control = self.control();
        let Some(owner) = control.owner()? else { return Ok(false) };
        let hash = self.shared.config.owner_code.as_deref().map(secret::hash_code);
        Ok(control.offer_recovery(hash.as_deref(), &owner.id, now() + millis(SETUP_CODE_LIFE))?)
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

    /// Creates a graph named `name` owned by `owner` and starts hosting it. `id` keeps the id of a
    /// graph the owner already has, so its replica can follow this one.
    pub fn create_graph(&self, owner: &Account, name: &str, id: Option<NodeId>) -> Result<GraphRecord> {
        let name = clean_name(name, "Untitled");
        if let Some(id) = id
            && self.control().graph_id_taken(&id.to_string())?
        {
            return Err(Error::Invalid("a graph with this id exists on the server".into()));
        }
        let staging = self.shared.config.library.join(format!("{STAGING}{}", uuid::Uuid::new_v4().simple()));
        let made = self.make_graph(&staging, id);
        let id = match made {
            Ok(id) => id,
            Err(error) => {
                drop(std::fs::remove_dir_all(&staging));
                return Err(error);
            }
        };
        std::fs::rename(&staging, self.shared.config.library.join(&id)).inspect_err(|_| drop(std::fs::remove_dir_all(&staging)))?;
        // From Here On the Folder Is This Call's: Undo Each Step on Failure.
        let record = match self.control().add_graph(&id, &owner.id, &name, &id) {
            Ok(record) => record,
            Err(error) => {
                drop(self.retire_folder(&id, &self.shared.config.library.join(&id)));
                return Err(error.into());
            }
        };
        if let Err(error) = self.host(&record) {
            self.undo_create(&record);
            return Err(error);
        }
        self.control().audit(Some(&owner.id), None, "graph.create", &id)?;
        Ok(record)
    }

    /// Takes back a graph `create_graph` recorded but could not host: its record and its folder.
    /// What fails here the next start tidies.
    fn undo_create(&self, record: &GraphRecord) {
        let undone = self.control().delete_graph(&record.owner, &record.id).map(drop).map_err(Error::from);
        if let Err(error) = undone.and_then(|()| self.retire(record)) {
            tracing::error!(graph = %record.id, %error, "cannot undo a failed graph creation; the next start tidies it");
        }
    }

    /// Makes a new graph in `staging` that sequences its log; returns its id.
    fn make_graph(&self, staging: &Path, id: Option<NodeId>) -> Result<String> {
        let mut graph = Graph::create(staging)?;
        let workspace = graph.workspace_mut()?;
        if let Some(id) = id {
            workspace.store_mut().adopt_graph_id(id)?;
        }
        workspace.start_hosting()?;
        Ok(graph.id().to_string())
    }

    /// The account of the person whose PC runs this server, made on first use. It owns the graphs
    /// they share from the app.
    pub fn local_owner(&self, name: &str) -> Result<Account> {
        let mut control = self.control();
        if let Some(account) = control.account(LOCAL_OWNER)? {
            return Ok(account);
        }
        Ok(control.create_account(LOCAL_OWNER, &clean_name(name, "Owner"), "", true)?)
    }

    /// Shares the graph `id` that this process has open, behind `host`, as `owner`'s: records it
    /// where it lives, at `database`, and serves it to the accounts it is shared with. The graph
    /// must already sequence its log; see `Workspace::start_hosting`.
    pub fn share_graph(&self, owner: &Account, id: NodeId, name: &str, database: &Path, host: Host) -> Result<SharedGraph> {
        let folder = database.parent().map(std::path::absolute).transpose()?.unwrap_or_default();
        let record = self.control().graph(&id.to_string())?;
        match record {
            Some(record) if record.owner != owner.id => return Err(Error::Invalid("another account owns this graph here".into())),
            Some(_) => {}
            None => drop(self.control().add_graph(&id.to_string(), &owner.id, &clean_name(name, "Untitled"), &folder.to_string_lossy())?),
        }
        self.shared.sync.share(Hosted {
            id,
            name: name.to_owned(),
            files: files_folder(database),
            database: database.to_owned(),
            host,
        })?;
        Ok(SharedGraph { sync: self.shared.sync.clone(), id })
    }

    /// Mints a code that shares `owner`'s graph `graph` with `role` for `uses` people (any number
    /// when `None`) for `days` days (the default when `None`). Returns the code and when it expires.
    pub fn share_code(&self, owner: &str, graph: &str, role: Role, uses: Option<u32>, days: Option<u32>) -> Result<(String, i64)> {
        if role == Role::Owner {
            return Err(Error::Invalid("a share code grants editor or viewer".into()));
        }
        let mut control = self.control();
        if control.graph(graph)?.is_none_or(|record| record.owner != owner) {
            return Err(Error::NotFound);
        }
        let life = days.map_or(SHARE_LIFE, |days| Duration::from_secs(u64::from(days.clamp(1, MAX_SHARE_DAYS)) * 24 * 60 * 60));
        let code = secret::code(3);
        let expires_at = now() + millis(life);
        control.add_share(&secret::hash_code(&code), graph, role, owner, expires_at, uses.map(i64::from))?;
        control.audit(Some(owner), None, "code.share", &format!("{graph} as {role}"))?;
        Ok((code, expires_at))
    }

    /// The people `owner`'s graph `graph` is shared with.
    pub fn members(&self, owner: &str, graph: &str) -> Result<Vec<Member>> {
        let control = self.control();
        if control.graph(graph)?.is_none_or(|record| record.owner != owner) {
            return Err(Error::NotFound);
        }
        Ok(control.members(graph)?)
    }

    /// Stops sharing `owner`'s graph `graph` with `account`.
    pub fn remove_member(&self, owner: &str, graph: &str, account: &str) -> Result<()> {
        let mut control = self.control();
        if control.graph(graph)?.is_none_or(|record| record.owner != owner) || !control.remove_member(graph, account)? {
            return Err(Error::NotFound);
        }
        control.audit(Some(owner), None, "graph.unshare", &format!("{graph} from {account}"))?;
        Ok(())
    }

    /// Everyone `owner` shares a graph with, across all of their graphs.
    pub fn people(&self, owner: &str) -> Result<Vec<Person>> {
        Ok(self.control().people(owner, "", None, usize::MAX)?)
    }

    /// Stops sharing every one of `owner`'s graphs with `account`.
    pub fn remove_person(&self, owner: &str, account: &str) -> Result<()> {
        let mut control = self.control();
        if control.remove_person(owner, account)? == 0 {
            return Err(Error::NotFound);
        }
        control.audit(Some(owner), None, "graph.unshare", &format!("all graphs from {account}"))?;
        Ok(())
    }

    /// Whether `account` owns the server, and so decides who operates it.
    pub fn is_owner(&self, account: &str) -> Result<bool> {
        Ok(self.control().owner()?.is_some_and(|owner| owner.id == account))
    }

    /// Makes `account` an operator, or a member again, as the server's owner `caller`.
    pub fn set_operator(&self, caller: &str, account: &str, operator: bool) -> Result<()> {
        if !self.is_owner(caller)? {
            return Err(Error::Invalid("only the server's owner can change who its admins are".into()));
        }
        if account == caller {
            return Err(Error::Invalid("the server's owner is always an admin".into()));
        }
        let mut control = self.control();
        if control.is_admin(account) {
            return Err(Error::Invalid("the server's settings (KASTALIA_ADMINS) make this account an admin".into()));
        }
        if !control.set_operator(account, operator)? {
            return Err(Error::NotFound);
        }
        let action = if operator { "operator.add" } else { "operator.remove" };
        control.audit(Some(caller), None, action, account)?;
        Ok(())
    }

    /// Whether the settings make `account` an operator, which [`Server::set_operator`] cannot change.
    pub fn operator_locked(&self, account: &str) -> bool {
        self.control().is_admin(account)
    }

    /// The share codes for `owner`'s graphs that can still be redeemed, newest first.
    pub fn shares(&self, owner: &str) -> Result<Vec<Share>> {
        Ok(self.control().shares(owner, "", None, usize::MAX)?)
    }

    /// Withdraws one of `owner`'s share codes, named by its hash.
    pub fn revoke_share(&self, owner: &str, hash: &str) -> Result<()> {
        let mut control = self.control();
        if !control.remove_share(owner, hash)? {
            return Err(Error::NotFound);
        }
        control.audit(Some(owner), None, "code.share.revoke", hash)?;
        Ok(())
    }

    /// `account`'s signed-in devices, newest first.
    pub fn devices(&self, account: &str) -> Result<Vec<Device>> {
        Ok(self.control().devices(account, None, usize::MAX)?)
    }

    /// Signs out `account`'s device `id`.
    pub fn revoke_device(&self, account: &str, id: &str) -> Result<()> {
        let mut control = self.control();
        if !control.revoke_device(account, id)? {
            return Err(Error::NotFound);
        }
        control.audit(Some(account), None, "device.revoke", id)?;
        Ok(())
    }

    /// The live graphs `account` owns or can open, with its role on each, by name.
    pub fn graphs(&self, account: &str) -> Result<Vec<(GraphRecord, Role)>> {
        Ok(self.control().graphs(Some(account), None, usize::MAX)?)
    }

    /// Stops hosting `owner`'s graph `id`; its folder moves aside once its owner thread lets go of
    /// it, or at the next start. `false` when they own no such graph.
    pub fn delete_graph(&self, owner: &str, id: &str) -> Result<bool> {
        let Some(record) = self.control().graph(id)?.filter(|record| record.owner == owner) else { return Ok(false) };
        if !self.control().delete_graph(owner, id)? {
            return Ok(false);
        }
        self.control().audit(Some(owner), None, "graph.delete", id)?;
        if let Some(graph) = NodeId::parse(id) {
            self.shared.sync.unshare(graph);
        }
        let removed = self.shared.hosts.lock().expect("hosts lock").remove(id);
        match removed {
            // Streams Still Following the Graph Can Hold It, So the Call Does Not Wait for Them.
            Some((host, thread)) => {
                let server = self.clone();
                after_release(host, thread, move || {
                    if let Err(error) = server.retire(&record) {
                        tracing::error!(graph = %record.id, %error, "cannot move a deleted graph aside; the next start retries");
                    }
                })?;
            }
            None => self.retire(&record)?,
        }
        Ok(true)
    }

    /// Finishes what a crash interrupted: drops half-made graphs and moves aside the folders of
    /// deleted graphs, such as one deleted while a device still followed it. Every other folder in
    /// the library is left alone: it may be a graph the server does not own.
    fn tidy(&self) -> Result<()> {
        for entry in std::fs::read_dir(&self.shared.config.library)? {
            let entry = entry?;
            if entry.file_name().to_string_lossy().starts_with(STAGING)
                && let Err(error) = std::fs::remove_dir_all(entry.path())
            {
                tracing::warn!(folder = %entry.path().display(), %error, "cannot drop a half-made graph; trying again at the next start");
            }
        }
        // A Folder Something Still Holds Open Waits for the Next Start Rather Than Keep the Server Down.
        let deleted = self.control().deleted_graphs()?;
        for record in deleted {
            if let Err(error) = self.retire(&record) {
                tracing::warn!(graph = %record.id, %error, "cannot move a deleted graph aside; trying again at the next start");
            }
        }
        Ok(())
    }

    /// Moves a deleted graph's folder to the deleted folder, if it is still there and the server
    /// made it. A graph attached from elsewhere keeps its folder.
    fn retire(&self, record: &GraphRecord) -> Result<()> {
        match self.owns_folder(record) {
            true => self.retire_folder(&record.id, &self.graph_folder(record)),
            false => Ok(()),
        }
    }

    fn retire_folder(&self, id: &str, folder: &Path) -> Result<()> {
        if !folder.exists() {
            return Ok(());
        }
        tracing::info!(graph = %id, "moving aside the folder of a deleted graph");
        let deleted = self.shared.config.data.join(DELETED);
        std::fs::create_dir_all(&deleted)?;
        match std::fs::rename(folder, deleted.join(format!("{id}-{}", now()))) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }

    /// Where a graph's folder is: in the library, or where it was attached from.
    fn graph_folder(&self, record: &GraphRecord) -> PathBuf {
        match record.folder.as_str() {
            "" => self.shared.config.library.join(&record.id),
            folder => self.shared.config.library.join(folder),
        }
    }

    /// Whether the server made a graph's folder, inside its library.
    fn owns_folder(&self, record: &GraphRecord) -> bool {
        !Path::new(&record.folder).is_absolute()
    }

    /// Opens a recorded graph and serves it on the sync service.
    fn host(&self, record: &GraphRecord) -> Result<()> {
        let id = NodeId::parse(&record.id).ok_or_else(|| Error::Invalid(format!("bad graph id {}", record.id)))?;
        let folder = self.graph_folder(record);
        let (host, thread) = Host::spawn(Graph::open(&folder)?)?;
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
        self.shared.stop.cancel();
        for id in self.shared.hosts.lock().expect("hosts lock").keys() {
            if let Some(graph) = NodeId::parse(id) {
                self.shared.sync.unshare(graph);
            }
        }
    }

    /// Closes every graph and waits up to `patience` for them all to let go of their files. Blocks.
    pub fn close(&self, patience: Duration) {
        self.stop_serving();
        let hosts: Vec<_> = self.shared.hosts.lock().expect("hosts lock").drain().collect();
        let (released, done) = mpsc::channel();
        let mut busy = HashSet::new();
        for (id, (host, thread)) in hosts {
            let released = released.clone();
            let answer = id.clone();
            match after_release(host, thread, move || drop(released.send(answer))) {
                Ok(()) => drop(busy.insert(id)),
                Err(error) => tracing::warn!(graph = %id, %error, "cannot wait for a graph at shutdown"),
            }
        }
        let deadline = Instant::now() + patience;
        while !busy.is_empty() {
            match done.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(id) => drop(busy.remove(&id)),
                Err(_) => break,
            }
        }
        for id in busy {
            tracing::warn!(graph = %id, "a graph was still busy at shutdown");
        }
    }
}

impl Gate for Members {
    fn admit(&self, request: &tonic::Extensions, graph: NodeId) -> Result<Option<Caller>, Status> {
        let session = request.get::<Session>().ok_or_else(|| Status::unauthenticated("sign in first"))?;
        let role = self.control.lock().expect("control lock").role(&graph.to_string(), &session.account.id);
        let role = role.map_err(|error| Status::unavailable(format!("the server cannot check access right now: {error}")))?;
        Ok(role.map(|role| Caller {
            account: session.account.id.clone(),
            id: session.device.id.clone(),
            name: session.account.name.clone(),
            role,
        }))
    }
}

impl Drop for SharedGraph {
    fn drop(&mut self) {
        self.sync.unshare(self.id);
    }
}

/* === Public Functions === */

/// Milliseconds since the Unix epoch.
pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
}

/* === Private Functions === */

/// Drops this queue to a graph and runs `then` once its owner thread has ended, which happens when
/// the graph's last queue is gone, on a thread of its own.
fn after_release(host: Host, thread: JoinHandle<Graph<'static>>, then: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    drop(host);
    std::thread::Builder::new().name("kastalia-release".into()).spawn(move || {
        drop(thread.join());
        then();
    })?;
    Ok(())
}

fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

/// A name as people typed it, trimmed and capped, or `fallback` when empty.
pub(crate) fn clean_name(name: &str, fallback: &str) -> String {
    let name: String = name.trim().chars().filter(|letter| !letter.is_control()).take(80).collect();
    if name.is_empty() { fallback.to_owned() } else { name }
}
