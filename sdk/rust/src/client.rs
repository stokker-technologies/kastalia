/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The graph service client: one typed async method per call, each sending the bearer token and the
// principal in its headers.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::Path;

// Third Party Imports
use kastalia_protocol::export::Writer;
use kastalia_protocol::graph::v1 as pb;
use kastalia_protocol::graph::v1::export_pages_response::Part;
use kastalia_protocol::graph::v1::graph_service_client::GraphServiceClient;
use kastalia_protocol::model::v1::Date;
use tonic::metadata::AsciiMetadataValue;
use tonic::service::Interceptor;
use tonic::service::interceptor::InterceptedService;
use tonic::transport::Channel;

// Local Imports
use crate::error::{Error, Result};
use crate::values::{Outline, Position, Value};
use kastalia_protocol::Endpoint;
use kastalia_protocol::graph::v1::TaskStatus;

/* === Constants === */

/// The principal a client edits for unless [`Connect::principal`] names another.
pub const DEFAULT_PRINCIPAL: &str = "agent:sdk";

/// The largest message the client accepts, the same as the server's limit.
const MESSAGE_LIMIT: usize = 256 * 1024 * 1024;

/* === Macros === */

/* === Type Aliases === */

type Service = GraphServiceClient<InterceptedService<Channel, Headers>>;

/* === Structs === */

/// How to connect; see [`Client::builder`].
#[derive(Clone, Debug)]
pub struct Connect {
    principal: String,
    token: Option<String>,
}

/// A connection to one served graph. Cloning shares the connection.
#[derive(Clone)]
pub struct Client {
    service: Service,
}

/// A stream of new changes; see [`Client::watch`].
pub struct Watch {
    stream: tonic::Streaming<pb::WatchChangesResponse>,
}

#[derive(Clone)]
struct Headers {
    authorization: Option<AsciiMetadataValue>,
    principal: AsciiMetadataValue,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Default for Connect {
    fn default() -> Self {
        Self {
            principal: DEFAULT_PRINCIPAL.to_owned(),
            token: None,
        }
    }
}

impl Connect {
    /// Edit for `principal`, such as `agent:summarizer`. The change log records it, and undo
    /// takes back only its edits. The app's own principal, `local`, is refused.
    pub fn principal(mut self, principal: impl Into<String>) -> Self {
        self.principal = principal.into();
        self
    }

    /// The bearer token for [`Connect::connect_to_url`].
    pub fn token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }

    /// Connects to the server for a graph folder or database file, from its endpoint file.
    pub async fn connect_to_graph(self, graph: impl AsRef<Path>) -> Result<Client> {
        let graph = graph.as_ref();
        let endpoint = match Endpoint::find(graph) {
            Ok(Some(endpoint)) => endpoint,
            Ok(None) => return Err(Error::NotServed { path: graph.to_owned() }),
            Err(error) => {
                return Err(Error::Endpoint {
                    path: Endpoint::path_for(graph),
                    message: error.to_string(),
                });
            }
        };
        self.token(endpoint.token).connect_to_url(endpoint.url).await
    }

    /// Connects to a server's address, such as `http://127.0.0.1:50211`.
    pub async fn connect_to_url(self, url: impl Into<String>) -> Result<Client> {
        let channel = Channel::from_shared(url.into()).map_err(|error| Error::Invalid(error.to_string()))?.connect().await?;
        self.over(channel)
    }

    /// A client for a server's address that connects on its first call, so it can be made outside
    /// an async context.
    pub fn connect_lazily_to_url(self, url: impl Into<String>) -> Result<Client> {
        let channel = Channel::from_shared(url.into()).map_err(|error| Error::Invalid(error.to_string()))?.connect_lazy();
        self.over(channel)
    }

    fn over(self, channel: Channel) -> Result<Client> {
        let header = |value: String| AsciiMetadataValue::try_from(value).map_err(|error| Error::Invalid(error.to_string()));
        let headers = Headers {
            authorization: self.token.map(|token| header(format!("Bearer {token}"))).transpose()?,
            principal: header(self.principal)?,
        };
        let service = GraphServiceClient::with_interceptor(channel, headers)
            .max_decoding_message_size(MESSAGE_LIMIT)
            .max_encoding_message_size(MESSAGE_LIMIT);
        Ok(Client { service })
    }
}

impl Interceptor for Headers {
    fn call(&mut self, mut request: tonic::Request<()>) -> Result<tonic::Request<()>, tonic::Status> {
        let metadata = request.metadata_mut();
        if let Some(authorization) = &self.authorization {
            metadata.insert("authorization", authorization.clone());
        }
        metadata.insert("x-kastalia-principal", self.principal.clone());
        Ok(request)
    }
}

impl Client {
    /// Connects to the server for a graph folder as [`DEFAULT_PRINCIPAL`].
    pub async fn connect(graph: impl AsRef<Path>) -> Result<Self> {
        Connect::default().connect_to_graph(graph).await
    }

    pub fn builder() -> Connect {
        Connect::default()
    }

    // --- The Graph ---

    /// The served graph and the principal this client edits for.
    pub async fn graph(&mut self) -> Result<pb::GraphInfo> {
        let response = self.service.get_graph(pb::GetGraphRequest {}).await?.into_inner();
        response.graph.ok_or_else(|| missing("graph"))
    }

    // --- Pages ---

    /// Every page: journals newest first, then named pages by title.
    pub async fn pages(&mut self) -> Result<Vec<pb::PageInfo>> {
        Ok(self.service.list_pages(pb::ListPagesRequest {}).await?.into_inner().pages)
    }

    /// The page titled `title`, ignoring case.
    pub async fn page(&mut self, title: &str) -> Result<Option<pb::PageInfo>> {
        let page = Some(pb::get_page_request::Page::Title(title.to_owned()));
        Ok(self.service.get_page(pb::GetPageRequest { page }).await?.into_inner().page)
    }

    /// The page with id `id`.
    pub async fn page_by_id(&mut self, id: &str) -> Result<Option<pb::PageInfo>> {
        let page = Some(pb::get_page_request::Page::Id(id.to_owned()));
        Ok(self.service.get_page(pb::GetPageRequest { page }).await?.into_inner().page)
    }

    /// The page whose readable identifier is `identifier`, such as `projects/kastalia`.
    pub async fn page_by_identifier(&mut self, identifier: &str) -> Result<Option<pb::PageInfo>> {
        let page = Some(pb::get_page_request::Page::Identifier(identifier.to_owned()));
        Ok(self.service.get_page(pb::GetPageRequest { page }).await?.into_inner().page)
    }

    /// The journal page of `date`, without creating it.
    pub async fn journal_page(&mut self, date: Date) -> Result<Option<pb::PageInfo>> {
        let page = Some(pb::get_page_request::Page::Journal(date));
        Ok(self.service.get_page(pb::GetPageRequest { page }).await?.into_inner().page)
    }

    /// Pages that meet `query`'s tag, attribute and time conditions, in its order, each with its
    /// metadata.
    pub async fn query_pages(&mut self, query: pb::NodeQuery) -> Result<Vec<pb::PageInfo>> {
        let request = pb::QueryPagesRequest { query: Some(query) };
        Ok(self.service.query_pages(request).await?.into_inner().pages)
    }

    /// Blocks that meet `query`'s tag, attribute and time conditions, in its order.
    pub async fn query_blocks(&mut self, query: pb::NodeQuery) -> Result<Vec<pb::BlockInfo>> {
        let request = pb::QueryBlocksRequest { query: Some(query) };
        Ok(self.service.query_blocks(request).await?.into_inner().blocks)
    }

    /// Runs a query in Kastalia's query language, as a query block holds it, such as
    /// `"table title, status\nwhere status in (todo, doing)\nsort priority desc"`. Relative dates
    /// count from the graph's local day; a query that does not read fails with each problem.
    pub async fn query(&mut self, text: &str) -> Result<pb::RunQueryResponse> {
        self.query_with(text, None, 0).await
    }

    /// Runs a query with relative dates counted from `today`, and at most `limit` rows when the query
    /// sets no lower limit (0 = 1000).
    pub async fn query_with(&mut self, text: &str, today: Option<Date>, limit: u32) -> Result<pb::RunQueryResponse> {
        let request = pb::RunQueryRequest { text: text.to_owned(), today, limit };
        Ok(self.service.run_query(request).await?.into_inner())
    }

    /// A page with its whole outline.
    pub async fn tree(&mut self, page: &str) -> Result<pb::Page> {
        let response = self.service.get_tree(pb::GetTreeRequest { page: page.to_owned() }).await?.into_inner();
        response.page.ok_or_else(|| missing("page"))
    }

    /// Journal pages, newest first.
    pub async fn journals(&mut self) -> Result<Vec<pb::PageInfo>> {
        Ok(self.service.list_journals(pb::ListJournalsRequest {}).await?.into_inner().pages)
    }

    /// Pages pinned to Favorites.
    pub async fn favorites(&mut self) -> Result<Vec<pb::PageInfo>> {
        Ok(self.service.list_favorites(pb::ListFavoritesRequest {}).await?.into_inner().pages)
    }

    // --- Blocks ---

    /// One block without its children.
    pub async fn block(&mut self, id: &str) -> Result<Option<pb::BlockInfo>> {
        Ok(self.service.get_block(pb::GetBlockRequest { block: id.to_owned() }).await?.into_inner().block)
    }

    /// A page's or block's direct children.
    pub async fn children(&mut self, parent: &str) -> Result<Vec<pb::BlockInfo>> {
        Ok(self.service.list_children(pb::ListChildrenRequest { parent: parent.to_owned() }).await?.into_inner().blocks)
    }

    // --- Search, Tags and References ---

    /// Pages by title and blocks by text containing `query`, ignoring case; pages first.
    pub async fn search(&mut self, query: &str, limit: u32) -> Result<Vec<pb::Hit>> {
        let request = pb::SearchRequest { query: query.to_owned(), limit };
        Ok(self.service.search(request).await?.into_inner().hits)
    }

    /// Every tag, from block text and `tags` properties, with how many pages and blocks carry it.
    pub async fn tags(&mut self) -> Result<Vec<pb::Tag>> {
        Ok(self.service.list_tags(pb::ListTagsRequest {}).await?.into_inner().tags)
    }

    /// Blocks tagged `tag`, written with or without its `#`, in their text or `tags` property.
    pub async fn tagged(&mut self, tag: &str) -> Result<Vec<pb::BlockInfo>> {
        Ok(self.service.list_tagged(pb::ListTaggedRequest { tag: tag.to_owned() }).await?.into_inner().blocks)
    }

    /// Pages whose `tags` property holds `tag`, in page order.
    pub async fn tagged_pages(&mut self, tag: &str) -> Result<Vec<pb::PageInfo>> {
        Ok(self.service.list_tagged(pb::ListTaggedRequest { tag: tag.to_owned() }).await?.into_inner().pages)
    }

    /// Tasks in one of the graph's own `states`, by name, such as `waiting`.
    pub async fn tasks_in_states(&mut self, states: &[&str]) -> Result<Vec<pb::BlockInfo>> {
        let request = pb::ListTasksRequest {
            statuses: Vec::new(),
            states: states.iter().map(|state| (*state).to_owned()).collect(),
        };
        Ok(self.service.list_tasks(request).await?.into_inner().blocks)
    }

    /// Tasks in page and outline order, only those with one of `statuses` unless it is empty. Each
    /// block's `status`, `priority`, `scheduled`, `deadline` and `logbook/<entry>` properties describe
    /// the task.
    pub async fn tasks(&mut self, statuses: &[TaskStatus]) -> Result<Vec<pb::BlockInfo>> {
        let request = pb::ListTasksRequest {
            statuses: statuses.iter().map(|status| *status as i32).collect(),
            states: Vec::new(),
        };
        Ok(self.service.list_tasks(request).await?.into_inner().blocks)
    }

    /// Blocks on other pages that reference `page`, grouped by page.
    pub async fn backlinks(&mut self, page: &str) -> Result<Vec<pb::Backlinks>> {
        Ok(self.service.list_backlinks(pb::ListBacklinksRequest { page: page.to_owned() }).await?.into_inner().groups)
    }

    /// Blocks that reference or embed `block` by its id, grouped by page, its own page included.
    pub async fn block_references(&mut self, block: &str) -> Result<Vec<pb::Backlinks>> {
        let request = pb::ListBlockReferencesRequest { block: block.to_owned() };
        Ok(self.service.list_block_references(request).await?.into_inner().groups)
    }

    /// Blocks on other pages that mention `page`'s title without referencing it.
    pub async fn unlinked_references(&mut self, page: &str) -> Result<Vec<pb::Backlinks>> {
        let request = pb::ListUnlinkedReferencesRequest { page: page.to_owned() };
        Ok(self.service.list_unlinked_references(request).await?.into_inner().groups)
    }

    /// The page titles a block references, as written.
    pub async fn references(&mut self, block: &str) -> Result<Vec<String>> {
        Ok(self.service.list_references(pb::ListReferencesRequest { block: block.to_owned() }).await?.into_inner().titles)
    }

    // --- Files ---

    /// An attached file's bytes.
    pub async fn read_file(&mut self, file: &pb::File) -> Result<Vec<u8>> {
        Ok(self.service.read_file(pb::ReadFileRequest { hash: file.hash.clone() }).await?.into_inner().data)
    }

    // --- Exporting ---

    /// Exports pages to `target` as the app's Export dialog does, replacing files already there.
    /// A PDF, or one page as Markdown, is written to `target` itself, with the files it links to
    /// in `assets` beside it; several pages as Markdown, or a website, make `target` a folder. A
    /// website holds only the pages the graph makes public, and deletes the files an earlier one left
    /// in `target`. The summary says which, and what does not show as it does in the app.
    pub async fn export(&mut self, request: pb::ExportPagesRequest, target: impl AsRef<Path>) -> Result<pb::ExportSummary> {
        let mut parts = self.service.export_pages(request).await?.into_inner();
        let mut summary: Option<pb::ExportSummary> = None;
        let mut file: Option<(String, Vec<u8>)> = None;
        let mut writer: Option<Writer> = None;
        loop {
            let part = parts.message().await?.map(|message| message.part);
            // A File Is Complete Once the Next One Starts or the Export Ends.
            if matches!(part, None | Some(Some(Part::File(_))))
                && let Some((path, bytes)) = file.take()
            {
                let folder = summary.as_ref().is_some_and(|summary| summary.folder);
                writer.get_or_insert_with(|| Writer::new(target.as_ref(), folder)).write(&path, &bytes)?;
            }
            match part {
                None => break,
                Some(Some(Part::Summary(sent))) => summary = Some(sent),
                Some(Some(Part::File(path))) => file = Some((path, Vec::new())),
                Some(Some(Part::Data(data))) => file.iter_mut().for_each(|(_, bytes)| bytes.extend_from_slice(&data)),
                // A Part From a Newer Server.
                Some(None) => {}
            }
        }
        let summary = summary.ok_or_else(|| Error::Invalid("the server sent an export without its summary".into()))?;
        writer.map_or(Ok(()), Writer::finish)?;
        Ok(summary)
    }

    // --- Changes ---

    /// Change-log entries after sequence number `after`, oldest first; 0 for the whole log.
    pub async fn changes_since(&mut self, after: i64) -> Result<Vec<pb::Change>> {
        Ok(self.service.list_changes(pb::ListChangesRequest { after }).await?.into_inner().changes)
    }

    /// Streams new changes after sequence number `after`, by anyone: the person in the app,
    /// this client, or other clients.
    pub async fn watch(&mut self, after: i64) -> Result<Watch> {
        let stream = self.service.watch_changes(pb::WatchChangesRequest { after }).await?.into_inner();
        Ok(Watch { stream })
    }

    // --- Editing ---

    /// Creates a page titled `title` with `blocks` as its outline, in one edit; no blocks gives it
    /// one empty block, as in the app.
    pub async fn create_page(&mut self, title: &str, blocks: &[Outline]) -> Result<String> {
        let request = pb::CreatePageRequest {
            title: title.to_owned(),
            blocks: blocks.iter().map(Outline::message).collect(),
        };
        Ok(self.service.create_page(request).await?.into_inner().page)
    }

    /// The page titled `title`, created with one empty block when missing.
    pub async fn ensure_page(&mut self, title: &str) -> Result<String> {
        Ok(self.service.ensure_page(pb::EnsurePageRequest { title: title.to_owned() }).await?.into_inner().page)
    }

    /// The journal page of `date`, created when missing, with the same id the app gives it.
    pub async fn journal(&mut self, date: Date) -> Result<String> {
        Ok(self.service.ensure_journal(pb::EnsureJournalRequest { date: Some(date) }).await?.into_inner().page)
    }

    /// Today's journal page on the serving machine, created when missing.
    pub async fn today(&mut self) -> Result<String> {
        Ok(self.service.ensure_journal(pb::EnsureJournalRequest { date: None }).await?.into_inner().page)
    }

    /// Renames a page and rewrites every reference to it, in one edit.
    pub async fn rename_page(&mut self, page: &str, title: &str) -> Result<()> {
        let request = pb::RenamePageRequest {
            page: page.to_owned(),
            title: title.to_owned(),
        };
        self.service.rename_page(request).await?;
        Ok(())
    }

    /// Deletes a page with its outline; undo brings it back.
    pub async fn delete_page(&mut self, page: &str) -> Result<()> {
        self.service.delete_page(pb::DeletePageRequest { page: page.to_owned() }).await?;
        Ok(())
    }

    /// Appends `blocks` with their children to the end of `page`, in one edit. Returns the ids of
    /// the top-level blocks.
    pub async fn append_outline(&mut self, page: &str, blocks: &[Outline]) -> Result<Vec<String>> {
        let request = pb::AppendOutlineRequest {
            page: page.to_owned(),
            blocks: blocks.iter().map(Outline::message).collect(),
        };
        Ok(self.service.append_outline(request).await?.into_inner().blocks)
    }

    /// Inserts `blocks` with their children under the page or block `parent`, in one edit. Returns the
    /// ids of the top-level blocks.
    pub async fn insert_outline(&mut self, parent: &str, position: Position, blocks: &[Outline]) -> Result<Vec<String>> {
        let request = pb::InsertOutlineRequest {
            parent: parent.to_owned(),
            position: Some(position.message()),
            blocks: blocks.iter().map(Outline::message).collect(),
        };
        Ok(self.service.insert_outline(request).await?.into_inner().blocks)
    }

    /// Inserts a block with `content` under the page or block `parent`.
    pub async fn insert_block(&mut self, parent: &str, position: Position, content: &str) -> Result<String> {
        let request = pb::InsertBlockRequest {
            parent: parent.to_owned(),
            position: Some(position.message()),
            content: content.to_owned(),
        };
        Ok(self.service.insert_block(request).await?.into_inner().block)
    }

    /// Replaces a block's text.
    pub async fn set_content(&mut self, block: &str, content: &str) -> Result<()> {
        self.edit_block(block, content, None).await
    }

    /// Replaces a block's text and, when `collapsed` is given, folds or unfolds it, in one edit
    /// that one undo reverts.
    pub async fn edit_block(&mut self, block: &str, content: &str, collapsed: Option<bool>) -> Result<()> {
        let request = pb::SetContentRequest {
            block: block.to_owned(),
            content: content.to_owned(),
            collapsed,
        };
        self.service.set_content(request).await?;
        Ok(())
    }

    /// Moves a block with its children under the page or block `parent`.
    pub async fn move_block(&mut self, block: &str, parent: &str, position: Position) -> Result<()> {
        let request = pb::MoveBlockRequest {
            block: block.to_owned(),
            parent: parent.to_owned(),
            position: Some(position.message()),
        };
        self.service.move_block(request).await?;
        Ok(())
    }

    /// Deletes a block with its children; undo brings them back.
    pub async fn delete_block(&mut self, block: &str) -> Result<()> {
        self.service.delete_block(pb::DeleteBlockRequest { block: block.to_owned() }).await?;
        Ok(())
    }

    /// Folds or unfolds a block.
    pub async fn set_collapsed(&mut self, block: &str, collapsed: bool) -> Result<()> {
        let request = pb::SetCollapsedRequest { block: block.to_owned(), collapsed };
        self.service.set_collapsed(request).await?;
        Ok(())
    }

    /// Moves a block to a task status, or with [`TaskStatus::Unspecified`] makes it a plain block again.
    /// Entering Doing starts a time log entry for this client's principal; leaving it stops the running
    /// one, all as one undoable edit.
    pub async fn set_task_status(&mut self, block: &str, status: TaskStatus) -> Result<()> {
        let request = pb::SetTaskStatusRequest {
            block: block.to_owned(),
            status: status as i32,
            state: None,
        };
        self.service.set_task_status(request).await?;
        Ok(())
    }

    /// Moves a block to one of the graph's own task statuses, by name, such as `waiting`.
    pub async fn set_task_state(&mut self, block: &str, state: &str) -> Result<()> {
        let request = pb::SetTaskStatusRequest {
            block: block.to_owned(),
            status: TaskStatus::Unspecified as i32,
            state: Some(state.to_owned()),
        };
        self.service.set_task_status(request).await?;
        Ok(())
    }

    /// Sets a typed property on a page or block.
    pub async fn set_property(&mut self, node: &str, key: &str, value: impl Into<Value>) -> Result<()> {
        let request = pb::SetPropertyRequest {
            node: node.to_owned(),
            key: key.to_owned(),
            value: Some(value.into().message()),
        };
        self.service.set_property(request).await?;
        Ok(())
    }

    /// Removes a property; removing a missing one does nothing.
    pub async fn remove_property(&mut self, node: &str, key: &str) -> Result<()> {
        let request = pb::SetPropertyRequest {
            node: node.to_owned(),
            key: key.to_owned(),
            value: None,
        };
        self.service.set_property(request).await?;
        Ok(())
    }

    /// Pins a page to Favorites, or unpins it.
    pub async fn set_favorite(&mut self, page: &str, favorite: bool) -> Result<()> {
        self.service.set_favorite(pb::SetFavoriteRequest { page: page.to_owned(), favorite }).await?;
        Ok(())
    }

    /// Sets a page's description, or removes it when `description` is blank.
    pub async fn set_description(&mut self, page: &str, description: &str) -> Result<()> {
        let request = pb::SetDescriptionRequest {
            page: page.to_owned(),
            description: description.to_owned(),
        };
        self.service.set_description(request).await?;
        Ok(())
    }

    /// Makes `tags` a page's or block's own tags. A block's inline `#tags` stay in its text.
    pub async fn set_tags(&mut self, node: &str, tags: &[&str]) -> Result<()> {
        let request = pb::SetTagsRequest {
            node: node.to_owned(),
            tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
        };
        self.service.set_tags(request).await?;
        Ok(())
    }

    /// Attaches `data` to a page or block as a file named `name`.
    pub async fn attach(&mut self, node: &str, name: &str, data: Vec<u8>) -> Result<pb::File> {
        let request = pb::AttachFileRequest {
            node: node.to_owned(),
            name: name.to_owned(),
            data,
        };
        self.service.attach_file(request).await?.into_inner().file.ok_or_else(|| missing("file"))
    }

    /// Detaches a file; undo attaches it again.
    pub async fn detach(&mut self, node: &str, file: &str) -> Result<()> {
        let request = pb::DetachFileRequest {
            node: node.to_owned(),
            file: file.to_owned(),
        };
        self.service.detach_file(request).await?;
        Ok(())
    }

    /// Undoes this principal's latest edit, never the person's or another agent's; returns whether
    /// there was one.
    pub async fn undo(&mut self) -> Result<bool> {
        Ok(self.service.undo(pb::UndoRequest {}).await?.into_inner().undone)
    }

    /// Redoes this principal's latest undone edit; returns whether there was one.
    pub async fn redo(&mut self) -> Result<bool> {
        Ok(self.service.redo(pb::RedoRequest {}).await?.into_inner().redone)
    }
}

impl std::fmt::Debug for Client {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Client").finish_non_exhaustive()
    }
}

impl Watch {
    /// The next batch of changes, oldest first; `None` once the server ends the stream.
    pub async fn next(&mut self) -> Result<Option<Vec<pb::Change>>> {
        Ok(self.stream.message().await?.map(|batch| batch.changes))
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn missing(what: &str) -> Error {
    Error::Status(tonic::Status::internal(format!("the server sent no {what}")))
}

/* === Tests === */
