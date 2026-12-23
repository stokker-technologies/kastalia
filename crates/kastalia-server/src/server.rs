/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The server's state: the account database, the graphs it relays and the sync service that serves
// them. The account database decides who may open each graph: its owner, and the accounts it is
// shared with, each with a role. Relayed graphs live in the graph library, one folder each, as a
// log of sealed operations the server cannot open; graphs shared from the app's device stay where the
// app keeps them.

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

// Third Party Imports
use tokio_util::sync::CancellationToken;
use tonic::Status;

// Local Imports
use crate::agents::Agents;
use crate::config::Config;
use crate::graphs::GraphRoutes;
use crate::relay::{Relays, Released, SyncRouter};
use crate::secret;
use kastalia_domain::NodeId;
use kastalia_engine::Host;
use kastalia_engine::sync::{Caller, Gate, HostService, Hosted};
use kastalia_runtime::files_folder;
use kastalia_storage::Role;
use kastalia_storage::control::{Account, CodeKind, Control, Device, GraphRecord, Member, Rekey, Removal};
use kastalia_storage::relay::Relay;

/* === Constants === */

/// The account database in the data folder.
const CONTROL: &str = "control.db";

/// The account of the person whose device runs the server the app embeds.
const LOCAL_OWNER: &str = "local";

/// How long a share code works unless its maker asks otherwise.
pub(crate) const SHARE_LIFE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The longest a share code can work, in days.
const MAX_SHARE_DAYS: u32 = 365;

/// The most bytes of sealed graph keys a share code keeps: room for the 256 keys a link carries.
const MAX_SEALED_KEYS: usize = 16 * 1024;

/// The name prefix of a graph folder still being made.
const STAGING: &str = ".new-";

/// The device id of the app that runs this server, which signs in to it without a stored device.
const OWN_DEVICE: &str = "this-device";

/// Where deleted graphs go, so an operator can still recover one by hand.
const DELETED: &str = "deleted";
/// How long a deleted graph waits for the streams still following it before the next start has to
/// move its folder aside.
const RELEASE_PATIENCE: Duration = Duration::from_secs(60);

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

/// A graph on the device whose app runs this server: its name there and its database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibraryGraph {
    pub name: String,
    pub database: PathBuf,
}

struct Shared {
    config: Config,

    /// The hash of the token the app that runs this server signs in with, for this run only.
    own_token: RwLock<Option<String>>,

    /// The graphs on the device whose app runs this server; none for a server of its own.
    library: RwLock<Option<Vec<LibraryGraph>>>,
    control: Arc<Mutex<Control>>,
    sync: HostService,
    relays: Relays,
    graphs: GraphRoutes,
    agents: Arc<Agents>,

    /// Cancelled when the server stops serving, which ends agents' open MCP sessions.
    stop: CancellationToken,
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

    #[error("the graph's members or keys changed meanwhile; try again")]
    Stale,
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
                relays: Relays::new(&config.name, Arc::clone(&control), Members { control: Arc::clone(&control) }),
                control,
                graphs: GraphRoutes::default(),
                agents,
                stop: CancellationToken::new(),
                own_token: RwLock::new(None),
                library: RwLock::new(None),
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
        for (record, _) in records.into_iter().filter(|(record, _)| server.owns_folder(record)) {
            if let Err(error) = server.host(&record) {
                tracing::error!(graph = %record.id, %error, "cannot open a hosted graph; it stays offline");
            }
        }
        Ok(server)
    }

    /// Deletes share codes that ran out of time, with the graph keys they carried.
    pub(crate) fn drop_expired(&self) {
        if let Err(error) = self.control().drop_expired() {
            tracing::warn!(%error, "cannot delete expired share codes; trying again later");
        }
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

    /// The host service, which serves graphs shared from the app's device to the devices that follow them.
    pub fn sync(&self) -> &HostService {
        &self.shared.sync
    }

    /// The sync service the server answers: relayed graphs and graphs shared from this device.
    pub(crate) fn sync_router(&self) -> SyncRouter {
        SyncRouter {
            host: self.shared.sync.clone(),
            relays: self.shared.relays.clone(),
        }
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

    /// Signs the app that runs this server in to it, as the person whose device it is, and returns
    /// the token its calls carry. It lasts until the server stops and is never stored, so the app
    /// is not listed among the devices that signed in. The account is [`Server::local_owner`].
    pub fn sign_in_app(&self) -> String {
        let token = secret::token();
        *self.shared.own_token.write().expect("own token lock") = Some(secret::hash(&token));
        token
    }

    /// Whether an app runs this server for its own device, rather than it standing on its own.
    pub(crate) fn is_in_an_app(&self) -> bool {
        self.shared.own_token.read().expect("own token lock").is_some()
    }

    /// The app's own session, when `hash` is of the token [`Server::sign_in_app`] gave it.
    fn app_session(&self, hash: &str) -> Result<Option<Session>> {
        if self.shared.own_token.read().expect("own token lock").as_deref() != Some(hash) {
            return Ok(None);
        }
        let account = self.control().account(LOCAL_OWNER)?;
        Ok(account.map(|account| Session {
            device: Device {
                id: OWN_DEVICE.to_owned(),
                account: account.id.clone(),
                name: account.name.clone(),
                created_at: now(),
                last_used_at: now(),
            },
            account,
        }))
    }

    /// Lists `graphs` as the graphs of the person whose device this server runs on. They stay where
    /// they are: the app opens their files itself, so there is nothing to copy or sync.
    pub fn set_library(&self, graphs: Vec<LibraryGraph>) {
        *self.shared.library.write().expect("library lock") = Some(graphs);
    }

    /// The session a bearer token belongs to, if it is live. An error means the account
    /// database could not answer, not that the token is bad.
    pub fn authenticate(&self, token: &str) -> Result<Option<Session>> {
        let hash = secret::hash(token);
        if let Some(session) = self.app_session(&hash)? {
            return Ok(Some(session));
        }
        let idle = millis(self.shared.config.device_idle);
        let mut control = self.control();
        let Some((device, account)) = control.device_by_token(&hash, idle)? else {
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

    /// Makes a new, empty relayed graph in `staging`; returns its id.
    fn make_graph(&self, staging: &Path, id: Option<NodeId>) -> Result<String> {
        let id = id.unwrap_or_else(NodeId::generate).to_string();
        std::fs::create_dir_all(staging)?;
        drop(Relay::open(staging.join(kastalia_storage::relay::FILE), &id)?);
        Ok(id)
    }

    /// The account of the person whose device runs this server, made on first use. It owns the graphs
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
    /// when `None`) for `days` days (the default when `None`), keeping the graph keys its link
    /// carries, sealed. Returns the code and when it expires.
    pub fn share_code(
        &self, owner: &str, graph: &str, role: Role, uses: Option<u32>, days: Option<u32>, sealed_keys: Option<&[u8]>,
    ) -> Result<(String, i64)> {
        if role == Role::Owner {
            return Err(Error::Invalid("a share code grants editor or viewer".into()));
        }
        if sealed_keys.is_some_and(|sealed| sealed.len() > MAX_SEALED_KEYS) {
            return Err(Error::Invalid("the sealed graph keys are too large".into()));
        }
        let mut control = self.control();
        if control.graph(graph)?.is_none_or(|record| record.owner != owner) {
            return Err(Error::NotFound);
        }
        let life = days.map_or(SHARE_LIFE, |days| Duration::from_secs(u64::from(days.clamp(1, MAX_SHARE_DAYS)) * 24 * 60 * 60));
        let code = secret::code(3);
        let expires_at = now() + millis(life);
        control.add_share(&secret::hash_code(&code), graph, role, owner, expires_at, uses.map(i64::from), sealed_keys)?;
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

    /// Stops sharing `owner`'s graph `graph`, or all of them when `None`, with `account`, moves each
    /// graph in `rekeys` to its new key in the same step, and ends the streams they still follow.
    /// Returns how many share codes ended because they had joined with them.
    pub fn remove_member(&self, owner: &str, graph: Option<&str>, account: &str, rekeys: &[Rekey]) -> Result<usize> {
        let mut control = self.control();
        let (graphs, links) = match control.remove(owner, account, graph, rekeys)? {
            Removal::Removed { graphs, links } => (graphs, links),
            Removal::NotMember => return Err(Error::NotFound),
            Removal::Stale => return Err(Error::Stale),
        };
        control.audit(Some(owner), None, "graph.unshare", &format!("{} from {account}", graph.unwrap_or("all graphs")))?;
        drop(control);
        for graph in &graphs {
            self.shared.relays.access_changed(graph);
            self.shared.sync.access_changed(graph);
        }
        Ok(links)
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

    /// Withdraws one of `owner`'s share codes, named by its hash.
    pub fn revoke_share(&self, owner: &str, hash: &str) -> Result<()> {
        let mut control = self.control();
        if !control.remove_share(owner, hash)? {
            return Err(Error::NotFound);
        }
        control.audit(Some(owner), None, "code.share.revoke", hash)?;
        Ok(())
    }

    /// Up to `limit` of the live graphs `account` owns or can open after the one named and
    /// identified by `after`, with its role on each, by name. For the person whose device this
    /// server runs on, they are the graphs on the device. This reads their files, so call it off
    /// the async threads.
    pub fn graphs(&self, account: &str, after: Option<(&str, &str)>, limit: usize) -> Result<Vec<(GraphRecord, Role)>> {
        let library = self.shared.library.read().expect("library lock").clone();
        let Some(library) = library.filter(|_| account == LOCAL_OWNER) else {
            return Ok(self.control().graphs(Some(account), after, limit)?);
        };
        let mut graphs: Vec<GraphRecord> = library
            .into_iter()
            .filter_map(|graph| {
                // A Graph Whose File Is Gone or Not Made Yet Has No Id to List It By.
                let id = kastalia_storage::Store::id_at(&graph.database).ok()?;
                Some(GraphRecord {
                    id: id.to_string(),
                    owner: account.to_owned(),
                    name: graph.name,
                    created_at: id.created_ms(),
                    folder: graph.database.parent().unwrap_or(Path::new("")).to_string_lossy().into_owned(),
                })
            })
            .filter(|graph| after.is_none_or(|after| (graph.name.as_str(), graph.id.as_str()) > after))
            .collect();
        graphs.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        graphs.truncate(limit);
        Ok(graphs.into_iter().map(|graph| (graph, Role::Owner)).collect())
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
        let released = self.shared.relays.close(id);
        // Streams Still Following the Graph Hold Its Log Open Until They End, and Windows Will Not
        // Move an Open Folder: Wait for Them Off the Call, and Leave the Rest to the Next Start.
        if self.retire(&record).is_err() {
            let server = self.clone();
            std::thread::spawn(move || server.retire_once_released(&record, released.as_ref()));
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

    /// Moves a deleted graph's folder aside once nothing follows it, within `RELEASE_PATIENCE`.
    /// Windows can refuse the move a moment after the last handle closes too, so it keeps trying.
    fn retire_once_released(&self, record: &GraphRecord, released: Option<&Released>) {
        let started = std::time::Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(50));
            if released.is_some_and(Released::held) && started.elapsed() < RELEASE_PATIENCE {
                continue;
            }
            match self.retire(record) {
                Ok(()) => return,
                Err(_) if started.elapsed() < RELEASE_PATIENCE => continue,
                Err(error) => {
                    tracing::warn!(graph = %record.id, %error, "cannot move a deleted graph aside yet; the next start retries");
                    return;
                }
            }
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

    /// Relays a recorded graph on the sync service. A folder from before end-to-end encryption
    /// holds a plaintext graph the server no longer opens: its log starts empty, under a new
    /// generation, so members upload their copies again, sealed.
    fn host(&self, record: &GraphRecord) -> Result<()> {
        NodeId::parse(&record.id).ok_or_else(|| Error::Invalid(format!("bad graph id {}", record.id)))?;
        self.shared.relays.open(&record.id, &record.name, &self.graph_folder(record))
    }

    /// Stops serving every relayed graph, which ends their live streams, so a graceful shutdown is
    /// not held open by devices that follow along.
    pub(crate) fn stop_serving(&self) {
        self.shared.stop.cancel();
        self.shared.relays.close_all();
    }

    /// Closes every relayed graph. Graphs shared from the app's device belong to the app, which closes them.
    pub fn close(&self, _patience: Duration) {
        self.stop_serving();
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

fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

/// A name as people typed it, trimmed and capped, or `fallback` when empty.
pub(crate) fn clean_name(name: &str, fallback: &str) -> String {
    let name: String = name.trim().chars().filter(|letter| !letter.is_control()).take(80).collect();
    if name.trim_end_matches(['.', ' ']).is_empty() || name.contains(['/', '\\']) || name.as_bytes().get(1) == Some(&b':') {
        fallback.to_owned()
    } else {
        name
    }
}

#[test]
fn server_names_refuse_path_components() {
    for name in [".", "..", "/tmp", "a/b", r"a\b", "C:foo", r"\\server\dir"] {
        assert_eq!(clean_name(name, "Untitled"), "Untitled");
    }
    assert_eq!(clean_name(" Notes ", "Untitled"), "Notes");
}
