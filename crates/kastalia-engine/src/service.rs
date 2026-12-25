/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The graph service. Each call reads the caller's principal from its headers, runs one closure on the
// graph through the host queue, and converts the result; `Graph` holds all the behavior.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::pin::Pin;

// Third Party Imports
use kastalia_protocol::graph::v1 as pb;
use kastalia_protocol::graph::v1::graph_service_server::GraphService;
use tokio_stream::Stream;
use tokio_stream::wrappers::ReceiverStream;
use tonic::{Request, Response, Status};

// Local Imports
use crate::convert;
use crate::error::Error;
use crate::graph::{DEFAULT_PRINCIPAL, Graph};
use crate::host::Host;
use crate::host::{Access, Outcome};

/* === Constants === */

/// The request header that names the caller's principal.
pub const PRINCIPAL_HEADER: &str = "x-kastalia-principal";

/// The most rows of the change log one call reads and one watch message carries.
const CHANGES_PAGE: usize = 1_000;

/// The most of an exported file one message carries.
#[cfg(feature = "export")]
const EXPORT_CHUNK: usize = 256 * 1024;

/// The longest principal a caller may name.
const PRINCIPAL_LIMIT: usize = 128;

/// The largest message either side accepts, which bounds an attached file.
pub const MESSAGE_LIMIT: usize = 256 * 1024 * 1024;

/* === Macros === */

/* === Type Aliases === */

type CallResult<T> = Result<Response<T>, Status>;
type Exported = Pin<Box<dyn Stream<Item = Result<pb::ExportPagesResponse, Status>> + Send>>;
type Changes = Pin<Box<dyn Stream<Item = Result<pb::WatchChangesResponse, Status>> + Send>>;

/* === Structs === */

/// The graph service over a host queue.
#[derive(Clone)]
pub struct GraphServer {
    host: Host,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl GraphServer {
    pub fn new(host: Host) -> Self {
        Self { host }
    }

    /// Runs `call` on the graph for the request's principal.
    async fn call<T, R, F>(&self, request: &Request<T>, call: F) -> CallResult<R>
    where
        R: Send + 'static,
        F: for<'w> FnOnce(&mut Graph<'w>) -> crate::Result<R> + Send + 'static,
    {
        self.run(request, Access::Read, call).await
    }

    /// Runs a call that may change the graph; the app may ask the person before it runs.
    async fn edit<T, R, F>(&self, request: &Request<T>, call: F) -> CallResult<R>
    where
        R: Send + 'static,
        F: for<'w> FnOnce(&mut Graph<'w>) -> crate::Result<R> + Send + 'static,
    {
        self.run(request, Access::Write, call).await
    }

    async fn run<T, R, F>(&self, request: &Request<T>, access: Access, call: F) -> CallResult<R>
    where
        R: Send + 'static,
        F: for<'w> FnOnce(&mut Graph<'w>) -> crate::Result<R> + Send + 'static,
    {
        let principal = principal(request)?;
        if self.host.is_full() {
            return Err(busy());
        }
        ran(self.host.run(principal, access, call).await).map(Response::new)
    }
}

#[tonic::async_trait]
impl GraphService for GraphServer {
    type WatchChangesStream = Changes;
    type ExportPagesStream = Exported;

    async fn get_graph(&self, request: Request<pb::GetGraphRequest>) -> CallResult<pb::GetGraphResponse> {
        self.call(&request, |graph| {
            Ok(pb::GetGraphResponse {
                graph: Some(pb::GraphInfo {
                    id: graph.id().to_string(),
                    path: graph.path().map(|path| path.display().to_string()).unwrap_or_default(),
                    read_only: graph.is_read_only(),
                    principal: graph.principal().unwrap_or_default().to_owned(),
                    last_change: graph.last_change()?,
                }),
            })
        })
        .await
    }

    async fn list_pages(&self, request: Request<pb::ListPagesRequest>) -> CallResult<pb::ListPagesResponse> {
        self.call(&request, |graph| {
            Ok(pb::ListPagesResponse {
                pages: graph.pages().iter().map(convert::page_info).collect(),
            })
        })
        .await
    }

    async fn get_page(&self, request: Request<pb::GetPageRequest>) -> CallResult<pb::GetPageResponse> {
        let input = request.get_ref().clone();
        self.call(&request, move |graph| get_page(graph, input)).await
    }

    async fn query_pages(&self, request: Request<pb::QueryPagesRequest>) -> CallResult<pb::QueryPagesResponse> {
        let query = convert::query(request.get_ref().query.as_ref());
        self.call(&request, move |graph| {
            Ok(pb::QueryPagesResponse {
                pages: graph.query_pages(&query?).iter().map(convert::page_info).collect(),
            })
        })
        .await
    }

    async fn run_query(&self, request: Request<pb::RunQueryRequest>) -> CallResult<pb::RunQueryResponse> {
        let (text, today, limit) = {
            let request = request.get_ref();
            (request.text.clone(), request.today, request.limit)
        };
        self.call(&request, move |graph| {
            let today = today.as_ref().map(convert::date_from).transpose()?;
            let rows = match limit {
                0 => kastalia_storage::query::MAX_ROWS,
                limit => limit as usize,
            };
            Ok(convert::query_results(&graph.run_query(&text, today, rows)?))
        })
        .await
    }

    async fn query_blocks(&self, request: Request<pb::QueryBlocksRequest>) -> CallResult<pb::QueryBlocksResponse> {
        let input = request.get_ref().clone();
        self.call(&request, move |graph| query_blocks(graph, input)).await
    }

    async fn get_tree(&self, request: Request<pb::GetTreeRequest>) -> CallResult<pb::GetTreeResponse> {
        let input = request.get_ref().clone();
        self.call(&request, move |graph| get_tree(graph, input)).await
    }

    async fn list_journals(&self, request: Request<pb::ListJournalsRequest>) -> CallResult<pb::ListJournalsResponse> {
        self.call(&request, |graph| {
            Ok(pb::ListJournalsResponse {
                pages: graph.journals().iter().map(convert::page_info).collect(),
            })
        })
        .await
    }

    async fn list_favorites(&self, request: Request<pb::ListFavoritesRequest>) -> CallResult<pb::ListFavoritesResponse> {
        self.call(&request, |graph| {
            Ok(pb::ListFavoritesResponse {
                pages: graph.favorites().iter().map(convert::page_info).collect(),
            })
        })
        .await
    }

    async fn get_block(&self, request: Request<pb::GetBlockRequest>) -> CallResult<pb::GetBlockResponse> {
        let input = request.get_ref().clone();
        self.call(&request, move |graph| get_block(graph, input)).await
    }

    async fn list_children(&self, request: Request<pb::ListChildrenRequest>) -> CallResult<pb::ListChildrenResponse> {
        let input = request.get_ref().clone();
        self.call(&request, move |graph| list_children(graph, input)).await
    }

    async fn search(&self, request: Request<pb::SearchRequest>) -> CallResult<pb::SearchResponse> {
        let input = request.get_ref().clone();
        self.call(&request, move |graph| search(graph, input)).await
    }

    async fn list_tags(&self, request: Request<pb::ListTagsRequest>) -> CallResult<pb::ListTagsResponse> {
        self.call(&request, |graph| {
            Ok(pb::ListTagsResponse {
                tags: graph.tags().iter().map(convert::tag).collect(),
            })
        })
        .await
    }

    async fn list_tagged(&self, request: Request<pb::ListTaggedRequest>) -> CallResult<pb::ListTaggedResponse> {
        let tag = request.get_ref().tag.clone();
        self.call(&request, move |graph| {
            Ok(pb::ListTaggedResponse {
                blocks: graph.tagged(&tag).iter().map(convert::block_info).collect(),
                pages: graph.tagged_pages(&tag).iter().map(convert::page_info).collect(),
            })
        })
        .await
    }

    async fn list_tasks(&self, request: Request<pb::ListTasksRequest>) -> CallResult<pb::ListTasksResponse> {
        let statuses: Vec<_> = request.get_ref().statuses().filter_map(convert::status_from).collect();
        let states = request.get_ref().states.clone();
        self.call(&request, move |graph| {
            Ok(pb::ListTasksResponse {
                blocks: graph.tasks_in(&statuses, &states).iter().map(convert::block_info).collect(),
            })
        })
        .await
    }

    async fn list_backlinks(&self, request: Request<pb::ListBacklinksRequest>) -> CallResult<pb::ListBacklinksResponse> {
        let page = request.get_ref().page.clone();
        self.call(&request, move |graph| {
            Ok(pb::ListBacklinksResponse {
                groups: graph.backlinks(convert::id(&page)?).iter().map(convert::backlinks).collect(),
            })
        })
        .await
    }

    async fn list_unlinked_references(
        &self, request: Request<pb::ListUnlinkedReferencesRequest>,
    ) -> CallResult<pb::ListUnlinkedReferencesResponse> {
        let page = request.get_ref().page.clone();
        self.call(&request, move |graph| {
            Ok(pb::ListUnlinkedReferencesResponse {
                groups: graph.unlinked_references(convert::id(&page)?).iter().map(convert::backlinks).collect(),
            })
        })
        .await
    }

    async fn list_block_references(&self, request: Request<pb::ListBlockReferencesRequest>) -> CallResult<pb::ListBlockReferencesResponse> {
        let block = request.get_ref().block.clone();
        self.call(&request, move |graph| {
            Ok(pb::ListBlockReferencesResponse {
                groups: graph.block_references(convert::id(&block)?).iter().map(convert::backlinks).collect(),
            })
        })
        .await
    }

    async fn list_references(&self, request: Request<pb::ListReferencesRequest>) -> CallResult<pb::ListReferencesResponse> {
        let block = request.get_ref().block.clone();
        self.call(&request, move |graph| {
            Ok(pb::ListReferencesResponse {
                titles: graph.references(convert::id(&block)?),
            })
        })
        .await
    }

    async fn read_file(&self, request: Request<pb::ReadFileRequest>) -> CallResult<pb::ReadFileResponse> {
        let hash = request.get_ref().hash.clone();
        kastalia_blobs::check(&hash).map_err(|error| status(error.into()))?;
        let blobs = self.call(&request, |graph| Ok(graph.blob_store())).await?.into_inner();
        // Read off the Graph's Thread, Which Is the App's Own When the App Serves It.
        let data = blocking(move || Ok(blobs.get(&hash)?)).await?;
        Ok(Response::new(pb::ReadFileResponse { data }))
    }

    #[cfg(feature = "export")]
    async fn export_pages(&self, request: Request<pb::ExportPagesRequest>) -> CallResult<Self::ExportPagesStream> {
        let principal = principal(&request)?;
        if self.host.is_full() {
            return Err(busy());
        }
        let request = export_request(request.get_ref()).map_err(status)?;
        let host = self.host.clone();
        let (sender, receiver) = tokio::sync::mpsc::channel(4);
        let runtime = tokio::runtime::Handle::current();
        // Drawing and Typesetting Block, So They Never Run on the Threads That Answer Other Calls.
        tokio::task::spawn_blocking(move || {
            let sent = match runtime.block_on(host.export(&principal, request)) {
                Ok(export) => send_export(export, &sender),
                Err(error) => Err(error),
            };
            if let Err(error) = sent {
                let _ = sender.blocking_send(Err(status(error)));
            }
        });
        Ok(Response::new(Box::pin(ReceiverStream::new(receiver))))
    }

    #[cfg(not(feature = "export"))]
    async fn export_pages(&self, _: Request<pb::ExportPagesRequest>) -> CallResult<Self::ExportPagesStream> {
        Err(Status::unimplemented("this server cannot export pages"))
    }

    async fn list_changes(&self, request: Request<pb::ListChangesRequest>) -> CallResult<pb::ListChangesResponse> {
        let mut after = request.get_ref().after;
        let mut changes = Vec::new();
        // A Page a Call, So a Long Log Does Not Hold Up the Graph's Owner.
        loop {
            let (page, last) = self.call(&request, move |graph| graph.changes_page(after, CHANGES_PAGE)).await?.into_inner();
            changes.extend(page.iter().map(convert::change));
            if last == after {
                return Ok(Response::new(pb::ListChangesResponse { changes }));
            }
            after = last;
        }
    }

    async fn watch_changes(&self, request: Request<pb::WatchChangesRequest>) -> CallResult<Self::WatchChangesStream> {
        let principal = principal(&request)?;
        if self.host.is_full() {
            return Err(busy());
        }
        let mut after = request.get_ref().after;
        let host = self.host.clone();
        let mut changed = host.subscribe();
        let (sender, receiver) = tokio::sync::mpsc::channel(16);
        tokio::spawn(async move {
            loop {
                let found = host
                    .run(principal.clone(), Access::Read, move |graph| {
                        graph.refresh()?;
                        graph.changes_page(after, CHANGES_PAGE)
                    })
                    .await;
                let page = match found {
                    None | Some(Outcome::Declined) => Err(Status::unavailable("the graph is closed")),
                    Some(Outcome::Ran(result)) => result.map_err(status),
                };
                let (changes, last) = match page {
                    Ok(page) => page,
                    Err(error) => {
                        let _ = sender.send(Err(error)).await;
                        return;
                    }
                };
                if !changes.is_empty() {
                    let message = pb::WatchChangesResponse {
                        changes: changes.iter().map(convert::change).collect(),
                    };
                    if sender.send(Ok(message)).await.is_err() {
                        return;
                    }
                }
                if last > after {
                    after = last;
                    continue;
                }
                tokio::select! {
                    woke = changed.changed() => if woke.is_err() { return },
                    () = sender.closed() => return,
                }
            }
        });
        Ok(Response::new(Box::pin(ReceiverStream::new(receiver))))
    }

    async fn create_page(&self, request: Request<pb::CreatePageRequest>) -> CallResult<pb::CreatePageResponse> {
        let pb::CreatePageRequest { title, blocks } = request.get_ref().clone();
        self.edit(&request, move |graph| {
            let blocks = convert::outline(&blocks)?;
            Ok(pb::CreatePageResponse {
                page: graph.create_page(&title, &blocks)?.to_string(),
            })
        })
        .await
    }

    async fn ensure_page(&self, request: Request<pb::EnsurePageRequest>) -> CallResult<pb::EnsurePageResponse> {
        let title = request.get_ref().title.clone();
        self.edit(&request, move |graph| {
            Ok(pb::EnsurePageResponse {
                page: graph.ensure_page(&title)?.to_string(),
            })
        })
        .await
    }

    async fn rename_page(&self, request: Request<pb::RenamePageRequest>) -> CallResult<pb::RenamePageResponse> {
        let pb::RenamePageRequest { page, title } = request.get_ref().clone();
        self.edit(&request, move |graph| {
            graph.rename_page(convert::id(&page)?, &title)?;
            Ok(pb::RenamePageResponse {})
        })
        .await
    }

    async fn delete_page(&self, request: Request<pb::DeletePageRequest>) -> CallResult<pb::DeletePageResponse> {
        let page = request.get_ref().page.clone();
        self.edit(&request, move |graph| {
            graph.delete_page(convert::id(&page)?)?;
            Ok(pb::DeletePageResponse {})
        })
        .await
    }

    async fn ensure_journal(&self, request: Request<pb::EnsureJournalRequest>) -> CallResult<pb::EnsureJournalResponse> {
        let date = request.get_ref().date;
        self.edit(&request, move |graph| {
            let page = match date {
                Some(date) => graph.journal(convert::date_from(&date)?)?,
                None => graph.today()?,
            };
            Ok(pb::EnsureJournalResponse { page: page.to_string() })
        })
        .await
    }

    async fn append_outline(&self, request: Request<pb::AppendOutlineRequest>) -> CallResult<pb::AppendOutlineResponse> {
        let pb::AppendOutlineRequest { page, blocks } = request.get_ref().clone();
        self.edit(&request, move |graph| {
            let blocks = convert::outline(&blocks)?;
            let ids = graph.append_outline(convert::id(&page)?, &blocks)?;
            Ok(pb::AppendOutlineResponse {
                blocks: ids.iter().map(ToString::to_string).collect(),
            })
        })
        .await
    }

    async fn insert_outline(&self, request: Request<pb::InsertOutlineRequest>) -> CallResult<pb::InsertOutlineResponse> {
        let pb::InsertOutlineRequest { parent, position, blocks } = request.get_ref().clone();
        self.edit(&request, move |graph| {
            let position = convert::position(position.as_ref())?;
            let ids = graph.insert_outline(convert::id(&parent)?, position, &convert::outline(&blocks)?)?;
            Ok(pb::InsertOutlineResponse {
                blocks: ids.iter().map(ToString::to_string).collect(),
            })
        })
        .await
    }

    async fn insert_block(&self, request: Request<pb::InsertBlockRequest>) -> CallResult<pb::InsertBlockResponse> {
        let pb::InsertBlockRequest { parent, position, content } = request.get_ref().clone();
        self.edit(&request, move |graph| {
            let position = convert::position(position.as_ref())?;
            Ok(pb::InsertBlockResponse {
                block: graph.insert_block(convert::id(&parent)?, position, &content)?.to_string(),
            })
        })
        .await
    }

    async fn set_content(&self, request: Request<pb::SetContentRequest>) -> CallResult<pb::SetContentResponse> {
        let input = request.get_ref().clone();
        self.edit(&request, move |graph| set_content(graph, input)).await
    }

    async fn move_block(&self, request: Request<pb::MoveBlockRequest>) -> CallResult<pb::MoveBlockResponse> {
        let pb::MoveBlockRequest { block, parent, position } = request.get_ref().clone();
        self.edit(&request, move |graph| {
            let position = convert::position(position.as_ref())?;
            graph.move_block(convert::id(&block)?, convert::id(&parent)?, position)?;
            Ok(pb::MoveBlockResponse {})
        })
        .await
    }

    async fn delete_block(&self, request: Request<pb::DeleteBlockRequest>) -> CallResult<pb::DeleteBlockResponse> {
        let block = request.get_ref().block.clone();
        self.edit(&request, move |graph| {
            graph.delete_block(convert::id(&block)?)?;
            Ok(pb::DeleteBlockResponse {})
        })
        .await
    }

    async fn set_collapsed(&self, request: Request<pb::SetCollapsedRequest>) -> CallResult<pb::SetCollapsedResponse> {
        let pb::SetCollapsedRequest { block, collapsed } = request.get_ref().clone();
        self.edit(&request, move |graph| {
            graph.set_collapsed(convert::id(&block)?, collapsed)?;
            Ok(pb::SetCollapsedResponse {})
        })
        .await
    }

    async fn set_property(&self, request: Request<pb::SetPropertyRequest>) -> CallResult<pb::SetPropertyResponse> {
        let pb::SetPropertyRequest { node, key, value } = request.get_ref().clone();
        self.edit(&request, move |graph| {
            let node = convert::id(&node)?;
            match value {
                Some(value) => graph.set_property(node, &key, convert::value_from(&value)?)?,
                None => graph.remove_property(node, &key)?,
            }
            Ok(pb::SetPropertyResponse {})
        })
        .await
    }

    async fn set_task_status(&self, request: Request<pb::SetTaskStatusRequest>) -> CallResult<pb::SetTaskStatusResponse> {
        let block = request.get_ref().block.clone();
        let status = convert::status_from(request.get_ref().status());
        let state = request.get_ref().state.clone();
        self.edit(&request, move |graph| {
            match state {
                Some(state) => graph.set_task_state(convert::id(&block)?, &state)?,
                None => graph.set_task_status(convert::id(&block)?, status)?,
            }
            Ok(pb::SetTaskStatusResponse {})
        })
        .await
    }

    async fn set_favorite(&self, request: Request<pb::SetFavoriteRequest>) -> CallResult<pb::SetFavoriteResponse> {
        let pb::SetFavoriteRequest { page, favorite } = request.get_ref().clone();
        self.edit(&request, move |graph| {
            graph.set_favorite(convert::id(&page)?, favorite)?;
            Ok(pb::SetFavoriteResponse {})
        })
        .await
    }

    async fn set_description(&self, request: Request<pb::SetDescriptionRequest>) -> CallResult<pb::SetDescriptionResponse> {
        let pb::SetDescriptionRequest { page, description } = request.get_ref().clone();
        self.edit(&request, move |graph| {
            graph.set_description(convert::id(&page)?, &description)?;
            Ok(pb::SetDescriptionResponse {})
        })
        .await
    }

    async fn set_tags(&self, request: Request<pb::SetTagsRequest>) -> CallResult<pb::SetTagsResponse> {
        let pb::SetTagsRequest { node, tags } = request.get_ref().clone();
        self.edit(&request, move |graph| {
            graph.set_tags(convert::id(&node)?, &tags)?;
            Ok(pb::SetTagsResponse {})
        })
        .await
    }

    async fn attach_file(&self, request: Request<pb::AttachFileRequest>) -> CallResult<pb::AttachFileResponse> {
        let principal = principal(&request)?;
        let pb::AttachFileRequest { node, name, data } = request.into_inner();
        let node = convert::id(&node).map_err(status)?;
        // Nothing Is Stored for a Principal Whose Edits the Person Declines.
        let found = self.host.run(principal.clone(), Access::Write, |graph| Ok(graph.blob_store())).await;
        let blobs = ran(found)?;
        // Hashed and Written off the Graph's Thread, Which Is the App's Own When the App Serves It.
        let file = blocking(move || {
            Ok(kastalia_domain::File {
                id: kastalia_domain::FileId::generate(),
                hash: blobs.put(&data)?,
                mime: kastalia_domain::mime(&name).to_owned(),
                size: data.len() as u64,
                name,
            })
        })
        .await?;
        let found = self.host.run(principal, Access::Write, move |graph| graph.attach_stored(node, file)).await;
        let file = ran(found)?;
        Ok(Response::new(pb::AttachFileResponse { file: Some(convert::file(&file)) }))
    }

    async fn detach_file(&self, request: Request<pb::DetachFileRequest>) -> CallResult<pb::DetachFileResponse> {
        let pb::DetachFileRequest { node, file } = request.get_ref().clone();
        self.edit(&request, move |graph| {
            graph.detach(convert::id(&node)?, kastalia_domain::FileId(convert::id(&file)?.0))?;
            Ok(pb::DetachFileResponse {})
        })
        .await
    }

    async fn undo(&self, request: Request<pb::UndoRequest>) -> CallResult<pb::UndoResponse> {
        self.edit(&request, |graph| Ok(pb::UndoResponse { undone: graph.undo()? })).await
    }

    async fn redo(&self, request: Request<pb::RedoRequest>) -> CallResult<pb::RedoResponse> {
        self.edit(&request, |graph| Ok(pb::RedoResponse { redone: graph.redo()? })).await
    }
}

/* === Public Functions === */

// Unary implementations shared by gRPC and authenticated plugin callbacks.
pub fn get_page(graph: &mut Graph<'_>, request: pb::GetPageRequest) -> crate::Result<pb::GetPageResponse> {
    use pb::get_page_request::Page;
    let page = request.page;
    let found = match page {
        Some(Page::Title(title)) => graph.page(&title),
        Some(Page::Id(id)) => graph.page_by_id(convert::id(&id)?),
        Some(Page::Identifier(identifier)) => graph.page_by_identifier(&identifier),
        Some(Page::Journal(date)) => graph.journal_page(convert::date_from(&date)?),
        None => return Err(Error::Invalid("name the page by title, id, identifier or journal day".into())),
    };
    Ok(pb::GetPageResponse {
        page: found.as_ref().map(convert::page_info),
    })
}

pub fn get_tree(graph: &mut Graph<'_>, request: pb::GetTreeRequest) -> crate::Result<pb::GetTreeResponse> {
    let page = request.page;
    Ok(pb::GetTreeResponse {
        page: Some(convert::page(&graph.tree(convert::id(&page)?)?)),
    })
}

pub fn get_block(graph: &mut Graph<'_>, request: pb::GetBlockRequest) -> crate::Result<pb::GetBlockResponse> {
    let block = request.block;
    Ok(pb::GetBlockResponse {
        block: graph.block(convert::id(&block)?).as_ref().map(convert::block_info),
    })
}

pub fn query_blocks(graph: &mut Graph<'_>, request: pb::QueryBlocksRequest) -> crate::Result<pb::QueryBlocksResponse> {
    let query = convert::query(request.query.as_ref());
    Ok(pb::QueryBlocksResponse {
        blocks: graph.query_blocks(&query?).iter().map(convert::block_info).collect(),
    })
}

pub fn list_children(graph: &mut Graph<'_>, request: pb::ListChildrenRequest) -> crate::Result<pb::ListChildrenResponse> {
    let parent = request.parent;
    Ok(pb::ListChildrenResponse {
        blocks: graph.children(convert::id(&parent)?)?.iter().map(convert::block_info).collect(),
    })
}

pub fn search(graph: &mut Graph<'_>, request: pb::SearchRequest) -> crate::Result<pb::SearchResponse> {
    let pb::SearchRequest { query, limit } = request;
    let limit = if limit == 0 { 50 } else { usize::try_from(limit).unwrap_or(usize::MAX) };
    Ok(pb::SearchResponse {
        hits: graph.search(&query, limit).iter().map(convert::hit).collect(),
    })
}

pub fn set_content(graph: &mut Graph<'_>, request: pb::SetContentRequest) -> crate::Result<pb::SetContentResponse> {
    let pb::SetContentRequest { block, content, collapsed } = request;
    let block = convert::id(&block)?;
    match collapsed {
        Some(collapsed) => graph.set_content_and_collapsed(block, &content, collapsed)?,
        None => graph.set_content(block, &content)?,
    }
    Ok(pb::SetContentResponse {})
}

/// The gRPC status for an engine error.
pub fn status(error: Error) -> Status {
    let message = error.to_string();
    match error {
        Error::Missing { .. } | Error::NotFound { .. } => Status::not_found(message),
        Error::ReadOnly => Status::permission_denied(message),
        Error::Refused(_) | Error::Export(_) => Status::failed_precondition(message),
        Error::Invalid(_) => Status::invalid_argument(message),
        Error::Locked { .. } => Status::unavailable(message),
        Error::Blob(kastalia_blobs::Error::Missing(_)) => Status::not_found(message),
        _ => Status::internal(message),
    }
}

/* === Private Functions === */

#[cfg(feature = "export")]
fn export_request(request: &pb::ExportPagesRequest) -> crate::Result<crate::export::Request> {
    use crate::export::Format;
    Ok(crate::export::Request {
        pages: request.pages.iter().map(|page| convert::id(page)).collect::<crate::Result<_>>()?,
        child_pages: request.child_pages,
        format: match request.format() {
            pb::ExportFormat::Unspecified | pb::ExportFormat::Pdf => Format::Pdf,
            pb::ExportFormat::PdfA => Format::PdfA,
            pb::ExportFormat::Markdown => Format::Markdown,
            pb::ExportFormat::Website => Format::Website,
        },
        title: request.title.clone(),
    })
}

/// Sends an export's summary and files, stopping when the caller has gone.
#[cfg(feature = "export")]
fn send_export(
    export: crate::export::Export, sender: &tokio::sync::mpsc::Sender<Result<pb::ExportPagesResponse, Status>>,
) -> crate::Result<()> {
    use pb::export_pages_response::Part;
    let send = |part| sender.blocking_send(Ok(pb::ExportPagesResponse { part: Some(part) })).is_ok();
    let summary = pb::ExportSummary {
        folder: export.folder,
        title: export.title.clone(),
        pages: u32::try_from(export.pages).unwrap_or(u32::MAX),
        problems: export.problems.clone(),
    };
    if !send(Part::Summary(summary)) {
        return Ok(());
    }
    for file in export.into_files() {
        let (path, bytes) = file?;
        if !send(Part::File(path)) || !bytes.chunks(EXPORT_CHUNK).all(|chunk| send(Part::Data(chunk.to_vec()))) {
            return Ok(());
        }
    }
    Ok(())
}

/// What a call on the graph's owner came to.
fn ran<R>(outcome: Option<Outcome<crate::Result<R>>>) -> Result<R, Status> {
    match outcome {
        Some(Outcome::Ran(result)) => result.map_err(status),
        Some(Outcome::Declined) => Err(Status::permission_denied("the person declined this principal's edits in the app")),
        None => Err(Status::unavailable("the graph is closed")),
    }
}

/// Runs `work` on a thread that may wait for the disk.
async fn blocking<R: Send + 'static>(work: impl FnOnce() -> crate::Result<R> + Send + 'static) -> Result<R, Status> {
    tokio::task::spawn_blocking(work).await.map_err(|error| Status::internal(error.to_string()))?.map_err(status)
}

fn busy() -> Status {
    Status::resource_exhausted("the graph is busy; try again shortly")
}

/// The principal a request names, or [`DEFAULT_PRINCIPAL`]. The desktop user's own principal,
/// `local`, is refused, so a client can never undo the person's edits as them.
fn principal<T>(request: &Request<T>) -> Result<String, Status> {
    let Some(value) = request.metadata().get(PRINCIPAL_HEADER) else {
        return Ok(DEFAULT_PRINCIPAL.to_owned());
    };
    let principal = value.to_str().map_err(|_| Status::invalid_argument("the principal must be ASCII"))?.trim();
    if principal.is_empty() || principal.len() > PRINCIPAL_LIMIT || principal.chars().any(|c| c.is_ascii_control()) {
        return Err(Status::invalid_argument(format!("a principal is 1 to {PRINCIPAL_LIMIT} printable characters")));
    }
    if principal.starts_with("plugin:") {
        return Err(Status::permission_denied("plugin principals require an authenticated guest"));
    }
    if principal == kastalia_runtime::workspace::LOCAL {
        return Err(Status::permission_denied("the local principal belongs to the person using the app"));
    }
    Ok(principal.to_owned())
}

/* === Tests === */
