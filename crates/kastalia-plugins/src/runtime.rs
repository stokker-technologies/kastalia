/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Headless, graph-scoped desktop API. Await calls without holding a workspace borrow.

/* === Re-Exports === */

pub use crate::grants::{Grant, Plugin, Release};
pub use crate::operations::EvaluationContext;

/* === Imports === */

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use kastalia_engine::model::BlockInfo;
use kastalia_protocol::plugin::v1::{AnkiNote, InvokeCommandRequest, InvokeCommandResponse, SetBadgeRequest, ShowMessageRequest};
use kastalia_registry::{Saved, Secrets};
use kastalia_runtime::workspace::PluginSettings;
use tokio::runtime::{Builder, Runtime};
use tokio::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;

use crate::grants::Registry;
use crate::host::{self, Host};
use crate::package::Package;

/* === Type Aliases === */

pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
type PostCheck = dyn Fn(&kastalia_protocol::plugin::v1::HttpPostJsonRequest) -> Result<()> + Send + Sync;

/* === Structs === */

pub struct Manager {
    executor: Executor,
    state: Arc<Mutex<State>>,
    running: Arc<Running>,
}

// Admission must not wait behind the state lock while a host is being replaced.
#[derive(Default)]
struct Running(std::sync::Mutex<BTreeSet<String>>);

struct PackagePermit {
    running: Arc<Running>,
    id: String,
}

// An async caller may cancel open or drop the manager inside another runtime.
struct Executor(Option<Runtime>);

#[derive(Debug)]
pub struct Notice {
    pub package: String,
    pub guest: String,
    pub generation: u64,
    pub graph: kastalia_domain::NodeId,
    pub message: ShowMessageRequest,
    /// When present, update or clear this badge instead of showing a message.
    pub badge: Option<SetBadgeRequest>,
}

/// Return one result per immutable block snapshot, in input order. A successful
/// block yields zero or more notes in document order, each with its own fingerprint.
pub trait AnkiEvaluator: Send + Sync {
    fn evaluate(&self, blocks: &[BlockInfo], context: &EvaluationContext<'_>) -> Vec<std::result::Result<Vec<AnkiNote>, String>>;
}

pub struct UnavailableEvaluator;

impl AnkiEvaluator for UnavailableEvaluator {
    fn evaluate(&self, blocks: &[BlockInfo], _: &EvaluationContext<'_>) -> Vec<std::result::Result<Vec<AnkiNote>, String>> {
        vec![Err("Anki note evaluation is not available".into()); blocks.len()]
    }
}

pub(crate) struct Services {
    pub graph: Arc<PluginSettings>,
    pub queue: kastalia_engine::Host,
    pub evaluator: Arc<dyn AnkiEvaluator>,
    #[cfg(test)]
    pub check_post: Option<Box<PostCheck>>,
}

/// Additional restrictions on the normal approval and developer mode checks.
pub struct Policy {
    pub developer_mode: bool,
    pub install: bool,
    pub allows: Box<PackageMatcher>,
}

/// Package id, publisher pinned to this release (if any), and its SHA-256.
pub type PackageMatcher = dyn Fn(&str, Option<&str>, &str) -> bool + Send + Sync;

impl Policy {
    fn blocked(&self, plugin: &Plugin) -> bool {
        let release = &plugin.current;
        let publisher = plugin.grant.as_ref().filter(|grant| grant.digest == release.digest).and_then(|grant| grant.publisher.as_deref());
        !(self.allows)(&release.manifest.id, publisher, &release.digest)
    }
}

struct State {
    services: Arc<Services>,
    secrets: Arc<dyn Secrets>,
    registry: Registry,
    policy: Policy,
    hosts: BTreeMap<String, Host>,
    notices: mpsc::Sender<Notice>,
    diagnostics: Vec<Diagnostic>,
}

/* === Enums === */

/// Per-package failures independent of the result of a registry change.
#[derive(Debug)]
pub enum Diagnostic {
    Incompatible { package: String, digest: String, reason: String },
    Startup { package: String, error: Error },
    Shutdown { package: String, error: Error },
    Credential { package: String, error: Error },
    Files { package: String, error: Error },
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("plugin stopped but registry change was not saved: {0}")]
    Persistence(#[source] Box<Error>),
    #[error(transparent)]
    Manifest(#[from] crate::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Archive(#[from] zip::result::ZipError),
    #[error(transparent)]
    Registry(#[from] serde_json::Error),
    #[error(transparent)]
    Random(#[from] getrandom::Error),
    #[error(transparent)]
    Executor(#[from] tokio::task::JoinError),
    #[error(transparent)]
    Runtime(#[from] Box<harmos_runtime::Error>),
    #[error("{message}")]
    Command {
        code: String,
        message: String,
        #[source]
        source: Box<harmos_runtime::Error>,
    },
    #[error(transparent)]
    Workspace(#[from] kastalia_runtime::Error),
    #[error(transparent)]
    Secret(#[from] kastalia_registry::Error),
    #[error("plugin host: {0}")]
    Host(String),
    #[error("invalid package: {0}")]
    Invalid(&'static str),
    #[error("plugin denied: {0}")]
    Denied(&'static str),
    #[error("plugin invocation cancelled")]
    Cancelled,
    #[error("stale plugin input")]
    Stale,
    #[error(transparent)]
    Graph(#[from] kastalia_engine::Error),
    #[error("{0} is not available")]
    Unavailable(String),
    #[error("the Harmos settings receipt log is full")]
    ProjectionFull,
    #[error("plugin already running a command")]
    Busy,
    #[error("command deadline exceeded")]
    Timeout,
}

enum Change {
    Approve(String),
    Enable,
    Reload,
    Disable,
    Revoke,
    Uninstall,
}

/* === Implementations === */

impl Error {
    pub(crate) fn host(error: impl std::fmt::Display) -> Self {
        Self::Host(error.to_string())
    }
}

impl From<harmos_runtime::Error> for Error {
    fn from(error: harmos_runtime::Error) -> Self {
        if let Some(failure) = error.failure() {
            let failure = harmos_protocol::model::Failure::from(failure);
            return Self::Command {
                code: failure.code,
                message: failure.message,
                source: Box::new(error),
            };
        }
        Self::Runtime(Box::new(error))
    }
}

impl Running {
    fn acquire(self: &Arc<Self>, id: &str) -> Result<PackagePermit> {
        if !self.0.lock().expect("running commands").insert(id.to_owned()) {
            return Err(Error::Busy);
        }
        Ok(PackagePermit { running: self.clone(), id: id.to_owned() })
    }
}

impl Drop for PackagePermit {
    fn drop(&mut self) {
        self.running.0.lock().expect("running commands").remove(&self.id);
    }
}

impl PackagePermit {
    async fn settle(
        self, task: tokio::task::JoinHandle<Result<InvokeCommandResponse>>,
        rollover: impl AsyncFnOnce(&str) -> Result<InvokeCommandResponse>,
    ) -> Result<InvokeCommandResponse> {
        match task.await? {
            Err(Error::ProjectionFull) => rollover(&self.id).await,
            result => result,
        }
    }
}

impl Manager {
    /// Pass the app data directory, local registration identity and the workspace’s live settings handle.
    /// Developer mode must be explicitly enabled for unsigned installs and execution.
    pub async fn open(
        data: PathBuf, registration: String, graph: PluginSettings, queue: kastalia_engine::Host, policy: Policy,
    ) -> Result<(Self, mpsc::Receiver<Notice>)> {
        Self::open_with_evaluator(data, registration, graph, queue, policy, Arc::new(UnavailableEvaluator)).await
    }

    pub async fn open_with_evaluator(
        data: PathBuf, registration: String, graph: PluginSettings, queue: kastalia_engine::Host, policy: Policy,
        evaluator: Arc<dyn AnkiEvaluator>,
    ) -> Result<(Self, mpsc::Receiver<Notice>)> {
        Self::open_with_secrets(data, registration, graph, queue, policy, Arc::new(kastalia_registry::Keychain::default()), evaluator).await
    }

    pub(crate) async fn open_with_secrets(
        data: PathBuf, registration: String, graph: PluginSettings, queue: kastalia_engine::Host, policy: Policy,
        secrets: Arc<dyn Secrets>, evaluator: Arc<dyn AnkiEvaluator>,
    ) -> Result<(Self, mpsc::Receiver<Notice>)> {
        let executor = Executor(Some(Builder::new_multi_thread().worker_threads(2).thread_name("kastalia-plugins").enable_all().build()?));
        let (notices, receiver) = mpsc::channel(64);
        let state = executor
            .get()
            .spawn(async move {
                let registry = Registry::open(&data, &registration, &graph.graph_id().to_string())?;
                let mut state = State {
                    registry,
                    services: Arc::new(Services {
                        graph: Arc::new(graph),
                        queue,
                        evaluator,
                        #[cfg(test)]
                        check_post: None,
                    }),
                    secrets,
                    policy,
                    hosts: BTreeMap::new(),
                    notices,
                    diagnostics: Vec::new(),
                };
                for (id, plugin) in &state.registry.plugins {
                    for release in plugin.releases() {
                        if let Some(reason) = &release.incompatible {
                            state.diagnostics.push(Diagnostic::Incompatible {
                                package: id.clone(),
                                digest: release.digest.clone(),
                                reason: reason.clone(),
                            });
                        }
                    }
                    if state.policy.developer_mode && plugin.enabled && !state.policy.blocked(plugin) {
                        match Host::start(&state.registry.packages(), plugin, state.services.clone(), state.notices.clone()).await {
                            Ok(host) => {
                                state.hosts.insert(id.clone(), host);
                            }
                            Err(error) => state.diagnostics.push(Diagnostic::Startup { package: id.clone(), error }),
                        }
                    }
                }
                Ok::<_, Error>(state)
            })
            .await??;
        Ok((
            Self {
                executor,
                state: Arc::new(Mutex::new(state)),
                running: Arc::default(),
            },
            receiver,
        ))
    }

    /// One optional credential per local plugin installation. No guest operation returns its bytes.
    pub async fn set_secret(&self, id: &str, secret: String) -> Result<Saved> {
        self.credential(id, move |secrets, key| Ok(secrets.set(key, &secret)?)).await
    }

    pub async fn has_secret(&self, id: &str) -> Result<bool> {
        self.credential(id, |secrets, key| Ok(secrets.get(key).is_some())).await
    }

    pub async fn clear_secret(&self, id: &str) -> Result<()> {
        self.credential(id, |secrets, key| Ok(secrets.delete(key)?)).await
    }

    async fn credential<T: Send + 'static>(
        &self, id: &str, action: impl FnOnce(&dyn Secrets, &str) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let state = self.state.clone();
        let id = id.to_owned();
        self.executor
            .get()
            .spawn_blocking(move || {
                let state = state.blocking_lock();
                let key = state.registry.secret_key(&id)?;
                action(state.secrets.as_ref(), &key)
            })
            .await?
    }

    pub async fn list(&self) -> Vec<Plugin> {
        let state = self.state.lock().await;
        state
            .registry
            .plugins
            .values()
            .cloned()
            .map(|mut plugin| {
                plugin.blocked = state.policy.blocked(&plugin);
                if plugin.blocked {
                    plugin.enabled = false;
                }
                plugin
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) async fn check_posts(&self, check: Box<PostCheck>) {
        let mut state = self.state.lock().await;
        Arc::get_mut(&mut state.services).expect("set before activating guests").check_post = Some(check);
    }

    /// Package IDs whose guests have a live activation in this session.
    pub async fn running(&self) -> BTreeSet<String> {
        let state = self.state.lock().await;
        state.hosts.iter().filter(|(_, host)| host.active.live()).map(|(id, _)| id.clone()).collect()
    }

    /// Drain startup and housekeeping failures after opening or changing packages.
    pub async fn take_diagnostics(&self) -> Vec<Diagnostic> {
        std::mem::take(&mut self.state.lock().await.diagnostics)
    }

    pub async fn pending_approval(&self, id: &str) -> Result<Option<Release>> {
        Ok(self.state.lock().await.registry.get(id)?.pending_approval().cloned())
    }

    /// Snapshot an unsigned development package. Show a warning before calling this.
    /// Installing an update leaves the last approved release running until approval.
    pub async fn install_local(&self, path: PathBuf) -> Result<Plugin> {
        self.install(path, false).await
    }

    /// The pack may supply a missing package, but cannot replace a user's release or approve one.
    pub async fn install_bundled(&self, path: PathBuf) -> Result<Plugin> {
        self.install(path, true).await
    }

    async fn install(&self, path: PathBuf, bundled: bool) -> Result<Plugin> {
        let state = self.state.clone();
        self.executor.get().spawn(async move { state.lock().await.install(path, bundled).await }).await?
    }

    /// Approve exactly the snapshot reviewed. New installations still need enable().
    pub async fn approve(&self, id: &str, digest: &str) -> Result<()> {
        self.change(id, Change::Approve(digest.into())).await
    }
    pub async fn enable(&self, id: &str) -> Result<()> {
        self.change(id, Change::Enable).await
    }
    pub async fn disable(&self, id: &str) -> Result<()> {
        self.change(id, Change::Disable).await
    }
    pub async fn revoke(&self, id: &str) -> Result<()> {
        self.change(id, Change::Revoke).await
    }
    /// Restart the approved snapshot. To refresh from source call install_local first.
    pub async fn reload(&self, id: &str) -> Result<()> {
        self.change(id, Change::Reload).await
    }
    pub async fn uninstall(&self, id: &str) -> Result<()> {
        self.change(id, Change::Uninstall).await
    }

    async fn change(&self, id: &str, change: Change) -> Result<()> {
        let state = self.state.clone();
        let id = id.to_owned();
        self.executor.get().spawn(async move { state.lock().await.change(&id, change).await }).await?
    }

    /// Dropping the future cancels pending callbacks, including jobs already queued.
    pub async fn invoke(&self, id: &str, command: InvokeCommandRequest) -> Result<InvokeCommandResponse> {
        let state = self.state.clone();
        let permit = self.running.acquire(id)?;
        let cancel = CancellationToken::new();
        let _guard = cancel.clone().drop_guard();
        let deadline = tokio::time::Instant::now() + host::DEADLINE;
        self.executor
            .get()
            .spawn(async move {
                // A timeout can stop awaiting an invocation, but must never interrupt
                // the registry commit or teardown during receipt-log rollover.
                let run = tokio::spawn(async move {
                    // This task survives caller cancellation and timeout until settlement.
                    let (active, task) = {
                        let state = state.lock().await;
                        let host = state.hosts.get(&permit.id).ok_or(Error::Denied("plugin inactive"))?;
                        (host.active.clone(), host.invoke(&command, cancel.clone(), deadline)?)
                    };
                    permit
                        .settle(task, async |id| {
                            // Rebuild a full receipt log only if this activation is still current.
                            let retry = {
                                let mut state = state.lock().await;
                                if cancel.is_cancelled()
                                    || !active.live()
                                    || !state.hosts.get(id).is_some_and(|host| Arc::ptr_eq(&active, &host.active))
                                {
                                    return Err(Error::Cancelled);
                                }
                                if tokio::time::Instant::now() >= deadline {
                                    return Err(Error::Timeout);
                                }
                                state.change(id, Change::Reload).await?;
                                state.hosts[id].invoke(&command, cancel.clone(), deadline)?
                            };
                            retry.await?
                        })
                        .await
                });
                tokio::time::timeout_at(deadline, run).await.map_err(|_| Error::Timeout)??
            })
            .await?
    }

    /// The current badge for this graph, package and block. Activation changes discard all badges.
    pub async fn badge(&self, package: &str, block: kastalia_domain::NodeId) -> Option<SetBadgeRequest> {
        let state = self.state.lock().await;
        let active = &state.hosts.get(package)?.active;
        if !active.live() {
            return None;
        }
        active.badges.lock().expect("plugin badges").get(&block).cloned()
    }

    /// Check queued messages again before displaying them.
    pub async fn is_current(&self, notice: &Notice) -> bool {
        self.state.lock().await.hosts.get(&notice.package).is_some_and(|host| host.is_current(notice))
    }

    /// Stop all guests without changing persistent enablement.
    pub async fn close(self) -> Result<()> {
        let state = self.state.clone();
        self.executor
            .get()
            .spawn(async move {
                let mut state = state.lock().await;
                let hosts = std::mem::take(&mut state.hosts);
                for host in hosts.values() {
                    host.active.revoke();
                }
                let mut result = Ok(());
                for host in hosts.into_values() {
                    result = result.and(host.stop().await);
                }
                result
            })
            .await?
    }
}

impl Executor {
    fn get(&self) -> &Runtime {
        self.0.as_ref().expect("open executor")
    }
}

impl Drop for Executor {
    fn drop(&mut self) {
        if let Some(executor) = self.0.take() {
            executor.shutdown_background();
        }
    }
}

impl State {
    fn require_developer(&self) -> Result<()> {
        if !self.policy.developer_mode {
            return Err(Error::Denied("unsigned plugins require developer mode"));
        }
        Ok(())
    }

    async fn install(&mut self, path: PathBuf, bundled: bool) -> Result<Plugin> {
        if !bundled && !self.policy.install {
            return Err(Error::Denied("plugin installation is disabled by your organization"));
        }
        self.require_developer()?;
        let package = Package::read(&path)?;
        let manifest = &package.manifest;
        let id = &manifest.id;
        let release = Release::new(&package);
        if !(self.policy.allows)(id, None, &release.digest) {
            return Err(Error::Denied("blocked by your organization"));
        }
        if bundled && let Some(existing) = self.registry.plugins.get(id) {
            return Ok(existing.clone());
        }
        if self.registry.plugins.iter().any(|(other, plugin)| (other == id) != (plugin.current.manifest.guest == manifest.guest)) {
            return Err(Error::Invalid("package and guest mapping conflict"));
        }
        host::inspect(&package).await?;
        let plugin = if let Some(existing) = self.registry.plugins.get(id) {
            let mut plugin = existing.clone();
            plugin.pending = (plugin.current.digest != release.digest).then_some(release);
            plugin
        } else {
            Plugin::new(release)?
        };
        package.stage(&self.registry.packages().join(id))?;
        self.registry.save(id, Some(plugin.clone()))?;
        self.cleanup(id, false);
        Ok(plugin)
    }

    async fn change(&mut self, id: &str, change: Change) -> Result<()> {
        let installed = self.registry.get(id)?;
        let mut plugin = installed.clone();
        match change {
            Change::Disable | Change::Revoke | Change::Uninstall => return self.deactivate(id, plugin, change).await,
            Change::Approve(digest) => plugin.approve(&digest)?,
            Change::Enable => plugin.enabled = true,
            Change::Reload if !plugin.enabled => return Err(Error::Denied("plugin disabled")),
            Change::Reload => {}
        }
        self.require_developer()?;
        if self.policy.blocked(&plugin) {
            return Err(Error::Denied("blocked by your organization"));
        }
        if plugin.current.incompatible.is_some() {
            return Err(Error::Denied("incompatible plugin release"));
        }
        // Only the clone has the proposed release and grant. Validate disabled
        // updates in isolation too, without publishing a command target.
        let candidate = if plugin.enabled || plugin.current.digest != installed.current.digest {
            let host = Host::start(&self.registry.packages(), &plugin, self.services.clone(), self.notices.clone()).await?;
            if plugin.enabled {
                Some(host)
            } else {
                host.stop().await?;
                None
            }
        } else {
            None
        };
        // Registry rename is the commit point. The state lock excludes dispatch
        // until the new host is published. Cleanup cannot roll back a commit.
        if let Err(error) = self.registry.save(id, Some(plugin)) {
            if let Some(host) = candidate {
                self.retire(id, host).await;
            }
            return Err(error);
        }
        if let Some(host) = candidate
            && let Some(previous) = self.hosts.insert(id.to_owned(), host)
        {
            self.retire(id, previous).await;
        }
        self.cleanup(id, false);
        Ok(())
    }

    async fn deactivate(&mut self, id: &str, mut plugin: Plugin, change: Change) -> Result<()> {
        if let Some(host) = self.hosts.remove(id) {
            self.retire(id, host).await;
        }
        plugin.enabled = false;
        if !matches!(change, Change::Disable) {
            plugin.grant = None;
        }
        // On write failure keep the session fail-closed and the record retryable,
        // even for uninstall. Never delete files still referenced on disk.
        let uninstall = matches!(change, Change::Uninstall);
        let credential = uninstall.then(|| self.registry.secret_key(id)).transpose()?;
        self.registry.plugins.insert(id.into(), plugin.clone());
        self.registry.save(id, (!uninstall).then_some(plugin)).map_err(|e| Error::Persistence(Box::new(e)))?;
        if let Some(key) = credential {
            let secrets = self.secrets.clone();
            if let Err(error) = tokio::task::spawn_blocking(move || secrets.delete(&key)).await? {
                self.diagnostics.push(Diagnostic::Credential { package: id.into(), error: error.into() });
            }
        }
        self.cleanup(id, uninstall);
        Ok(())
    }

    async fn retire(&mut self, id: &str, host: Host) {
        if let Err(error) = host.stop().await {
            self.diagnostics.push(Diagnostic::Shutdown { package: id.into(), error });
        }
    }

    fn cleanup(&mut self, id: &str, uninstall: bool) {
        let result = if uninstall { fs_remove_package(&self.registry, id) } else { self.registry.prune(id) };
        if let Err(error) = result {
            self.diagnostics.push(Diagnostic::Files { package: id.into(), error });
        }
    }
}

/* === Private Functions === */

fn fs_remove_package(registry: &Registry, id: &str) -> Result<()> {
    // id came from a validated record, never directly from a request path.
    match std::fs::remove_dir_all(registry.packages().join(id)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => Ok(result?),
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rollover_excludes_commands() {
        let running = Arc::new(Running::default());
        let permit = running.acquire("notes").unwrap();
        let task = tokio::spawn(async { Err(Error::ProjectionFull) });
        permit
            .settle(task, async |id| {
                // The original host task has exited, but reload and retry still own admission.
                assert!(matches!(running.acquire(id), Err(Error::Busy)));
                let _other = running.acquire("other").unwrap();
                tokio::task::yield_now().await;
                assert!(matches!(running.acquire(id), Err(Error::Busy)));
                Ok(Default::default())
            })
            .await
            .unwrap();
        assert!(running.acquire("notes").is_ok());
    }
}
