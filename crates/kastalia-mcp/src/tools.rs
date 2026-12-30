/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! The MCP handler: tools over the graph service and pages as resources.

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    Implementation, ListResourceTemplatesResult, ListResourcesResult, PaginatedRequestParams, ReadResourceRequestParams,
    ReadResourceResponse, ReadResourceResult, Resource, ResourceContents, ResourceTemplate, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, Json, RoleServer, ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json_;

// Local Imports
use crate::views::{
    self, BacklinkGroup, BlockDetail, BlockLine, HitView, OutlineInput, PageSummary, PageView, PositionInput, TagView, TaskView,
    parse_instant,
};
use kastalia::proto;
use kastalia::{Client, Date, ExportFormat, ExportPagesRequest, TaskStatus};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/* === Constants === */

const PAGE_SCHEME: &str = "kastalia://page/";
const TODAY: &str = "kastalia://journal/today";

/// What the connection does, for the person who set it up. The Claude integration says the same.
const DESCRIPTION: &str = "Search, read and write the notes, journal and tasks open in the Kastalia desktop app. Runs on your computer.";

/// What an agent reads when it calls a tool while no graph is open.
pub const NO_GRAPH: &str = "no graph is open in Kastalia; open one and try again";

const INSTRUCTIONS: &str = "Tools for one Kastalia graph: an outliner of pages made of nested blocks, plus daily \
journal pages. Block text is plain Typst markup: *strong*, _emph_, `raw`, $math$, [[Page]] links and #tags \
(#rust, or #tag(\"Machine Learning\") for a name with spaces or one Typst defines, such as #tag(\"quote\")); \
@label quotes another block by the readable label in its `label` property (@label[text] shows text instead), and \
#embed(<label>) or #embed(\"Page\") as a whole block embeds it; give a block a label with set_property first if it \
has none (a bare ((block-id)) also still quotes a block). \
Text that starts with TODO, DOING, DONE or CANCELED and a space makes the block a task with that status. \
Find things with search, then read them with get_page or get_journal; results carry ids, which the editing \
tools take. Edits appear in the person's app at once and undo only your own changes; prefer one create_page or \
append_blocks call with a nested outline over many insert_block calls.";

/* === Enums === */

/// What a server's tools may do to its graph.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Scope {
    /// Reading tools and resources only.
    Read,
    /// Reading and editing, including undo and redo of the server's own edits.
    #[default]
    Write,
}

/* === Structs === */

/// The MCP server for one graph: tools and resources over a graph-service client.
#[derive(Clone)]
pub struct GraphTools {
    source: Source,
    scope: Scope,
    tool_router: ToolRouter<Self>,
}

/// Where the tools' graph-service client comes from.
#[derive(Clone)]
enum Source {
    /// One client for one graph, for the life of the server.
    Fixed(Box<Client>),
    /// Whichever graph a server offers agents at the time of each call.
    Follow(Arc<Follow>),
}

/// A client for the graph a server offers agents, made again whenever that graph changes.
struct Follow {
    principal: String,
    target: Box<dyn Fn() -> Result<Target, String> + Send + Sync>,
    current: Mutex<Option<(Target, Client)>>,
}

/// A graph on a graph service: the service's address and the graph's bearer token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub url: String,
    pub token: String,
}

/* --- Arguments --- */

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchArgs {
    /// Words to find in page titles and block text, ignoring case.
    pub query: String,
    /// At most this many hits; 20 when left out.
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListPagesArgs {
    /// Only titles starting with this text, ignoring case.
    #[serde(default)]
    pub prefix: Option<String>,
    /// Include journal days too.
    #[serde(default)]
    pub journals: bool,
    /// Only pages carrying every one of these tags, with or without #, ignoring case.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Only pages whose property matches: key to value (ignoring case; a page link also matches the
    /// linked page's title), or key to null to only require the property.
    #[serde(default)]
    pub properties: BTreeMap<String, Option<String>>,
    /// Only pages created or changed at or after / before these times: YYYY-MM-DD or RFC 3339.
    #[serde(default)]
    pub created_after: Option<String>,
    #[serde(default)]
    pub created_before: Option<String>,
    #[serde(default)]
    pub updated_after: Option<String>,
    #[serde(default)]
    pub updated_before: Option<String>,
    /// `title`, `created_at`, `updated_at`, or a property key; journals newest first, then titles,
    /// when left out.
    #[serde(default)]
    pub sort: Option<String>,
    /// Reverse the order; pages without a sorted property stay last.
    #[serde(default)]
    pub descending: bool,
    /// At most this many pages; 200 when left out.
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DescriptionArgs {
    /// The page's title, id or identifier.
    pub page: String,
    /// The description; empty removes it.
    pub description: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TagsArgs {
    /// The page's or block's id, or a page's title or identifier.
    pub node: String,
    /// The node's own tags, replacing the ones it has; a block's inline #tags stay in its text.
    pub tags: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PageArgs {
    /// The page's title, id or identifier.
    pub page: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ExportArgs {
    /// The pages' titles, ids or identifiers; every page, journals included, when left out.
    #[serde(default)]
    pub pages: Vec<String>,
    /// Leave out the pages filed under them.
    #[serde(default)]
    pub without_child_pages: bool,
    /// `pdf`, `pdf-a`, `markdown` or `website`; `pdf` when left out.
    #[serde(default)]
    pub format: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct IdArgs {
    /// The block's id.
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListJournalsArgs {
    /// At most this many days, newest first; 7 when left out.
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct JournalArgs {
    /// The day as YYYY-MM-DD; today when left out.
    #[serde(default)]
    pub date: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct BacklinksArgs {
    /// The page's title or id.
    pub page: String,
    /// Also list blocks that mention the title without linking it.
    #[serde(default)]
    pub unlinked: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TagArgs {
    /// The tag, with or without its #.
    pub tag: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct QueryArgs {
    /// The query, one clause per line: a view (`list`, `table title, status, deadline`, `tasks`), then
    /// `from` (#tag, [[Page]], journals, pages, with and/or/not), `where` (=, !=, <, <=, >, >=,
    /// `in (a, b)`, `contains("text")`, relative dates such as today+7d or this-week), `group by`,
    /// `sort field desc` and `limit n`. Use a table to read values.
    pub query: String,
    /// At most this many rows when the query sets no lower limit; 200 when left out.
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListTasksArgs {
    /// Only tasks with these statuses: `todo`, `doing`, `done`, `canceled`; open tasks (todo and doing)
    /// when left out, and every task when empty.
    #[serde(default)]
    pub statuses: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TaskStatusArgs {
    /// The block's id.
    pub id: String,
    /// `todo`, `doing`, `done` or `canceled`; null makes the block a plain block again. Doing starts a
    /// time log entry for you, and leaving Doing stops it.
    pub status: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreatePageArgs {
    pub title: String,
    /// The page's outline; one empty block when left out.
    #[serde(default)]
    pub blocks: Vec<OutlineInput>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AppendArgs {
    /// The page's title or id; today's journal when left out (created if needed).
    #[serde(default)]
    pub page: Option<String>,
    pub blocks: Vec<OutlineInput>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct InsertArgs {
    /// The page or block id to insert under.
    pub parent: String,
    /// Block text in Kastalia markup.
    pub content: String,
    #[serde(flatten)]
    pub position: PositionInput,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdateArgs {
    /// The block's id.
    pub id: String,
    /// The new text, replacing the old.
    #[serde(default)]
    pub content: Option<String>,
    /// Fold or unfold its children.
    #[serde(default)]
    pub collapsed: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct MoveArgs {
    /// The block's id.
    pub id: String,
    /// The page or block id to move it under.
    pub parent: String,
    #[serde(flatten)]
    pub position: PositionInput,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PropertyArgs {
    /// The page or block id.
    pub node: String,
    pub key: String,
    /// A string, number, boolean, {"date": "YYYY-MM-DD"} or {"node": "<id>"}; null removes it.
    pub value: Json_,
}

/* --- Results --- */

#[derive(Debug, Serialize, JsonSchema)]
pub struct Hits {
    pub hits: Vec<HitView>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Pages {
    pub pages: Vec<PageSummary>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct BlockReferences {
    pub references: Vec<BacklinkGroup>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Backlinks {
    pub linked: Vec<BacklinkGroup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unlinked: Option<Vec<BacklinkGroup>>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Tags {
    pub tags: Vec<TagView>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Tagged {
    /// Pages whose own tags hold the tag.
    pub pages: Vec<PageSummary>,
    /// Blocks tagged in their text or their own tags.
    pub blocks: Vec<BlockLine>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct QueryAnswer {
    /// The table's column fields, in order; empty for list and tasks views.
    pub columns: Vec<String>,
    pub rows: Vec<QueryRowView>,
    /// Whether more nodes matched than the limit let through.
    pub more: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct QueryRowView {
    /// The page's or block's id.
    pub id: String,
    /// `page` or `block`.
    pub kind: String,
    /// The id of the page the node is on.
    pub page: String,
    /// The group heading, when the query groups.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Each column's value by field, left out when the node has none.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Tasks {
    pub tasks: Vec<TaskView>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Created {
    /// The new page's or block's id.
    pub id: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Appended {
    /// The page written to.
    pub page: String,
    /// Ids of the new top-level blocks.
    pub blocks: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Changed {
    /// The node that changed.
    pub id: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Exported {
    /// The document, or the folder of files, on the computer this server runs on.
    pub path: String,
    /// The exported page's title, or how many pages there are.
    pub title: String,
    /// What does not show as it does in the app.
    pub problems: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct History {
    /// False when there was nothing of yours to undo or redo.
    pub changed: bool,
}

type Answer<T> = Result<Json<T>, String>;

/* === Implementations === */

impl GraphTools {
    /// Tools for the graph `client` reaches, limited to `scope`.
    pub fn new(client: Client, scope: Scope) -> Self {
        Self::with_source(Source::Fixed(Box::new(client)), scope)
    }

    /// Tools that act as `principal` on whichever graph a server offers agents: `target` names that
    /// graph at each call, or says why there is none, which the agent reads.
    pub fn following(
        principal: impl Into<String>, scope: Scope, target: impl Fn() -> Result<Target, String> + Send + Sync + 'static,
    ) -> Self {
        let follow = Follow {
            principal: principal.into(),
            target: Box::new(target),
            current: Mutex::new(None),
        };
        Self::with_source(Source::Follow(Arc::new(follow)), scope)
    }

    fn with_source(source: Source, scope: Scope) -> Self {
        let mut tool_router = Self::read_tools();
        if scope == Scope::Write {
            tool_router.merge(Self::write_tools());
        }
        Self { source, scope, tool_router }
    }

    pub fn scope(&self) -> Scope {
        self.scope
    }

    /// The names of the tools offered.
    pub fn tool_names(&self) -> Vec<String> {
        self.tool_router.list_all().into_iter().map(|tool| tool.name.into_owned()).collect()
    }

    fn client(&self) -> Result<Client, String> {
        match &self.source {
            Source::Fixed(client) => Ok(Client::clone(client)),
            Source::Follow(follow) => follow.client(),
        }
    }

    /// A page id from an id, a title or an identifier, looked up at once and taken in that order.
    async fn resolve(&self, page: &str) -> Result<String, String> {
        let (mut by_id, mut by_title, mut by_identifier) = (self.client()?, self.client()?, self.client()?);
        let (id, title, identifier) = tokio::join!(by_id.page_by_id(page), by_title.page(page), by_identifier.page_by_identifier(page));
        let found = not_an_id(id)?.or(title.map_err(fail)?).or(identifier.map_err(fail)?);
        found.map(|page| page.id).ok_or_else(|| format!("no page is titled, has the id or has the identifier {page:?}"))
    }

    /// The journal page of `date`, if that day has one.
    async fn journal_page(&self, date: &Date) -> Result<Option<String>, String> {
        Ok(self.client()?.journal_page(*date).await.map_err(fail)?.map(|page| page.id))
    }

    async fn page_view(&self, id: &str) -> Result<PageView, String> {
        Ok(PageView::from_message(self.client()?.tree(id).await.map_err(fail)?))
    }
}

impl Follow {
    fn client(&self) -> Result<Client, String> {
        let target = (self.target)()?;
        let mut current = self.current.lock().expect("graph client lock");
        if let Some((known, client)) = current.as_ref()
            && *known == target
        {
            return Ok(client.clone());
        }
        let client = Client::builder()
            .principal(self.principal.clone())
            .token(target.token.clone())
            .connect_lazily_to_url(target.url.clone())
            .map_err(fail)?;
        *current = Some((target, client.clone()));
        Ok(client)
    }
}

#[tool_router(router = read_tools)]
impl GraphTools {
    /// Finds pages by title, then blocks by text.
    #[tool(title = "Search Notes", annotations(read_only_hint = true))]
    async fn search(&self, Parameters(args): Parameters<SearchArgs>) -> Answer<Hits> {
        let hits = self.client()?.search(&args.query, args.limit.unwrap_or(20)).await.map_err(fail)?;
        Ok(Json(Hits {
            hits: hits.into_iter().map(HitView::from).collect(),
        }))
    }

    /// Lists pages with their ids, tags, description, properties and times; filters by tags,
    /// properties and times, and sorts by title, time or a property.
    #[tool(title = "List Pages", annotations(read_only_hint = true))]
    async fn list_pages(&self, Parameters(args): Parameters<ListPagesArgs>) -> Answer<Pages> {
        let prefix = args.prefix.as_deref().map(str::to_lowercase);
        let time = |text: &Option<String>| text.as_deref().map(parse_instant).transpose();
        let (sort, sort_attribute) = match args.sort.as_deref().map(str::trim) {
            None | Some("") => (proto::QuerySort::Unspecified, String::new()),
            Some("title" | "label") => (proto::QuerySort::Label, String::new()),
            Some("created_at") => (proto::QuerySort::CreatedAt, String::new()),
            Some("updated_at") => (proto::QuerySort::UpdatedAt, String::new()),
            Some(key) => (proto::QuerySort::Attribute, key.to_owned()),
        };
        let query = proto::NodeQuery {
            tags: args.tags.clone(),
            attributes: args
                .properties
                .iter()
                .map(|(key, value)| proto::AttributeCondition { key: key.clone(), value: value.clone() })
                .collect(),
            created_after_ms: time(&args.created_after)?,
            created_before_ms: time(&args.created_before)?,
            updated_after_ms: time(&args.updated_after)?,
            updated_before_ms: time(&args.updated_before)?,
            sort: sort as i32,
            sort_attribute,
            descending: args.descending,
            limit: 0,
        };
        let pages = self.client()?.query_pages(query).await.map_err(fail)?;
        let pages = pages
            .into_iter()
            .filter(|page| args.journals || page.journal.is_none())
            .filter(|page| prefix.as_ref().is_none_or(|prefix| page.title.to_lowercase().starts_with(prefix)))
            .take(args.limit.unwrap_or(200) as usize)
            .map(PageSummary::from)
            .collect();
        Ok(Json(Pages { pages }))
    }

    /// Reads a page: its properties and nested blocks with their ids.
    #[tool(title = "Read Page", annotations(read_only_hint = true))]
    async fn get_page(&self, Parameters(args): Parameters<PageArgs>) -> Answer<PageView> {
        let id = self.resolve(&args.page).await?;
        Ok(Json(self.page_view(&id).await?))
    }

    /// Reads one block with its page, parent and position.
    #[tool(title = "Read Block", annotations(read_only_hint = true))]
    async fn get_block(&self, Parameters(args): Parameters<IdArgs>) -> Answer<BlockDetail> {
        match self.client()?.block(&args.id).await.map_err(fail)? {
            Some(block) => Ok(Json(block.into())),
            None => Err(format!("no block has the id {:?}", args.id)),
        }
    }

    /// Lists the most recent journal days.
    #[tool(title = "List Journal Days", annotations(read_only_hint = true))]
    async fn list_journals(&self, Parameters(args): Parameters<ListJournalsArgs>) -> Answer<Pages> {
        let mut journals = self.client()?.journals().await.map_err(fail)?;
        journals.sort_by(|left, right| {
            let key = |page: &kastalia::PageInfo| page.journal.as_ref().map(|date| (date.year, date.month, date.day));
            key(right).cmp(&key(left))
        });
        let pages = journals.into_iter().take(args.limit.unwrap_or(7) as usize).map(PageSummary::from).collect();
        Ok(Json(Pages { pages }))
    }

    /// Reads a day's journal page, today unless a date is given.
    #[tool(title = "Read Journal", annotations(read_only_hint = true))]
    async fn get_journal(&self, Parameters(args): Parameters<JournalArgs>) -> Answer<PageView> {
        let date = match &args.date {
            Some(text) => views::parse_day(text)?,
            None => today(),
        };
        match self.journal_page(&date).await? {
            Some(id) => Ok(Json(self.page_view(&id).await?)),
            None => Err(format!("{} has no journal page yet", views::day(&date))),
        }
    }

    /// Lists blocks that link to a page, grouped by the page they are on.
    #[tool(title = "Find Links to a Page", annotations(read_only_hint = true))]
    async fn get_backlinks(&self, Parameters(args): Parameters<BacklinksArgs>) -> Answer<Backlinks> {
        let page = self.resolve(&args.page).await?;
        let mut client = self.client()?;
        let linked = client.backlinks(&page).await.map_err(fail)?.into_iter().map(BacklinkGroup::from).collect();
        let unlinked = match args.unlinked {
            true => Some(client.unlinked_references(&page).await.map_err(fail)?.into_iter().map(BacklinkGroup::from).collect()),
            false => None,
        };
        Ok(Json(Backlinks { linked, unlinked }))
    }

    /// Lists blocks that quote or embed a block, by its label (`@label`, `#embed(<label>)`) or its id (`((id))`),
    /// grouped by the page they are on.
    #[tool(title = "Find References to a Block", annotations(read_only_hint = true))]
    async fn get_block_references(&self, Parameters(args): Parameters<IdArgs>) -> Answer<BlockReferences> {
        let groups = self.client()?.block_references(&args.id).await.map_err(fail)?;
        Ok(Json(BlockReferences {
            references: groups.into_iter().map(BacklinkGroup::from).collect(),
        }))
    }

    /// Lists tags, from block text and page or block tags, with how many pages and blocks carry each.
    #[tool(title = "List Tags", annotations(read_only_hint = true))]
    async fn list_tags(&self) -> Answer<Tags> {
        let tags = self.client()?.tags().await.map_err(fail)?;
        Ok(Json(Tags {
            tags: tags.into_iter().map(TagView::from).collect(),
        }))
    }

    /// Lists the pages and blocks carrying a tag.
    #[tool(title = "Find Tagged Notes", annotations(read_only_hint = true))]
    async fn get_tagged(&self, Parameters(args): Parameters<TagArgs>) -> Answer<Tagged> {
        let mut client = self.client()?;
        let blocks = client.tagged(&args.tag).await.map_err(fail)?;
        let pages = client.tagged_pages(&args.tag).await.map_err(fail)?;
        Ok(Json(Tagged {
            pages: pages.into_iter().map(PageSummary::from).collect(),
            blocks: blocks.into_iter().map(BlockLine::from).collect(),
        }))
    }

    /// Runs a query in Kastalia's query language, the one query blocks hold, and returns the matching
    /// pages and blocks with any table columns' values.
    #[tool(title = "Run Query", annotations(read_only_hint = true))]
    async fn query(&self, Parameters(args): Parameters<QueryArgs>) -> Answer<QueryAnswer> {
        let found = self.client()?.query_with(&args.query, None, args.limit.unwrap_or(200).max(1)).await.map_err(fail)?;
        let columns: Vec<String> = found.columns.iter().map(|column| column.field.clone()).collect();
        let rows = found
            .rows
            .into_iter()
            .map(|row| QueryRowView {
                kind: match row.kind() {
                    proto::NodeKind::Page => "page",
                    _ => "block",
                }
                .to_owned(),
                values: columns.iter().zip(row.cells).filter_map(|(field, cell)| Some((field.clone(), cell.text?))).collect(),
                id: row.id,
                page: row.page,
                group: row.group,
            })
            .collect();
        Ok(Json(QueryAnswer { columns, rows, more: found.more }))
    }

    /// Lists tasks (blocks with a status) in page order, with priority, dates and logged time.
    #[tool(title = "List Tasks", annotations(read_only_hint = true))]
    async fn list_tasks(&self, Parameters(args): Parameters<ListTasksArgs>) -> Answer<Tasks> {
        let statuses = match &args.statuses {
            None => vec![TaskStatus::Todo, TaskStatus::Doing],
            Some(names) => names.iter().map(|name| task_status(Some(name))).collect::<Result<Vec<_>, _>>()?,
        };
        let blocks = self.client()?.tasks(&statuses).await.map_err(fail)?;
        let now = now_ms();
        Ok(Json(Tasks {
            tasks: blocks.into_iter().filter_map(|block| TaskView::of(block, now)).collect(),
        }))
    }

    /// Exports pages as one PDF or PDF/A, as Markdown, or as a website of HTML files, into a new
    /// temporary folder on the computer this server runs on, and returns its path. Copy the result to
    /// where it should stay. A website holds only the pages the graph makes public.
    #[tool(title = "Export Pages", annotations(read_only_hint = false, destructive_hint = false))]
    async fn export_pages(&self, Parameters(args): Parameters<ExportArgs>) -> Answer<Exported> {
        let (format, name) = match args.format.as_deref().unwrap_or("pdf") {
            "pdf" => (ExportFormat::Pdf, "export.pdf"),
            "pdf-a" => (ExportFormat::PdfA, "export.pdf"),
            "markdown" => (ExportFormat::Markdown, "export"),
            "website" => (ExportFormat::Website, "website"),
            other => return Err(format!("no export format is named {other:?}; use pdf, pdf-a, markdown or website")),
        };
        let mut pages = Vec::with_capacity(args.pages.len());
        for page in &args.pages {
            pages.push(self.resolve(page).await?);
        }
        // Agents Never Name a Path: Through the App, That Would Let Them Overwrite the Person's Files.
        let folder = tempfile::Builder::new().prefix("kastalia-export-").tempdir().map_err(|error| error.to_string())?;
        let mut path = folder.path().join(name);
        let request = ExportPagesRequest {
            pages,
            child_pages: !args.without_child_pages,
            format: format.into(),
            title: String::new(),
        };
        let summary = self.client()?.export(request, &path).await.map_err(fail)?;
        if format == ExportFormat::Markdown && !summary.folder {
            let document = path.with_extension("md");
            std::fs::rename(&path, &document).map_err(|error| error.to_string())?;
            path = document;
        }
        let _ = folder.keep();
        Ok(Json(Exported {
            path: path.display().to_string(),
            title: summary.title,
            problems: summary.problems,
        }))
    }
}

#[tool_router(router = write_tools)]
impl GraphTools {
    /// Creates a page with a nested outline, as one undoable edit.
    #[tool(title = "Create Page", annotations(read_only_hint = false, destructive_hint = false))]
    async fn create_page(&self, Parameters(args): Parameters<CreatePageArgs>) -> Answer<Created> {
        let blocks = args.blocks.iter().map(OutlineInput::outline).collect::<Result<Vec<_>, _>>()?;
        let id = self.client()?.create_page(&args.title, &blocks).await.map_err(fail)?;
        Ok(Json(Created { id }))
    }

    /// Appends a nested outline to the end of a page, or of today's journal, as one undoable edit.
    #[tool(title = "Append Blocks", annotations(read_only_hint = false, destructive_hint = false))]
    async fn append_blocks(&self, Parameters(args): Parameters<AppendArgs>) -> Answer<Appended> {
        let blocks = args.blocks.iter().map(OutlineInput::outline).collect::<Result<Vec<_>, _>>()?;
        let page = match &args.page {
            Some(page) => self.resolve(page).await?,
            None => self.client()?.journal(today()).await.map_err(fail)?,
        };
        let ids = self.client()?.append_outline(&page, &blocks).await.map_err(fail)?;
        Ok(Json(Appended { page, blocks: ids }))
    }

    /// Inserts one block under a page or block; at the end unless a position is given.
    #[tool(title = "Insert Block", annotations(read_only_hint = false, destructive_hint = false))]
    async fn insert_block(&self, Parameters(args): Parameters<InsertArgs>) -> Answer<Created> {
        let position = args.position.position()?;
        let id = self.client()?.insert_block(&args.parent, position, &args.content).await.map_err(fail)?;
        Ok(Json(Created { id }))
    }

    /// Replaces a block's text, folds or unfolds it, or both.
    #[tool(title = "Edit Block", annotations(read_only_hint = false, destructive_hint = true, idempotent_hint = true))]
    async fn update_block(&self, Parameters(args): Parameters<UpdateArgs>) -> Answer<Changed> {
        if args.content.is_none() && args.collapsed.is_none() {
            return Err("give content, collapsed or both".into());
        }
        let mut client = self.client()?;
        match &args.content {
            // Text and fold change together, as one edit and one undo step.
            Some(content) => client.edit_block(&args.id, content, args.collapsed).await.map_err(fail)?,
            None => client.set_collapsed(&args.id, args.collapsed.unwrap_or_default()).await.map_err(fail)?,
        }
        Ok(Json(Changed { id: args.id }))
    }

    /// Moves a block, with its children, under a new parent; at the end unless a position is given.
    #[tool(title = "Move Block", annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = true))]
    async fn move_block(&self, Parameters(args): Parameters<MoveArgs>) -> Answer<Changed> {
        let position = args.position.position()?;
        self.client()?.move_block(&args.id, &args.parent, position).await.map_err(fail)?;
        Ok(Json(Changed { id: args.id }))
    }

    /// Deletes a block and its children; undo brings them back.
    #[tool(title = "Delete Block", annotations(read_only_hint = false, destructive_hint = true, idempotent_hint = true))]
    async fn delete_block(&self, Parameters(args): Parameters<IdArgs>) -> Answer<Changed> {
        self.client()?.delete_block(&args.id).await.map_err(fail)?;
        Ok(Json(Changed { id: args.id }))
    }

    /// Sets a typed property on a page or block, or removes it with a null value.
    #[tool(title = "Set Property", annotations(read_only_hint = false, destructive_hint = true, idempotent_hint = true))]
    async fn set_property(&self, Parameters(args): Parameters<PropertyArgs>) -> Answer<Changed> {
        let mut client = self.client()?;
        match views::value_from_json(&args.value)? {
            Some(value) => client.set_property(&args.node, &args.key, value).await.map_err(fail)?,
            None => client.remove_property(&args.node, &args.key).await.map_err(fail)?,
        }
        Ok(Json(Changed { id: args.node }))
    }

    /// Sets a page's description; an empty one removes it.
    #[tool(title = "Set Description", annotations(read_only_hint = false, destructive_hint = true, idempotent_hint = true))]
    async fn set_description(&self, Parameters(args): Parameters<DescriptionArgs>) -> Answer<Changed> {
        let id = self.resolve(&args.page).await?;
        self.client()?.set_description(&id, &args.description).await.map_err(fail)?;
        Ok(Json(Changed { id }))
    }

    /// Replaces a page's or block's own tags. A block's inline #tags are part of its text: change
    /// them with update_block.
    #[tool(title = "Set Tags", annotations(read_only_hint = false, destructive_hint = true, idempotent_hint = true))]
    async fn set_tags(&self, Parameters(args): Parameters<TagsArgs>) -> Answer<Changed> {
        let mut client = self.client()?;
        let id = match not_an_id(client.block(&args.node).await)? {
            Some(block) => block.id,
            None => self.resolve(&args.node).await?,
        };
        let tags: Vec<&str> = args.tags.iter().map(String::as_str).collect();
        client.set_tags(&id, &tags).await.map_err(fail)?;
        Ok(Json(Changed { id }))
    }

    /// Moves a block to a task status as one undoable edit: doing starts your time log entry, and any
    /// other status stops it.
    #[tool(title = "Set Task Status", annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = true))]
    async fn set_task_status(&self, Parameters(args): Parameters<TaskStatusArgs>) -> Answer<Changed> {
        let status = task_status(args.status.as_deref())?;
        self.client()?.set_task_status(&args.id, status).await.map_err(fail)?;
        Ok(Json(Changed { id: args.id }))
    }

    /// Undoes your own most recent edit; the person's edits are never touched.
    #[tool(title = "Undo Own Edit", annotations(read_only_hint = false, destructive_hint = true))]
    async fn undo(&self) -> Answer<History> {
        Ok(Json(History {
            changed: self.client()?.undo().await.map_err(fail)?,
        }))
    }

    /// Redoes your own most recently undone edit.
    #[tool(title = "Redo Own Edit", annotations(read_only_hint = false, destructive_hint = true))]
    async fn redo(&self) -> Answer<History> {
        Ok(Json(History {
            changed: self.client()?.redo().await.map_err(fail)?,
        }))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for GraphTools {
    fn get_info(&self) -> ServerConfig {
        let capabilities = ServerCapabilities::builder().enable_tools().enable_resources().build();
        // Agents' Apps May Show These Beside the Connection.
        let server = Implementation::new("kastalia-mcp", env!("CARGO_PKG_VERSION"))
            .with_title("Kastalia")
            .with_description(DESCRIPTION)
            .with_website_url(env!("CARGO_PKG_REPOSITORY"));
        ServerConfig::new(capabilities).with_server_info(server).with_instructions(INSTRUCTIONS)
    }

    async fn list_resources(
        &self, _request: Option<PaginatedRequestParams>, _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        // Agents List Resources as They Start, Which May Be Before a Graph Is Open.
        let Ok(mut client) = self.client() else { return Ok(ListResourcesResult::with_all_items(Vec::new())) };
        let pages = client.pages().await.map_err(internal)?;
        let mut resources = vec![
            Resource::new(TODAY, "Today's Journal")
                .with_description("Today's journal page as a Markdown outline")
                .with_mime_type("text/markdown"),
        ];
        resources.extend(
            pages
                .into_iter()
                .filter(|page| page.journal.is_none())
                .map(|page| Resource::new(format!("{PAGE_SCHEME}{}", page.id), page.title).with_mime_type("text/markdown")),
        );
        Ok(ListResourcesResult::with_all_items(resources))
    }

    async fn list_resource_templates(
        &self, _request: Option<PaginatedRequestParams>, _context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, ErrorData> {
        let template = ResourceTemplate::new(format!("{PAGE_SCHEME}{{id}}"), "page")
            .with_description("A page, journal or not, as a Markdown outline with block ids")
            .with_mime_type("text/markdown");
        Ok(ListResourceTemplatesResult::with_all_items(vec![template]))
    }

    async fn read_resource(
        &self, request: ReadResourceRequestParams, _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        let uri = request.uri;
        let id = match uri.as_str() {
            TODAY => self.journal_page(&today()).await.map_err(|message| ErrorData::internal_error(message, None))?,
            other => other.strip_prefix(PAGE_SCHEME).map(str::to_owned),
        };
        let Some(id) = id else {
            return Err(ErrorData::resource_not_found(format!("no resource {uri}"), None));
        };
        let page = match self.client().map_err(|message| ErrorData::internal_error(message, None))?.tree(&id).await {
            Ok(page) => PageView::from_message(page),
            Err(error) if error.code() == Some(kastalia::Code::NotFound) => {
                return Err(ErrorData::resource_not_found(format!("no page {id}"), None));
            }
            Err(error) => return Err(internal(error)),
        };
        let text = views::markdown(&page);
        Ok(ReadResourceResponse::Complete(ReadResourceResult::new(vec![ResourceContents::text(text, uri).with_mime_type("text/markdown")])))
    }
}

/* === Private Functions === */

/// A service error as the tool error an agent reads.
/// The current time in Unix milliseconds.
fn now_ms() -> i64 {
    i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap_or(i64::MAX)
}

/// A task status by name; no name is no status.
fn task_status(name: Option<&str>) -> Result<TaskStatus, String> {
    Ok(match name.map(|name| name.trim().to_ascii_lowercase()).as_deref() {
        None => TaskStatus::Unspecified,
        Some("todo") => TaskStatus::Todo,
        Some("doing") => TaskStatus::Doing,
        Some("done") => TaskStatus::Done,
        Some("canceled" | "cancelled") => TaskStatus::Canceled,
        Some(other) => return Err(format!("{other:?} is not a status; use todo, doing, done or canceled")),
    })
}

fn fail(error: kastalia::Error) -> String {
    error.to_string()
}

/// A lookup by id, where text that is not an id finds nothing; any other failure stays one.
fn not_an_id<T>(found: kastalia::Result<Option<T>>) -> Result<Option<T>, String> {
    match found {
        Err(error) if error.code() == Some(kastalia::Code::InvalidArgument) => Ok(None),
        found => found.map_err(fail),
    }
}

fn internal(error: kastalia::Error) -> ErrorData {
    ErrorData::internal_error(error.to_string(), None)
}

/// Today on this machine, which serves journals for the same person as the app.
fn today() -> Date {
    let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    Date {
        year: now.year(),
        month: u32::from(u8::from(now.month())),
        day: u32::from(now.day()),
    }
}
