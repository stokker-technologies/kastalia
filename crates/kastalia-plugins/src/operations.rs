/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Harmos supplies the caller scope. Only the host can insert the local activation into a call.

/* === Imports === */

use std::sync::{Arc, Mutex, Weak};

use harmos_protocol::model;
use harmos_runtime::guest::PluginScope;
use harmos_runtime::operations::{ExecutionContext, Lane, ProtobufOperation, Registration, ServingError, Visibility};
use kastalia_engine::{Access, Graph, Outcome, host::PluginOrigin, service};
use kastalia_protocol::graph::v1 as graph;
use kastalia_protocol::plugin::{DESCRIPTORS, v1};
use prost::Message;
use tokio::sync::{OwnedSemaphorePermit, mpsc};
use tokio_util::sync::CancellationToken;

use crate::Manifest;
use crate::runtime::{Error, Notice, Result, Services};

/* === Constants === */

pub(crate) const COMMAND: &str = "kastalia.plugin.v1.PluginService/InvokeCommand";
const GRAPH: &str = "kastalia.host.v1.GraphService/";

/* === Macros === */

macro_rules! operations {
    ($($service:ident.$name:ident($request:path, $response:path, $handler:ident)),+ $(,)?) => {
        $(
            struct $name;
            impl ProtobufOperation for $name {
                type Request = $request;
                type Response = $response;
                type Endpoints = ();
                const ID: &'static str = concat!("kastalia.host.v1.", stringify!($service), "/", stringify!($name));
                const POLICY: harmos_runtime::OperationPolicy = harmos_operations::host::POLICY;
                const VISIBILITY: Visibility = Visibility::Public;

                async fn run(context: ExecutionContext, request: Self::Request, _: &()) -> std::result::Result<Self::Response,ServingError> {
                    async {
                        let command = authorize(&context, Self::ID)?;
                        let result = tokio::select! {
                            biased;
                            _ = tokio::time::sleep_until(command.deadline) => Err(Error::Timeout),
                            _ = command.cancel.cancelled() => Err(Error::Cancelled),
                            _ = command.active.cancelled.cancelled() => Err(Error::Cancelled),
                            _ = command.active.services.queue.closed() => Err(Error::Cancelled),
                            result = $handler(command, Self::ID, request) => result,
                        }?;
                        command.check(Self::ID)?;
                        Ok(result)
                    }.await.map_err(|error| failure(Self::ID, error))
                }
            }
        )+
        pub(crate) fn registration(lane: Lane) -> Result<Registration> {
            Ok(Registration::new(lane)$(.protobuf::<$name>()?)+)
        }
    }
}

operations! {
    HostService.HttpPostJson(v1::HttpPostJsonRequest, v1::HttpPostJsonResponse, post),
    HostService.ReadAttachment(v1::ReadAttachmentRequest, v1::ReadAttachmentResponse, attachment),
    HostService.EvaluateAnkiNotes(v1::EvaluateAnkiNotesRequest, v1::EvaluateAnkiNotesResponse, evaluate),
    HostService.GetOwnProperties(v1::GetOwnPropertiesRequest, v1::GetOwnPropertiesResponse, get_own),
    HostService.SetOwnProperties(v1::SetOwnPropertiesRequest, v1::SetOwnPropertiesResponse, set_own),
    HostService.GetSettings(v1::GetSettingsRequest, v1::GetSettingsResponse, get_settings),
    HostService.SetBadge(v1::SetBadgeRequest, v1::SetBadgeResponse, set_badge),
    HostService.ShowMessage(v1::ShowMessageRequest, v1::ShowMessageResponse, show_message),
    GraphService.GetBlock(graph::GetBlockRequest, graph::GetBlockResponse, get_block),
    GraphService.GetTree(graph::GetTreeRequest, graph::GetTreeResponse, get_tree),
    GraphService.GetPage(graph::GetPageRequest, graph::GetPageResponse, get_page),
    GraphService.QueryBlocks(graph::QueryBlocksRequest, graph::QueryBlocksResponse, query_blocks),
    GraphService.ListChildren(graph::ListChildrenRequest, graph::ListChildrenResponse, list_children),
    GraphService.Search(graph::SearchRequest, graph::SearchResponse, search),
    GraphService.SetContent(graph::SetContentRequest, graph::SetContentResponse, set_content),
}

macro_rules! graph_call {
    ($name:ident, $access:ident, $request:ident, $response:ident) => {
        async fn $name(command: &Invocation, id: &'static str, request: graph::$request) -> Result<graph::$response> {
            command.job(id, Access::$access, move |graph, _| Ok(service::$name(graph, request)?)).await
        }
    };
}

graph_call!(get_block, Read, GetBlockRequest, GetBlockResponse);
graph_call!(get_page, Read, GetPageRequest, GetPageResponse);
graph_call!(set_content, Write, SetContentRequest, SetContentResponse);

/* === Structs === */

#[derive(Clone)]
pub(crate) struct Invocation {
    pub active: Arc<Activation>,
    pub cancel: CancellationToken,
    pub deadline: tokio::time::Instant,
    pub settings: Arc<v1::GetSettingsResponse>,
    pub permit: Weak<OwnedSemaphorePermit>,
}

/// Long evaluations should check for interruption between stages and bound I/O by the deadline.
pub struct EvaluationContext<'a>(&'a Invocation);

pub(crate) struct Activation {
    pub manifest: Manifest,
    pub generation: u64,
    pub device: String,
    pub services: Arc<Services>,
    pub ready: Box<dyn Fn(u64) -> bool + Send + Sync>,
    pub notices: Mutex<Option<mpsc::Sender<Notice>>>,
    // Each activation is already scoped to one graph and package.
    pub badges: Mutex<std::collections::BTreeMap<kastalia_domain::NodeId, v1::SetBadgeRequest>>,
    pub cancelled: CancellationToken,
}

/* === Implementations === */

impl Activation {
    pub fn revoke(&self) {
        self.cancelled.cancel();
        self.notices.lock().expect("notice sender").take();
    }

    pub fn live(&self) -> bool {
        !self.services.queue.is_closed() && !self.cancelled.is_cancelled() && (self.ready)(self.generation)
    }

    fn notify(&self, message: v1::ShowMessageRequest, badge: Option<v1::SetBadgeRequest>) -> Result<()> {
        let sender = self.notices.lock().expect("notice sender");
        sender
            .as_ref()
            .ok_or(Error::Cancelled)?
            .try_send(Notice {
                graph: self.services.graph.graph_id(),
                package: self.manifest.id.clone(),
                guest: self.manifest.guest.clone(),
                generation: self.generation,
                message,
                badge,
            })
            .map_err(|_| Error::Unavailable("notice channel".into()))
    }
}

impl EvaluationContext<'_> {
    pub fn deadline(&self) -> tokio::time::Instant {
        self.0.deadline
    }

    pub fn check(&self) -> Result<()> {
        self.0.check(EvaluateAnkiNotes::ID)
    }
}

impl Invocation {
    fn check(&self, id: &str) -> Result<()> {
        if !allowed(&self.active.manifest, id) {
            return Err(Error::Denied("operation not granted"));
        }
        if tokio::time::Instant::now() >= self.deadline {
            return Err(Error::Timeout);
        }
        if self.cancel.is_cancelled() || !self.active.live() {
            return Err(Error::Cancelled);
        }
        Ok(())
    }

    async fn blocking<R: Send + 'static>(
        &self, id: &'static str, work: impl FnOnce(&Invocation) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        let permit = self.permit.upgrade().ok_or(Error::Cancelled)?;
        let command = self.clone();
        tokio::task::spawn_blocking(move || {
            // Dropping the join handle cannot interrupt a synchronous read or evaluator.
            let _permit = permit;
            command.check(id)?;
            let result = work(&command);
            command.check(id)?;
            result
        })
        .await?
    }

    async fn job<R: Send + 'static>(
        &self, id: &'static str, access: Access, call: impl FnOnce(&mut Graph<'_>, &Activation) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        self.check(id)?;
        let active = self.active.clone();
        let cancel = self.cancel.clone();
        let deadline = self.deadline;
        let origin = PluginOrigin {
            session: active.services.graph.clone(),
            package: active.manifest.id.clone(),
            generation: active.generation,
            authorized: Box::new(move |generation| {
                generation == active.generation
                    && !cancel.is_cancelled()
                    && tokio::time::Instant::now() < deadline
                    && active.live()
                    && allowed(&active.manifest, id)
            }),
        };
        let active = self.active.clone();
        match self.active.services.queue.run_plugin(origin, access, move |graph| call(graph, &active)).await {
            Some(Outcome::Ran(result)) => result,
            _ => Err(Error::Cancelled),
        }
    }

    pub async fn project(&self, entries: &harmos_runtime::plugin::manager::Manager) -> Result<v1::GetSettingsResponse> {
        let desired = self
            .job(GetSettings::ID, Access::Read, |graph, active| crate::settings::capture(&active.manifest, graph.workspace_mut()?))
            .await?;
        crate::settings::project_values(entries, &self.active.manifest, desired).await
    }
}

/* === Private Functions === */

// Only report public failure details to guests. Workspace and network errors may
// otherwise include paths, credentials or internal implementation details.
fn failure(operation: &str, error: Error) -> ServingError {
    use model::Classification;
    let (classification, code, message) = match error {
        Error::Cancelled => (Classification::Cancelled, "cancelled", "Invocation cancelled"),
        Error::Timeout => (Classification::TimedOut, "timeout", "Deadline exceeded"),
        Error::Stale => (Classification::Refused, "stale", "Stale input"),
        Error::Denied(reason) => (Classification::Refused, "denied", reason),
        Error::Graph(kastalia_engine::Error::Denied(_)) => (Classification::Refused, "denied", "Graph operation denied"),
        Error::Graph(kastalia_engine::Error::Missing { .. } | kastalia_engine::Error::Refused(_) | kastalia_engine::Error::Invalid(_)) => {
            (Classification::Invalid, "invalid", "Invalid graph request")
        }
        _ => (Classification::Permanent, "unavailable", "Host operation unavailable"),
    };
    ServingError::Handler(harmos_operations::Failure::from(model::Failure {
        classification: classification as i32,
        code: code.into(),
        message: message.into(),
        operation: operation.into(),
        plugin: "host".into(),
        ..Default::default()
    }))
}

fn authorize<'a>(context: &'a ExecutionContext, id: &str) -> Result<&'a Invocation> {
    let scope = context.resource::<PluginScope>().map_err(|_| Error::Denied("missing caller scope"))?;
    let command = context.call.get::<Invocation>().ok_or(Error::Denied("missing activation"))?;
    let active = &command.active;
    if !scope.is_ready() || scope.owner() != active.manifest.guest || scope.generation().get() != active.generation {
        return Err(Error::Denied("unauthorized caller"));
    }
    command.check(id)?;
    Ok(command)
}

// Queries have an explicit limit. For whole outlines and sibling lists, refuse
// oversized results rather than returning an apparently complete partial snapshot.
async fn search(command: &Invocation, id: &'static str, mut request: graph::SearchRequest) -> Result<graph::SearchResponse> {
    request.limit = request.limit.min(100);
    command.job(id, Access::Read, move |graph, _| Ok(service::search(graph, request)?)).await
}

async fn query_blocks(
    command: &Invocation, id: &'static str, mut request: graph::QueryBlocksRequest,
) -> Result<graph::QueryBlocksResponse> {
    let query = request.query.get_or_insert_default();
    if query.limit == 0 || query.limit > 100 {
        query.limit = 100;
    }
    command.job(id, Access::Read, move |graph, _| Ok(service::query_blocks(graph, request)?)).await
}

async fn get_tree(command: &Invocation, id: &'static str, request: graph::GetTreeRequest) -> Result<graph::GetTreeResponse> {
    command
        .job(id, Access::Read, move |graph, _| {
            let page = kastalia_engine::convert::id(&request.page)?;
            if graph.workspace_mut()?.read(|g| g.block_count(page)) > 100 {
                return Err(Error::Denied("too many blocks"));
            }
            Ok(service::get_tree(graph, request)?)
        })
        .await
}

async fn list_children(command: &Invocation, id: &'static str, request: graph::ListChildrenRequest) -> Result<graph::ListChildrenResponse> {
    command
        .job(id, Access::Read, move |graph, _| {
            let parent = kastalia_engine::convert::id(&request.parent)?;
            if graph.workspace_mut()?.read(|g| g.node(parent).is_some_and(|n| n.children.len() > 100)) {
                return Err(Error::Denied("too many blocks"));
            }
            Ok(service::list_children(graph, request)?)
        })
        .await
}

async fn post(command: &Invocation, id: &str, request: v1::HttpPostJsonRequest) -> Result<v1::HttpPostJsonResponse> {
    #[cfg(test)]
    if let Some(check) = &command.active.services.check_post {
        check(&request)?;
    }
    crate::http::post(&command.active.manifest.permissions.network, request, || command.check(id)).await
}

async fn get_settings(command: &Invocation, _: &str, _: v1::GetSettingsRequest) -> Result<v1::GetSettingsResponse> {
    Ok((*command.settings).clone())
}

async fn get_own(command: &Invocation, id: &'static str, request: v1::GetOwnPropertiesRequest) -> Result<v1::GetOwnPropertiesResponse> {
    if request.blocks.len() > 100 {
        return Err(Error::Denied("too many blocks"));
    }
    command.job(id, Access::Read, move |graph, active| Ok(graph.get_own_properties(&active.manifest.id, &active.device, &request)?)).await
}

async fn set_own(command: &Invocation, id: &'static str, request: v1::SetOwnPropertiesRequest) -> Result<v1::SetOwnPropertiesResponse> {
    if request.changes.len() > 100 {
        return Err(Error::Denied("too many changes"));
    }
    command
        .job(id, Access::Write, move |graph, active| {
            if request.expected_revision != graph.workspace_mut()?.revision() {
                return Err(Error::Stale);
            }
            Ok(graph.set_own_properties(&active.manifest.id, &active.device, request)?)
        })
        .await
}

async fn attachment(command: &Invocation, id: &'static str, request: v1::ReadAttachmentRequest) -> Result<v1::ReadAttachmentResponse> {
    let (file, read, request) = command
        .job(id, Access::Read, move |graph, _| {
            let file = graph.attachment(&request)?;
            let read = graph.attachment_reader(&file)?;
            Ok((file, read, request))
        })
        .await?;
    let data = command.blocking(id, move |_| Ok(read()?)).await?;
    let file = command
        .job(id, Access::Read, move |graph, _| {
            if graph.attachment(&request).as_ref().ok() != Some(&file) {
                return Err(Error::Stale);
            }
            Ok(file)
        })
        .await?;
    Ok(v1::ReadAttachmentResponse {
        name: file.name,
        media_type: file.mime,
        sha256: file.hash,
        data,
    })
}

async fn evaluate(command: &Invocation, id: &'static str, request: v1::EvaluateAnkiNotesRequest) -> Result<v1::EvaluateAnkiNotesResponse> {
    if request.blocks.len() > 100 {
        return Err(Error::Denied("too many blocks"));
    }
    let (revision, inputs, blocks) = command
        .job(id, Access::Read, move |graph, _| {
            let mut blocks = Vec::new();
            let mut inputs = Vec::with_capacity(request.blocks.len());
            for block in request.blocks {
                let input = kastalia_engine::convert::id(&block).ok().and_then(|id| graph.block(id));
                inputs.push((block, input.is_some()));
                blocks.extend(input);
            }
            Ok((graph.workspace_mut()?.revision(), inputs, blocks))
        })
        .await?;
    let notes = command
        .blocking(id, move |worker| {
            let context = EvaluationContext(worker);
            let results = worker.active.services.evaluator.evaluate(&blocks, &context);
            context.check()?;
            if results.len() != blocks.len() {
                return Err(Error::Unavailable("wrong number of Anki evaluation results".into()));
            }
            let mut results = results.into_iter();
            let mut notes = Vec::new();
            for (block, found) in inputs {
                context.check()?;
                let result = if found { results.next().expect("one result per found block") } else { Err("block not found".into()) };
                match result {
                    Ok(cards) => notes.extend(cards.into_iter().map(|mut card| {
                        card.block.clone_from(&block);
                        card
                    })),
                    Err(error) => notes.push(v1::AnkiNote {
                        block,
                        typst_error: Some(error),
                        ..Default::default()
                    }),
                }
            }
            Ok(notes)
        })
        .await?;
    Ok(v1::EvaluateAnkiNotesResponse { revision, notes })
}

async fn set_badge(command: &Invocation, id: &'static str, mut request: v1::SetBadgeRequest) -> Result<v1::SetBadgeResponse> {
    if request.hover.len() > 512
        || request.hover.contains(char::is_control)
        || request.state() == v1::BadgeState::Unspecified
        || !command.active.manifest.contributes.badges.iter().any(|badge| badge.id == request.badge)
    {
        return Err(Error::Denied("invalid badge"));
    }
    let block = kastalia_engine::convert::id(&request.block)?;
    request.block = block.to_string();
    command
        .job(id, Access::Read, move |graph, active| {
            if request.state() != v1::BadgeState::Clear && graph.block(block).is_none() {
                return Err(Error::Stale);
            }
            let mut badges = active.badges.lock().expect("plugin badges");
            active.notify(Default::default(), Some(request.clone()))?;
            if request.state() == v1::BadgeState::Clear {
                badges.remove(&block);
            } else {
                badges.insert(block, request);
            }
            Ok(v1::SetBadgeResponse {})
        })
        .await
}

async fn show_message(command: &Invocation, _: &str, message: v1::ShowMessageRequest) -> Result<v1::ShowMessageResponse> {
    if message.text.len() > 4096 || message.text.contains(char::is_control) || message.severity() == v1::Severity::Unspecified {
        return Err(Error::Denied("invalid message"));
    }
    command.active.notify(message, None)?;
    Ok(v1::ShowMessageResponse {})
}

fn allowed(manifest: &Manifest, id: &str) -> bool {
    let p = &manifest.permissions;
    match id {
        GetPage::ID | GetBlock::ID | QueryBlocks::ID | GetTree::ID | ListChildren::ID | Search::ID => p.graph.is_some(),
        SetContent::ID => p.graph == Some(crate::GraphAccess::Write),
        HttpPostJson::ID => !p.network.is_empty(),
        ReadAttachment::ID => p.attachments.is_some(),
        EvaluateAnkiNotes::ID => p.evaluated_anki_notes,
        GetOwnProperties::ID | SetOwnProperties::ID => p.properties.is_some(),
        SetBadge::ID => !manifest.contributes.badges.is_empty(),
        GetSettings::ID | ShowMessage::ID => true,
        _ => false,
    }
}

pub(crate) fn verify(manifest: &Manifest, guest: &harmos_protocol::plugin::GuestRegistration) -> Result<()> {
    let declarations = guest.declarations.as_ref().ok_or(Error::Invalid("missing declarations"))?;
    if guest.id != manifest.guest
        || guest.version != manifest.version.to_string()
        || !declarations.streams.is_empty()
        || !declarations.lanes.is_empty()
        || declarations.digest != harmos_protocol::schema::declarations_digest(declarations)
    {
        return Err(Error::Invalid("guest identity, version or declarations differ"));
    }
    let [command] = declarations.operations.as_slice() else {
        return Err(Error::Invalid("expected one command entry point"));
    };
    if command.id != COMMAND
        || command.visibility() != model::Visibility::Public
        || command.fingerprint != fingerprint(COMMAND)?
        || !command.lane.is_empty()
    {
        return Err(Error::Invalid("invalid command contract"));
    }
    if guest.requirements.len() > 15 || guest.requirements.len() != declarations.requires.len() {
        return Err(Error::Invalid("inconsistent dependencies"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for requirement in &guest.requirements {
        let id = &requirement.id;
        if !seen.insert(id)
            || !allowed(manifest, id)
            || requirement.fingerprint != fingerprint(id)?
            || !declarations.requires.iter().any(|d| d.id == *id && d.fingerprint == requirement.fingerprint)
        {
            return Err(Error::Denied("unknown, mismatched or unapproved dependency"));
        }
    }
    match (&manifest.contributes.settings, declarations.sections.as_slice()) {
        (None, []) => Ok(()),
        (Some(settings), [section]) if section.r#type == "harmos.model.v1.SettingsDeclarations" => {
            let actual =
                model::SettingsDeclarations::decode(section.payload.as_slice()).map_err(|_| Error::Invalid("invalid guest settings"))?;
            let expected: Vec<_> = settings
                .fields
                .iter()
                .map(|field| model::SettingDeclaration {
                    name: field.id.clone(),
                    title: field.title.clone(),
                    default: Some(field.default.harmos()),
                    ..Default::default()
                })
                .collect();
            if actual.values != expected {
                return Err(Error::Invalid("guest settings differ"));
            }
            Ok(())
        }
        _ => Err(Error::Invalid("undeclared or missing guest sections")),
    }
}

fn fingerprint(id: &str) -> Result<Vec<u8>> {
    let (_, method) = id.split_once('/').ok_or(Error::Invalid("missing operation method"))?;
    let package = if id.starts_with(GRAPH) { "kastalia.graph.v1" } else { "kastalia.plugin.v1" };
    let contract = model::Protobuf {
        descriptors: DESCRIPTORS.to_vec(),
        request: format!("{package}.{method}Request"),
        response: format!("{package}.{method}Response"),
        ..Default::default()
    };
    harmos_protocol::schema::host_fingerprint(id, &contract).map_err(Error::host)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use harmos_runtime::operations::{CallContext, ResourceSet};

    #[test]
    fn scope_required() {
        let mut forged = CallContext::default();
        forged.insert(String::from("fixture")).unwrap();
        let context = ExecutionContext::new(ResourceSet::new(), forged);
        for id in [ShowMessage::ID, GetSettings::ID] {
            assert!(matches!(authorize(&context, id), Err(Error::Denied("missing caller scope"))));
        }
    }

    #[test]
    fn limited_dependencies() {
        let manifest = Manifest::parse(include_str!("../../../sdk/plugin-rust/examples/plugin.toml")).unwrap();
        assert!(allowed(&manifest, HttpPostJson::ID));
        for id in [
            ReadAttachment::ID,
            GetOwnProperties::ID,
            SetOwnProperties::ID,
            SetBadge::ID,
            EvaluateAnkiNotes::ID,
            COMMAND,
            "other.plugin.v1.Plugin/Run",
        ] {
            assert!(!allowed(&manifest, id));
        }
    }

    use crate::runtime::{AnkiEvaluator, UnavailableEvaluator};
    use kastalia_engine::{Host, Jobs, Outline};
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Owner {
        permit: Arc<OwnedSemaphorePermit>,
        graph: Graph<'static>,
        jobs: Jobs,
        generation: Arc<AtomicU64>,
        rt: tokio::runtime::Runtime,
        notices: mpsc::Receiver<Notice>,
    }

    fn fixture(evaluator: impl AnkiEvaluator + 'static) -> (Owner, Invocation, kastalia_domain::NodeId) {
        let mut graph = Graph::in_memory().unwrap();
        let page = graph.create_page("Study", &[Outline::new("front")]).unwrap();
        let block = graph.children(page).unwrap()[0].id;
        let session = graph.workspace_mut().unwrap().plugin_settings();
        let (queue, jobs) = Host::channel();
        let mut manifest = crate::runtime_tests::preferences();
        manifest.permissions.graph = Some(crate::GraphAccess::Read);
        manifest.permissions.attachments = Some(crate::Attachments::Read);
        manifest.permissions.properties = Some(crate::Properties::Own);
        manifest.permissions.evaluated_anki_notes = true;
        manifest.contributes.badges.push(crate::Badge { id: "sync".into() });
        let (sender, notices) = mpsc::channel(4);
        let generation = Arc::new(AtomicU64::new(3));
        let current = generation.clone();
        let active = Arc::new(Activation {
            manifest,
            generation: 3,
            device: "0123456789abcdef0123456789abcdef".into(),
            services: Arc::new(Services {
                graph: Arc::new(session),
                queue,
                evaluator: Arc::new(evaluator),
                check_post: None,
            }),
            ready: Box::new(move |expected| current.load(Ordering::SeqCst) == expected),
            notices: Mutex::new(Some(sender)),
            badges: Default::default(),
            cancelled: Default::default(),
        });
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let permit = Arc::new(Arc::new(tokio::sync::Semaphore::new(1)).try_acquire_owned().unwrap());
        (
            Owner {
                graph,
                jobs,
                generation,
                rt,
                notices,
                permit: permit.clone(),
            },
            Invocation {
                active,
                permit: Arc::downgrade(&permit),
                settings: Default::default(),
                cancel: Default::default(),
                deadline: tokio::time::Instant::now() + crate::host::DEADLINE,
            },
            block,
        )
    }

    impl Owner {
        // Leave the executor before borrowing the workspace, as GPUI does.
        fn drive<T>(&mut self, operation: impl Future<Output = T>) -> T {
            let mut operation = std::pin::pin!(operation);
            loop {
                let job = self.rt.block_on(async {
                    tokio::select! {
                        result = &mut operation => Err(result),
                        job = self.jobs.next() => Ok(job.unwrap()),
                    }
                });
                let job = match job {
                    Ok(job) => job,
                    Err(result) => return result,
                };
                assert!(job.is_plugin());
                assert_eq!(job.principal(), "plugin:registry.json");
                job.run(&mut self.graph);
            }
        }
    }

    #[test]
    fn grants_are_independent() {
        let (mut owner, mut invocation, block) = fixture(UnavailableEvaluator);
        let read = graph::GetBlockRequest { block: block.to_string() };
        let found = owner.drive(get_block(&invocation, GetBlock::ID, read.clone())).unwrap().block.unwrap();
        assert_eq!(found.content, "front");
        let edit = graph::SetContentRequest {
            block: block.to_string(),
            content: "updated".into(),
            collapsed: None,
        };
        assert!(matches!(owner.drive(set_content(&invocation, SetContent::ID, edit.clone())), Err(Error::Denied(_))));
        let get = v1::GetOwnPropertiesRequest { blocks: vec![block.to_string()] };
        let before = owner.drive(get_own(&invocation, GetOwnProperties::ID, get.clone())).unwrap();
        let mut set = v1::SetOwnPropertiesRequest {
            expected_revision: before.revision,
            changes: vec![v1::Property {
                block: block.to_string(),
                device_key: "f".repeat(32),
                card_key: "front".into(),
                value: Some("42".into()),
            }],
        };
        assert!(owner.drive(set_own(&invocation, SetOwnProperties::ID, set.clone())).is_err());
        set.changes[0].device_key = before.device_key;
        owner.drive(set_own(&invocation, SetOwnProperties::ID, set.clone())).unwrap();
        assert!(matches!(owner.drive(set_own(&invocation, SetOwnProperties::ID, set.clone())), Err(Error::Stale)));
        assert_eq!(owner.drive(get_own(&invocation, GetOwnProperties::ID, get.clone())).unwrap().entries, set.changes);
        let perms = &mut Arc::get_mut(&mut invocation.active).unwrap().manifest.permissions;
        perms.graph = Some(crate::GraphAccess::Write);
        perms.properties = None;
        assert!(matches!(owner.drive(get_own(&invocation, GetOwnProperties::ID, get)), Err(Error::Denied(_))));
        owner.drive(set_content(&invocation, SetContent::ID, edit)).unwrap();
        assert_eq!(owner.graph.block(block).unwrap().content, "updated");
        assert!(matches!(
            owner.drive(invocation.active.services.queue.run("plugin:registry.json".into(), Access::Write, |_| panic!())),
            Some(Outcome::Declined)
        ));
    }

    #[test]
    fn graph_limits() {
        let (mut owner, invocation, _) = fixture(UnavailableEvaluator);
        let page = owner.graph.create_page("Large", &(0..101).map(|_| Outline::new("word")).collect::<Vec<_>>()).unwrap().to_string();
        let found = owner
            .drive(get_page(
                &invocation,
                GetPage::ID,
                graph::GetPageRequest {
                    page: Some(graph::get_page_request::Page::Id(page.clone())),
                },
            ))
            .unwrap();
        assert_eq!(found.page.unwrap().title, "Large");
        assert!(owner.drive(get_tree(&invocation, GetTree::ID, graph::GetTreeRequest { page: page.clone() })).is_err());
        assert!(owner.drive(list_children(&invocation, ListChildren::ID, graph::ListChildrenRequest { parent: page })).is_err());
        assert_eq!(owner.drive(query_blocks(&invocation, QueryBlocks::ID, Default::default())).unwrap().blocks.len(), 100);
        assert_eq!(
            owner.drive(search(&invocation, Search::ID, graph::SearchRequest { query: "word".into(), limit: 999 })).unwrap().hits.len(),
            100
        );
    }

    #[test]
    fn dequeue_rechecks_authority() {
        let (mut owner, invocation, block) = fixture(UnavailableEvaluator);
        let write = || invocation.job(SetOwnProperties::ID, Access::Write, |_, _| -> Result<()> { panic!("stale job executed") });
        let poll = |future: std::pin::Pin<&mut dyn Future<Output = Result<()>>>| {
            assert!(future.poll(&mut std::task::Context::from_waker(std::task::Waker::noop())).is_pending());
        };
        let mut dropped = Box::pin(write());
        poll(dropped.as_mut());
        drop(dropped);
        owner.jobs.try_next().unwrap().run(&mut owner.graph);
        let mut stale = Box::pin(write());
        poll(stale.as_mut());
        owner.generation.store(4, Ordering::SeqCst);
        owner.jobs.try_next().unwrap().run(&mut owner.graph);
        assert!(matches!(owner.rt.block_on(stale), Err(Error::Cancelled)));
        owner.generation.store(3, Ordering::SeqCst);
        let mut switched = Box::pin(write());
        poll(switched.as_mut());
        let mut other = Graph::in_memory().unwrap();
        other.workspace_mut().unwrap().store_mut().adopt_graph_id(owner.graph.id()).unwrap();
        owner.jobs.try_next().unwrap().run(&mut other);
        assert!(matches!(owner.rt.block_on(switched), Err(Error::Cancelled)));
        let mut cancelled = Box::pin(write());
        poll(cancelled.as_mut());
        invocation.cancel.cancel();
        owner.jobs.try_next().unwrap().run(&mut owner.graph);
        assert!(matches!(owner.rt.block_on(cancelled), Err(Error::Cancelled)));
        assert_eq!(owner.graph.block(block).unwrap().content, "front");
    }

    #[test]
    fn workspace_cancellation() {
        let (mut owner, mut invocation, _) = fixture(UnavailableEvaluator);
        let manifest = Manifest::parse(include_str!("../../../sdk/plugin-rust/examples/plugin.toml")).unwrap();
        Arc::get_mut(&mut invocation.active).unwrap().manifest.permissions.network = manifest.permissions.network;
        invocation.check(HttpPostJson::ID).unwrap();
        let queue = invocation.active.services.queue.clone();
        let mut pending = Box::pin(
            invocation.job(SetOwnProperties::ID, Access::Write, |_, _| -> Result<()> { panic!("retired queue executed a write") }),
        );
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(pending.as_mut().poll(&mut cx).is_pending());
        let mut closed = std::pin::pin!(queue.closed());
        assert!(closed.as_mut().poll(&mut cx).is_pending());
        queue.cancel();
        // The GPUI task still owns its receiver, and even the workspace is unchanged.
        assert!(closed.as_mut().poll(&mut cx).is_ready());
        assert!(matches!(invocation.check(HttpPostJson::ID), Err(Error::Cancelled)));
        owner.jobs.try_next().unwrap().run(&mut owner.graph);
        assert!(matches!(owner.rt.block_on(pending), Err(Error::Cancelled)));
        assert!(owner.rt.block_on(queue.run("agent:test".into(), Access::Read, |_| ())).is_none());
        assert!(owner.jobs.try_next().is_none());
    }

    #[test]
    fn worker_admission() {
        let (owner, mut invocation, _) = fixture(UnavailableEvaluator);
        let read = |_: &Invocation| -> Result<()> { panic!("unauthorized attachment read") };
        invocation.deadline = tokio::time::Instant::now();
        assert!(matches!(owner.rt.block_on(invocation.blocking(ReadAttachment::ID, read)), Err(Error::Timeout)));
        invocation.deadline += crate::host::DEADLINE;
        invocation.active.revoke();
        assert!(matches!(owner.rt.block_on(invocation.blocking(ReadAttachment::ID, read)), Err(Error::Cancelled)));
    }

    #[test]
    fn cancelled_worker_drains() {
        let (owner, invocation, _) = fixture(UnavailableEvaluator);
        let (started, waiting) = tokio::sync::oneshot::channel();
        let (release, blocked) = std::sync::mpsc::channel();
        let (finished, done) = tokio::sync::oneshot::channel();
        let mut work = Box::pin(invocation.blocking(EvaluateAnkiNotes::ID, move |worker| {
            let context = EvaluationContext(worker);
            context.check()?;
            started.send(()).unwrap();
            blocked.recv().unwrap();
            finished.send(context.check()).unwrap();
            Ok(())
        }));
        owner.rt.block_on(async {
            tokio::select! {
                ready = waiting => ready.unwrap(),
                result = &mut work => panic!("worker ended early: {result:?}"),
            }
        });
        invocation.cancel.cancel();
        drop(work);
        let slot = owner.permit.semaphore().clone();
        drop(owner.permit);
        assert!(slot.try_acquire().is_err());
        release.send(()).unwrap();
        assert!(matches!(owner.rt.block_on(done).unwrap(), Err(Error::Cancelled)));
        let _idle = owner.rt.block_on(slot.acquire()).unwrap();
    }

    #[test]
    fn stale_attachment() {
        let (mut owner, invocation, block) = fixture(UnavailableEvaluator);
        let file = owner.graph.attach(block, "note.txt", b"abc").unwrap();
        let request = v1::ReadAttachmentRequest {
            block: block.to_string(),
            file_id: file.id.to_string(),
        };
        let response = owner.drive(attachment(&invocation, ReadAttachment::ID, request.clone())).unwrap();
        assert_eq!(response.name, "note.txt");
        assert_eq!(response.media_type, file.mime);
        assert_eq!(response.data, b"abc");
        assert_eq!(response.sha256, file.hash);
        let mut read = Box::pin(attachment(&invocation, ReadAttachment::ID, request));
        let next = |jobs: &mut Jobs| jobs.try_next().unwrap();
        assert!(read.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop())).is_pending());
        next(&mut owner.jobs).run(&mut owner.graph);
        owner.graph.detach(block, file.id).unwrap();
        assert!(matches!(owner.drive(read), Err(Error::Stale)));
        let oversized = kastalia_engine::model::File { size: 8 * 1024 * 1024 + 1, ..file };
        assert!(owner.graph.attachment_reader(&oversized).is_err());
    }

    struct Fake;

    impl AnkiEvaluator for Fake {
        fn evaluate(
            &self, blocks: &[kastalia_engine::model::BlockInfo], context: &EvaluationContext<'_>,
        ) -> Vec<std::result::Result<Vec<v1::AnkiNote>, String>> {
            context.check().unwrap();
            assert_eq!(blocks.iter().map(|b| b.content.as_str()).collect::<Vec<_>>(), ["front", "broken", "empty", "last"]);
            let note = |key: &str| v1::AnkiNote {
                card_key: key.into(),
                fingerprint: vec![42; 32],
                ..Default::default()
            };
            vec![Ok(vec![note("0"), note("1")]), Err("bad Typst".into()), Ok(vec![]), Ok(vec![note("0")])]
        }
    }

    #[test]
    fn evaluation_results() {
        let (mut owner, invocation, block) = fixture(UnavailableEvaluator);
        let request = |block: kastalia_domain::NodeId| v1::EvaluateAnkiNotesRequest {
            blocks: vec![block.to_string(), "bad".into()],
        };
        let notes = owner.drive(evaluate(&invocation, EvaluateAnkiNotes::ID, request(block))).unwrap().notes;
        assert!(notes[0].typst_error.as_ref().unwrap().contains("not available"));
        assert_eq!(notes[1].block, "bad");

        let (mut owner, invocation, block) = fixture(Fake);
        let page = owner.graph.create_page("More", &["broken", "empty", "last"].map(Outline::new)).unwrap();
        let mut request = request(block);
        request.blocks.extend(owner.graph.children(page).unwrap().iter().map(|b| b.id.to_string()));
        let ids = request.blocks.clone();
        let result = owner.drive(evaluate(&invocation, EvaluateAnkiNotes::ID, request)).unwrap();
        assert_eq!(result.revision, owner.graph.workspace_mut().unwrap().revision());
        let positions = result.notes.iter().map(|n| (&n.block, n.card_key.as_str())).collect::<Vec<_>>();
        assert_eq!(positions, [(&ids[0], "0"), (&ids[0], "1"), (&ids[1], ""), (&ids[2], ""), (&ids[4], "0")]);
        assert_eq!(result.notes[0].fingerprint, vec![42; 32]);
        assert_eq!(result.notes[2].typst_error.as_deref(), Some("block not found"));
        assert_eq!(result.notes[3].typst_error.as_deref(), Some("bad Typst"));
    }

    #[test]
    fn badge_lifetime() {
        let (mut owner, invocation, block) = fixture(Fake);
        let mut badge = v1::SetBadgeRequest {
            block: block.to_string(),
            badge: "sync".into(),
            state: v1::BadgeState::Sent as i32,
            hover: "x".repeat(513),
        };
        assert!(owner.drive(set_badge(&invocation, SetBadge::ID, badge.clone())).is_err());
        badge.hover.clear();
        owner.drive(set_badge(&invocation, SetBadge::ID, badge.clone())).unwrap();
        let notice = owner.notices.try_recv().unwrap();
        assert_eq!(notice.graph, owner.graph.id());
        assert_eq!(notice.package, "registry.json");
        assert_eq!(notice.badge, Some(badge.clone()));
        assert_eq!(invocation.active.badges.lock().unwrap().get(&block), Some(&badge));
        owner
            .drive(set_badge(
                &invocation,
                SetBadge::ID,
                v1::SetBadgeRequest {
                    state: v1::BadgeState::Clear as i32,
                    ..badge.clone()
                },
            ))
            .unwrap();
        assert!(invocation.active.badges.lock().unwrap().is_empty());
        owner.notices.try_recv().unwrap();
        let mut clear = Box::pin(set_badge(
            &invocation,
            SetBadge::ID,
            v1::SetBadgeRequest {
                state: v1::BadgeState::Clear as i32,
                ..badge
            },
        ));
        assert!(clear.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop())).is_pending());
        invocation.active.revoke();
        owner.jobs.try_next().unwrap().run(&mut owner.graph);
        assert!(matches!(owner.rt.block_on(clear), Err(Error::Cancelled)));
        assert!(owner.notices.try_recv().is_err());
    }
}
