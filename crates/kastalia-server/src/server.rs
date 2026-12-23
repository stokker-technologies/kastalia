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
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// Third Party Imports
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tonic::Status;

// Local Imports
use crate::agents::Agents;
use crate::config::Config;
use crate::graphs::GraphRoutes;
use crate::login::{self, Logins};
use crate::plans::Quota;
use crate::relay::{Relays, Released, SyncRouter};
use crate::secret;
use kastalia_domain::NodeId;
use kastalia_engine::Host;
use kastalia_engine::sync::{Caller, Gate, HostService, Hosted};
use kastalia_runtime::files_folder;
use kastalia_storage::control::{self, Account, Change, Changed, CodeKind, Control, Device, GraphRecord, Keys};
use kastalia_storage::relay::Relay;

/* === Constants === */

/// The account database in the data folder.
const CONTROL: &str = "control.db";

/// The account of the person whose device runs the server the app embeds.
pub const LOCAL_OWNER: &str = "local";

/// The name prefix of a graph folder still being made.
const STAGING: &str = ".new-";

/// The device id of the app that runs this server, which signs in to it without a stored device.
pub const OWN_DEVICE: &str = "this-device";

/// Where deleted graphs go, so an operator can still recover one by hand.
const DELETED: &str = "deleted";

/// Where a server puts the data of a version it cannot carry over.
const OLD: &str = "old";

/// How long a deleted graph waits for the streams still following it before the next start has to
/// move its folder aside.
const RELEASE_PATIENCE: Duration = Duration::from_secs(60);

/// How long a printed setup code works.
const SETUP_CODE_LIFE: Duration = Duration::from_secs(24 * 60 * 60);

/// How long what the login service said about someone counts before it is asked again.
const LOGIN_FRESH: Duration = Duration::from_secs(24 * 60 * 60);

/// How long after it last asked a device still counts as showing its code. It asks every 2 seconds.
pub(crate) const CODE_PATIENCE: Duration = Duration::from_secs(10);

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

    /// The hash of the token the app that runs this server signs in with, for this run only.
    own_token: RwLock<Option<String>>,

    control: Arc<Mutex<Control>>,
    sync: HostService,
    relays: Relays,
    quota: Arc<Quota>,

    /// People's logins, on a server with a login service.
    logins: Option<Logins>,

    /// Woken when a device that logged in starts or stops waiting for a device of its account.
    waiting: watch::Sender<()>,

    /// When each device that shows a code last asked about it, by the hash of its request.
    asking: Mutex<HashMap<String, Instant>>,
    graphs: GraphRoutes,
    agents: Arc<Agents>,

    /// Cancelled when the server stops serving, which ends agents' open MCP sessions.
    stop: CancellationToken,
}

/// Admits signed-in accounts to the graphs they own or that are shared with them.
struct Members(Arc<Mutex<Control>>);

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
                let old = set_aside(&config)?;
                std::fs::create_dir_all(&config.library)?;
                let mut control = Control::open(config.data.join(CONTROL))?;
                if let Some(old) = old {
                    control.adopt_agents(&old.join(CONTROL))?;
                }
                control
            }
        };
        for id in control.set_admins(&config.admins)? {
            tracing::warn!(%id, "no account has this admin id");
        }
        let agents = Arc::new(Agents::load(control.agent_tokens()?));
        let control = Arc::new(Mutex::new(control));
        let logins = match (&config.provider, &config.url) {
            (Some(provider), Some(url)) => Some(Logins::new(provider.clone(), url).map_err(|error| Error::Invalid(error.to_string()))?),
            _ => None,
        };
        let quota = Arc::new(Quota::new(config.plans.clone(), Arc::clone(&control)));
        let server = Self {
            shared: Arc::new(Shared {
                sync: HostService::new(&config.name, Members(Arc::clone(&control))),
                relays: Relays::new(&config.name, Arc::clone(&control), Members(Arc::clone(&control)), Arc::clone(&quota)),
                quota,
                logins,
                waiting: watch::channel(()).0,
                asking: Mutex::default(),
                control,
                graphs: GraphRoutes::default(),
                agents,
                stop: CancellationToken::new(),
                own_token: RwLock::new(None),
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
        let records = server.control().all_graphs()?;
        for record in records.into_iter().filter(|record| server.owns_folder(record)) {
            if let Err(error) = server.host(&record) {
                tracing::error!(graph = %record.id, %error, "cannot open a hosted graph; it stays offline");
            }
        }
        Ok(server)
    }

    /// Deletes what ran out of time: share links, replaced keys, accounts whose owner deleted them 30
    /// days ago or never came back, and graphs a plan that ended no longer keeps.
    pub(crate) fn drop_expired(&self) {
        let delete = || -> Result<()> {
            self.control().drop_expired()?;
            let accounts = self.control().accounts_to_delete()?;
            accounts.iter().try_for_each(|account| self.delete_account(account))?;
            for account in self.shared.quota.unused(now())? {
                tracing::info!(%account, "deleting an account nobody used");
                self.delete_account(&account)?;
            }
            for (owner, graph) in self.shared.quota.overdue(now())? {
                tracing::info!(%graph, "deleting a graph beyond what its owner's plan kept");
                self.delete_graph(&owner, &graph)?;
            }
            Ok(())
        };
        if let Err(error) = delete() {
            tracing::warn!(%error, "cannot delete what expired; trying again later");
        }
        // Someone Whose Access Just Ended May Still Follow Along.
        self.access_changed();
    }

    /// Asks the login service again about everyone it was not asked about for a day, so a plan that
    /// ended or changed counts here.
    pub(crate) async fn check_logins(&self) {
        let Some(logins) = &self.shared.logins else { return };
        let due = self.control().logins_to_check(now() - millis(LOGIN_FRESH));
        for login in due.inspect_err(|error| tracing::warn!(%error, "cannot read the logins")).unwrap_or_default() {
            if self.stopping().is_cancelled() {
                return;
            }
            match self.renew_login(logins, &login.account).await {
                Ok(()) | Err(login::Error::Ended) => {}
                Err(error) => {
                    // Down or Set Up Wrong: Everyone Keeps What They Have Until It Answers.
                    tracing::warn!(%error, "cannot ask the login service about plans; trying again in an hour");
                    return;
                }
            }
        }
    }

    /// Asks the login service about the login of `account` again.
    pub(crate) async fn renew_login(&self, logins: &Logins, account: &str) -> Result<(), login::Error> {
        let kept = |result: kastalia_storage::Result<()>| {
            if let Err(error) = result {
                tracing::error!(%error, "cannot keep what the login service said");
            }
        };
        let latest = || self.control().login_of(account).inspect_err(|error| tracing::error!(%error, "cannot read a login")).ok().flatten();
        let renewed = logins.renew(latest, |who| kept(self.control().renew_login(account, &who.token, &who.plan))).await;
        if matches!(renewed, Err(login::Error::Ended)) {
            kept(self.control().lapse_login(account));
        }
        renewed
    }

    pub(crate) fn logins(&self) -> Option<&Logins> {
        self.shared.logins.as_ref()
    }

    pub(crate) fn quota(&self) -> &Quota {
        &self.shared.quota
    }

    /// The bytes the graphs of `account` take up here.
    pub(crate) fn used(&self, account: &str) -> Result<u64> {
        Ok(self.shared.quota.used(&self.shared.relays, account)?)
    }

    /// The bytes a graph takes up here.
    pub(crate) fn size(&self, graph: &str) -> u64 {
        self.shared.relays.size(graph)
    }

    /// Tells the devices that may be asked for a code that one starts or stops waiting.
    pub(crate) fn waiting_changed(&self) {
        self.shared.waiting.send_replace(());
    }

    /// Notes that the device behind `request` shows its code now.
    pub(crate) fn asks(&self, request: &str) {
        let mut asking = self.shared.asking.lock().unwrap_or_else(PoisonError::into_inner);
        asking.retain(|_, asked| asked.elapsed() < CODE_PATIENCE);
        let news = asking.insert(request.to_owned(), Instant::now()).is_none();
        drop(asking);
        if news {
            self.waiting_changed();
        }
    }

    /// Whether a device that logged in as `account` shows a code now. One that was closed stops
    /// asking about its code, which would otherwise count until it expires.
    pub(crate) fn is_wanted(&self, account: &str) -> kastalia_storage::Result<bool> {
        let wanted = self.control().wanted(account)?;
        let asking = self.shared.asking.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(wanted.iter().any(|request| asking.get(request).is_some_and(|asked| asked.elapsed() < CODE_PATIENCE)))
    }

    pub(crate) fn waiting(&self) -> watch::Receiver<()> {
        self.shared.waiting.subscribe()
    }

    /// Ends the live streams of everyone who may no longer open what they follow.
    pub(crate) fn access_changed(&self) {
        self.shared.relays.access_changed();
        self.shared.sync.access_changed();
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

    /// The setup code that makes the server's owner, when it has none yet: the configured owner
    /// code or a new one, either for a day. `None` once there is an owner.
    pub fn setup_code(&self) -> Result<Option<String>> {
        let mut control = self.control();
        if control.has_owner()? {
            return Ok(None);
        }
        let code = match &self.shared.config.owner_code {
            Some(code) => code.clone(),
            None => secret::code(3),
        };
        control.offer_setup_code(Some(&secret::hash_code(&code)), now() + millis(SETUP_CODE_LIFE), false)?;
        Ok(Some(code))
    }

    /// Lets the configured owner code make a new owner on a server that has one, such as when the
    /// owner lost every device and the Recovery Phrase, and returns whether it works: once, within
    /// a day of the first start that sees it. Without a configured code, withdraws the one offered
    /// earlier.
    pub fn offer_takeover(&self) -> Result<bool> {
        let hash = self.shared.config.owner_code.as_deref().map(secret::hash_code);
        Ok(self.control().offer_setup_code(hash.as_deref(), now() + millis(SETUP_CODE_LIFE), true)?)
    }

    /// Mints a one-time code of `kind` that works for `life`.
    pub fn mint_code(&self, kind: CodeKind, operator: bool, life: Duration) -> Result<(String, i64)> {
        let code = secret::code(2);
        let expires_at = now() + millis(life);
        self.control().add_code(&secret::hash_code(&code), kind, operator, expires_at)?;
        Ok((code, expires_at))
    }

    /// Signs the app that runs this server in to it, as the person whose device it is, and returns
    /// the token its calls carry. It lasts until the server stops and is never stored, so the app
    /// is not listed among the devices that signed in. The account is [`Server::set_owner_keys`]'s.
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
                name: Vec::new(),
                signing: Vec::new(),
                exchange: Vec::new(),
                enrollment: Vec::new(),
                sealed_key: None,
                created_at: now(),
                last_used_at: now(),
            },
            account,
        }))
    }

    /// The server's permanent id.
    pub fn id(&self) -> Result<String> {
        Ok(self.control().server_id()?)
    }

    /// Sets the keys of the person whose device runs this server, and returns their account. It owns
    /// the graphs they share from the app.
    pub fn set_owner_keys(&self, keys: &Keys) -> Result<Account> {
        Ok(self.control().set_own_account(LOCAL_OWNER, keys)?)
    }

    /// Sets what to call the accounts on graphs shared from this device, by account id.
    pub fn set_names(&self, names: HashMap<String, String>) {
        self.shared.sync.set_names(names);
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

    /// Puts `owner`'s graph `id` on the server as `change` describes it, and starts relaying it. A
    /// graph that [`Server::share_graph`] serves from where it lives only gets its member list.
    pub fn create_graph(&self, owner: &Account, id: NodeId, change: Change) -> Result<()> {
        let id = id.to_string();
        let served =
            self.control().graph(&id)?.is_some_and(|record| owner.id == LOCAL_OWNER && record.owner == owner.id && record.version == 0);
        if served {
            return self.change_graphs(&owner.id, &[change]);
        }
        if self.control().graph_id_taken(&id)? {
            return Err(Error::Invalid("a graph with this id exists on the server".into()));
        }
        let folder = self.shared.config.library.join(&id);
        let staging = self.shared.config.library.join(format!("{STAGING}{}", uuid::Uuid::new_v4().simple()));
        if let Err(error) = make_graph(&staging, &id) {
            drop(std::fs::remove_dir_all(&staging));
            return Err(error);
        }
        std::fs::rename(&staging, &folder).inspect_err(|_| drop(std::fs::remove_dir_all(&staging)))?;
        // From Here On the Folder Is This Call's: Undo Each Step on Failure.
        if let Err(error) = self.control().add_graph(&id, &owner.id, &id) {
            drop(self.retire_folder(&id, &folder));
            return Err(error.into());
        }
        let made = self.change_graphs(&owner.id, std::slice::from_ref(&change)).and_then(|()| {
            let record = self.control().graph(&id)?.ok_or(Error::NotFound)?;
            self.host(&record)
        });
        if let Err(error) = made {
            self.undo_create(&owner.id, &id);
            return Err(error);
        }
        Ok(self.control().audit(Some(&owner.id), None, "graph.create", &id)?)
    }

    /// Takes back a graph `create_graph` recorded but could not host: its record and its folder.
    /// What fails here the next start tidies.
    fn undo_create(&self, owner: &str, id: &str) {
        if let Err(error) = self.delete_graph(owner, id) {
            tracing::error!(graph = %id, %error, "cannot undo a failed graph creation; the next start tidies it");
        }
    }

    /// Shares the graph `id` that this process has open, behind `host`, as the graph of the person
    /// whose device this is: records it where it lives, at `database`, and serves it to the accounts
    /// its member list names. The graph must already sequence its log; see
    /// `Workspace::start_hosting`.
    pub fn share_graph(&self, id: NodeId, name: &str, database: &Path, host: Host) -> Result<SharedGraph> {
        let folder = database.parent().map(std::path::absolute).transpose()?.unwrap_or_default();
        let record = self.control().graph(&id.to_string())?;
        match record {
            Some(record) if record.owner != LOCAL_OWNER => return Err(Error::Invalid("another account owns this graph here".into())),
            Some(_) => {}
            None => self.control().add_graph(&id.to_string(), LOCAL_OWNER, &folder.to_string_lossy())?,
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

    /// Applies `owner`'s signed changes to who may open its graphs, all of them or none, and ends
    /// the streams of whoever lost access.
    pub fn change_graphs(&self, owner: &str, changes: &[Change]) -> Result<()> {
        let mut control = self.control();
        match control.change_graphs(owner, changes)? {
            Changed::Done => {}
            Changed::NotOwner => return Err(Error::NotFound),
            Changed::Stale => return Err(Error::Stale),
        }
        for Change { graph, list, removed, .. } in changes {
            if let Some(list) = list {
                let detail = format!("{graph} list {} with {} members, {} removed", list.version, list.members.len(), removed.len());
                control.audit(Some(owner), None, "graph.members", &detail)?;
            }
        }
        drop(control);
        self.access_changed();
        Ok(())
    }

    /// Deletes an account, its graphs on the server and everything kept for it.
    pub fn delete_account(&self, account: &str) -> Result<()> {
        let owned = self.control().all_graphs()?;
        for graph in owned.iter().filter(|graph| graph.owner == account) {
            self.delete_graph(account, &graph.id)?;
        }
        self.control().delete_account(account)?;
        self.control().audit(None, None, "account.gone", account)?;
        self.access_changed();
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

    /// Relays a recorded graph on the sync service.
    fn host(&self, record: &GraphRecord) -> Result<()> {
        NodeId::parse(&record.id).ok_or_else(|| Error::Invalid(format!("bad graph id {}", record.id)))?;
        self.shared.relays.open(&record.id, &self.graph_folder(record))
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
        let control = self.0.lock().expect("control lock");
        let (account, device) = (&session.account.id, &session.device.id);
        // Streams Ask Again When Access Changes, and Their Device May Be Signed Out by Then.
        let role = match device == OWN_DEVICE {
            true => Ok(true),
            false => control.is_signed_in(device),
        };
        let role = role.and_then(|live| if live { control.role(&graph.to_string(), account) } else { Ok(None) });
        let role = role.map_err(|error| Status::unavailable(format!("the server cannot check access right now: {error}")))?;
        Ok(role.map(|role| Caller {
            account: account.clone(),
            id: device.clone(),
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

/// Makes room for this version when the data folder holds an older one, whose accounts, keys and
/// sealed graphs cannot be carried over: moves them to a dated folder in `old`, from where an
/// operator can bring them back, and returns it. The graphs of an app's own server are the person's
/// files and stay where they are.
fn set_aside(config: &Config) -> Result<Option<PathBuf>> {
    let database = config.data.join(CONTROL);
    let Some(found) = Control::version_at(&database)?.filter(|found| (1..control::OLDEST).contains(found)) else { return Ok(None) };
    let old = config.data.join(OLD).join(format!("version-{found}-{}", now()));
    std::fs::create_dir_all(&old)?;
    if config.open_graphs && config.library.exists() {
        std::fs::rename(&config.library, old.join("graphs"))?;
    }
    // The Database Goes Last, So a Move That Fails Halfway Is Tried Again at the Next Start.
    for suffix in ["-wal", "-shm", ""] {
        let from = config.data.join(format!("{CONTROL}{suffix}"));
        if from.exists() {
            std::fs::rename(from, old.join(format!("{CONTROL}{suffix}")))?;
        }
    }
    tracing::warn!(folder = %old.display(), "this version has new accounts and keys, so the server starts empty; the old data is kept here");
    Ok(Some(old))
}

/// Makes a new, empty log for the graph `id` in `folder`.
fn make_graph(folder: &Path, id: &str) -> Result<()> {
    std::fs::create_dir_all(folder)?;
    drop(Relay::open(folder.join(kastalia_storage::relay::FILE), id)?);
    Ok(())
}

fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}
