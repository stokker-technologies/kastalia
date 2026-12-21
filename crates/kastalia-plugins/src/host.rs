/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! One operation catalog per guest because the command service has a fixed wire id.

/* === Imports === */

use std::num::{NonZeroU64, NonZeroUsize};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use harmos_runtime::operations::{CallContext, Capacity, Lane, LaneSet};
use harmos_runtime::plugin::{grpc, manager};
use harmos_runtime::{Application, Identifier, Lifecycle, Runtime, Setup, Startup, config, guest, state, storage};
use harmos_storage::memory::{Backend, RecoveryBackend};
use harmos_storage::{StorageFilesystemSettings, StorageRequestSettings, StorageResponseSettings, StorageSettings, StoreHistory};
use kastalia_protocol::plugin::v1;
use prost::Message;
use tokio::sync::{Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

use crate::grants::Plugin;
use crate::operations::{self, Activation};
use crate::package::{COMPONENT, MIB, Package};
use crate::runtime::{Error, Notice, Result, Services};

/* === Constants === */

const COMMAND_LANE: Lane = Lane::new("commands", Capacity::serial());
const HOST_LANE: Lane = Lane::new("callbacks", Capacity::concurrent(4));
pub(crate) const DEADLINE: Duration = Duration::from_secs(30);

/* === Structs === */

struct Model;

pub(crate) struct Host {
    runtime: Arc<Runtime<Model>>,
    pub active: Arc<Activation>,
    entries: manager::Manager,
    slot: Arc<Semaphore>,
}

/* === Implementations === */

impl Lifecycle for Model {
    type Config = ();
    type Error = std::io::Error;
    type Context = Startup<Self>;

    async fn prepare(_: (), _: &mut Setup<Self>) -> std::io::Result<Self> {
        Ok(Self)
    }
}

impl Application for Model {
    type State = ();
    type Transaction = state::Never;
    type Record = ();
}

impl Drop for Host {
    fn drop(&mut self) {
        self.active.revoke();
    }
}

impl Host {
    pub async fn start(root: &Path, plugin: &Plugin, services: Arc<Services>, notices: mpsc::Sender<Notice>) -> Result<Self> {
        if !plugin.approved() {
            return Err(Error::Denied("approval required"));
        }
        let release = &plugin.current;
        let directory = root.join(&release.manifest.id).join(&release.digest);
        let package = Package::read(&directory)?;
        if package.digest() != release.digest || package.manifest != release.manifest {
            return Err(Error::Denied("installed snapshot changed"));
        }
        let (runtime, entries) = start_runtime(&directory.join("manager")).await?;
        let result = async {
            let generation = register(&runtime, &package).await?;
            crate::settings::project(&entries, &package.manifest, &services.graph).await?;
            Ok(generation)
        }
        .await;
        let generation = match result {
            Ok(generation) => generation,
            Err(e) => {
                runtime.stop().await?;
                return Err(e);
            }
        };
        let weak = Arc::downgrade(&runtime);
        let guest = package.manifest.guest.clone();
        let active = Arc::new(Activation {
            services,
            device: plugin.device_key.clone(),
            ready: Box::new(move |expected| {
                weak.upgrade().and_then(|runtime| runtime.plugin.status(&guest)).is_some_and(|s| {
                    s.state == guest::PluginState::Ready && s.generation.map(guest::PluginGeneration::get) == Some(expected)
                })
            }),
            manifest: package.manifest,
            generation: generation.get(),
            notices: Mutex::new(Some(notices)),
            badges: Default::default(),
            cancelled: Default::default(),
        });
        Ok(Self {
            runtime,
            entries,
            active,
            slot: Arc::new(Semaphore::new(1)),
        })
    }

    pub fn invoke(
        &self, request: &v1::InvokeCommandRequest, cancel: CancellationToken, deadline: tokio::time::Instant,
    ) -> Result<tokio::task::JoinHandle<Result<v1::InvokeCommandResponse>>> {
        if cancel.is_cancelled() || !self.active.live() {
            return Err(Error::Cancelled);
        }
        let permit = self.slot.clone().try_acquire_owned().map_err(|_| Error::Busy)?;
        let surface = match request.surface() {
            v1::Surface::Slash => crate::Surface::Slash,
            v1::Surface::Palette => crate::Surface::Palette,
            v1::Surface::Page => crate::Surface::Page,
            _ => return Err(Error::Invalid("unknown surface")),
        };
        if request.selection.len() > 100
            || request.encoded_len() > MIB
            || !self
                .active
                .manifest
                .contributes
                .commands
                .iter()
                .any(|command| command.id == request.command && command.surfaces.contains(&surface))
        {
            return Err(Error::Denied("invalid command context"));
        }
        let active = self.active.clone();
        let runtime = self.runtime.clone();
        let entries = self.entries.clone();
        let encoded = request.encode_to_vec();
        Ok(tokio::spawn(async move {
            // Keep this host drainable independently of the manager's package permit.
            let permit = Arc::new(permit);
            let mut command = operations::Invocation {
                active: active.clone(),
                cancel: cancel.clone(),
                deadline,
                permit: Arc::downgrade(&permit),
                settings: Default::default(),
            };
            let interrupted = async {
                tokio::select! {
                    biased;
                    _ = tokio::time::sleep_until(deadline) => Error::Timeout,
                    _ = active.services.queue.closed() => Error::Cancelled,
                    _ = active.cancelled.cancelled() => Error::Cancelled,
                    _ = cancel.cancelled() => Error::Cancelled,
                }
            };
            tokio::pin!(interrupted);
            command.settings = tokio::select! {
                biased;
                reason = &mut interrupted => return Err(reason),
                projected = command.project(&entries) => Arc::new(projected?),
            };
            let _callbacks = cancel.clone().drop_guard();
            let mut context = CallContext::default();
            context.insert(command).map_err(Error::host)?;
            let operations = runtime.operations.with_context(context);
            let mut invocation = operations.submit_encoded(operations::COMMAND, encoded)?;
            let reason = tokio::select! {
                biased;
                reason = &mut interrupted => reason,
                response = &mut invocation => {
                    return v1::InvokeCommandResponse::decode(response?.as_slice()).map_err(Error::host);
                },
            };
            cancel.cancel();
            invocation.request_cancel();
            let _ = invocation.settle().await;
            Err(reason)
        }))
    }

    pub fn is_current(&self, notice: &Notice) -> bool {
        self.active.live()
            && self.active.services.graph.graph_id() == notice.graph
            && self.active.manifest.guest == notice.guest
            && self.active.generation == notice.generation
    }

    pub async fn stop(self) -> Result<()> {
        self.active.revoke();
        // Harmos removal fences calls but does not request cancellation. Drain the
        // single command slot after signalling it and before retiring the guest.
        let _idle = self.slot.acquire().await.expect("command semaphore stays open");
        let removed = self.runtime.plugin.remove(&self.active.manifest.guest).await;
        self.runtime.stop().await?;
        removed?;
        Ok(())
    }
}

/* === Public Functions === */

pub(crate) fn limits() -> config::PluginGuestSettings {
    config::PluginGuestSettings {
        component_bytes: nz(COMPONENT),
        memory_bytes: nz(64 * MIB),
        fuel: NonZeroU64::new(100_000_000).unwrap(),
        ..Default::default()
    }
}

pub(crate) async fn inspect(package: &Package) -> Result<()> {
    let stamped = harmos_runtime::bundle::guest_registration(&package.component).map_err(Error::host)?;
    let inspected = guest::inspect(&package.component, limits()).await.map_err(Error::host)?;
    if inspected != stamped {
        return Err(Error::Denied("component registration differs from stamp"));
    }
    operations::verify(&package.manifest, &inspected)
}

/* === Private Functions === */

async fn register(runtime: &Runtime<Model>, package: &Package) -> Result<guest::PluginGeneration> {
    let stamped = harmos_runtime::bundle::guest_registration(&package.component).map_err(Error::host)?;
    operations::verify(&package.manifest, &stamped)?;
    let host = guest::Host::with_settings(runtime, limits()).map_err(Error::host)?;
    let loaded = host.load(&package.component).map_err(Error::host)?;
    let declaration = loaded.declaration();
    let settings = config::PluginSettings {
        host_operations: declaration.contracts.requires.iter().map(|req| req.contract.operation().id.clone()).collect(),
        initialization_timeout: DEADLINE,
        shutdown_timeout: Duration::from_secs(5),
        encoding_memory_bytes: nz(4 * MIB),
        ..Default::default()
    };
    runtime.plugin.register_guest(loaded, settings, COMMAND_LANE).await?;
    runtime.plugin.initialize().await?;
    runtime
        .plugin
        .status(&package.manifest.guest)
        .filter(|s| s.state == guest::PluginState::Ready)
        .and_then(|s| s.generation)
        .ok_or(Error::Denied("guest failed to start"))
}

async fn start_runtime(directory: &Path) -> Result<(Arc<Runtime<Model>>, manager::Manager)> {
    std::fs::create_dir_all(directory)?;
    let catalog = manager::catalog();
    let history = StoreHistory {
        store: Identifier::new("plugins").map_err(Error::host)?,
        epoch: Identifier::new("session").map_err(Error::host)?,
    };
    let backends = storage::StorageBackends {
        primary: Arc::new(Backend::with_catalog(catalog.clone(), history.clone())),
        state: Arc::new(RecoveryBackend::new(history)),
    };
    let storage = storage::StorageManager::with_catalog(
        catalog,
        backends,
        StorageSettings {
            transfer: Default::default(),
            policy: Default::default(),
            filesystem: StorageFilesystemSettings {
                poll_interval: Duration::from_secs(1),
                max_entries: nz(256),
                event_capacity: nz(32),
            },
            request: StorageRequestSettings {
                max_file_productions: nz(8),
                max_mutation_receipts: nz(32),
                max_pending_queries: nz(16),
                max_active_queries: nz(4),
                max_pending_write_batches: nz(16),
                max_active_file_operations: nz(1),
                max_pending_write_bytes: nz(16 * MIB),
            },
            response: StorageResponseSettings {
                batch_rows: nz(64),
                batch_bytes: nz(64 * 1024),
            },
        },
    )
    .map_err(Error::host)?;
    let entries = manager::Manager::new(
        storage.clone(),
        manager::PluginManagerSettings {
            state: Default::default(),
            namespace: "kastalia".into(),
            directory: directory.into(),
            target: format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS),
            placement: grpc::PlacementSettings {
                reconnect_delay: Duration::from_secs(1),
                stop_grace: Duration::from_secs(5),
                stream_window: nz(4),
                interval_window: Duration::from_secs(1),
                interval_lag: Default::default(),
            },
            bundle: Default::default(),
            entries: nz(1),
            create_receipts: nz(16),
            registry_bytes: nz(4 * MIB),
            command_capacity: nz(16),
            retained_cuts: nz(16),
            watch_capacity: nz(16),
            response_bytes: nz(4 * MIB),
        },
    )
    .map_err(Error::host)?;
    let registration = operations::registration(HOST_LANE)?;
    let lanes = LaneSet::new([COMMAND_LANE, HOST_LANE])?;
    let runtime = Runtime::<Model>::start_with((), (), |setup| {
        setup.settings().storage(&storage).plugins(entries.clone()).lanes(lanes).with_registration(registration).operation_settings(
            config::OperationSettings {
                queued: nz(16),
                lifecycle_queued: nz(4),
                preparation_bytes: Some(nz(16 * MIB)),
            },
        );
        setup.catalog(harmos_operations::storage_catalog(), Lane::default());
    })
    .await
    .map_err(Error::host)?;
    let runtime = Arc::new(runtime);
    if let Err(error) = entries.start(&runtime).await {
        runtime.stop().await?;
        return Err(Error::host(error));
    }
    Ok((runtime, entries))
}

fn nz(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).unwrap()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unauthenticated_host_call() {
        let directory = tempfile::tempdir_in(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target")).unwrap();
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap().block_on(async {
            let (runtime, _entries) = start_runtime(directory.path()).await.unwrap();
            let request = v1::ShowMessageRequest {
                severity: v1::Severity::Info as i32,
                text: "fixture".into(),
            };
            let outcome = runtime.operations.call_encoded("kastalia.host.v1.HostService/ShowMessage", request.encode_to_vec()).await;
            assert!(outcome.is_err());
            runtime.stop().await.unwrap();
        });
    }
}
