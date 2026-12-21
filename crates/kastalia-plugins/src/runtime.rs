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

/* === Imports === */

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use kastalia_protocol::plugin::v1::{InvokeCommandRequest, ShowMessageRequest};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::{Mutex, mpsc};

use crate::grants::Registry;
use crate::host::{self, Host};
use crate::package::Package;

/* === Type Aliases === */

pub type Result<T> = std::result::Result<T, Error>;

/* === Structs === */

pub struct Manager {
    executor: Executor,
    state: Arc<Mutex<State>>,
}

// An async caller may cancel open or drop the manager inside another runtime.
struct Executor(Option<Runtime>);

#[derive(Debug)]
pub struct Notice {
    pub package: String,
    pub guest: String,
    pub generation: u64,
    pub message: ShowMessageRequest,
}

struct State {
    registry: Registry,
    developer_mode: bool,
    hosts: BTreeMap<String, Host>,
    notices: mpsc::Sender<Notice>,
    diagnostics: Vec<Diagnostic>,
}

/* === Enums === */

/// Per-package failures independent of the result of a registry change.
#[derive(Debug)]
pub enum Diagnostic {
    Startup { package: String, error: Error },
    Shutdown { package: String, error: Error },
    Cleanup { package: String, error: Error },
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
        message: String,
        #[source]
        source: Box<harmos_runtime::Error>,
    },
    #[error("plugin host: {0}")]
    Host(String),
    #[error("invalid package: {0}")]
    Invalid(&'static str),
    #[error("plugin denied: {0}")]
    Denied(&'static str),
    #[error("{0} is not available yet")]
    Unavailable(String),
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
            let message = harmos_protocol::model::Failure::from(failure).message;
            return Self::Command { message, source: Box::new(error) };
        }
        Self::Runtime(Box::new(error))
    }
}

impl Manager {
    /// Pass the app data directory, local registration identity and immutable graph id.
    /// Developer mode must be explicitly enabled for unsigned installs and execution.
    pub async fn open(data: PathBuf, registration: String, graph: String, developer_mode: bool) -> Result<(Self, mpsc::Receiver<Notice>)> {
        let executor = Executor(Some(Builder::new_multi_thread().worker_threads(2).thread_name("kastalia-plugins").enable_all().build()?));
        let (notices, receiver) = mpsc::channel(64);
        let state = executor
            .get()
            .spawn(async move {
                let registry = Registry::open(&data, &registration, &graph)?;
                let mut state = State {
                    registry,
                    developer_mode,
                    hosts: BTreeMap::new(),
                    notices,
                    diagnostics: Vec::new(),
                };
                if developer_mode {
                    for (id, plugin) in &state.registry.plugins {
                        if plugin.enabled {
                            match Host::start(&state.registry.packages(), plugin, state.notices.clone()).await {
                                Ok(host) => {
                                    state.hosts.insert(id.clone(), host);
                                }
                                Err(error) => state.diagnostics.push(Diagnostic::Startup { package: id.clone(), error }),
                            }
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
            },
            receiver,
        ))
    }

    pub async fn list(&self) -> Vec<Plugin> {
        self.state.lock().await.registry.plugins.values().cloned().collect()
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
        let state = self.state.clone();
        self.executor.get().spawn(async move { state.lock().await.install(path).await }).await?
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

    pub async fn invoke(&self, id: &str, command: InvokeCommandRequest) -> Result<()> {
        let state = self.state.clone();
        let id = id.to_owned();
        let task = self
            .executor
            .get()
            .spawn(async move { state.lock().await.hosts.get(&id).ok_or(Error::Denied("plugin inactive"))?.invoke(command) })
            .await??;
        task.await?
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
        if !self.developer_mode {
            return Err(Error::Denied("unsigned plugins require developer mode"));
        }
        Ok(())
    }

    async fn install(&mut self, path: PathBuf) -> Result<Plugin> {
        self.require_developer()?;
        let package = Package::read(&path)?;
        let manifest = &package.manifest;
        let id = &manifest.id;
        if self.registry.plugins.iter().any(|(other, plugin)| (other == id) != (plugin.current.manifest.guest == manifest.guest)) {
            return Err(Error::Invalid("package and guest mapping conflict"));
        }
        host::inspect(&package).await?;
        let release = Release::new(&package);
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
        // Only the clone has the proposed release and grant. Validate disabled
        // updates in isolation too, without publishing a command target.
        let candidate = if plugin.enabled || plugin.current.digest != installed.current.digest {
            let host = Host::start(&self.registry.packages(), &plugin, self.notices.clone()).await?;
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
        self.registry.plugins.insert(id.into(), plugin.clone());
        self.registry.save(id, (!uninstall).then_some(plugin)).map_err(|e| Error::Persistence(Box::new(e)))?;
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
            self.diagnostics.push(Diagnostic::Cleanup { package: id.into(), error });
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
