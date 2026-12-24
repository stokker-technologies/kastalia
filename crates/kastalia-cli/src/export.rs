/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// `kastalia export`: writes a graph's pages as PDF, PDF/A, Markdown or a website. A graph the app has
// open, or `kastalia serve` serves, is exported by that server, so what was just typed is in it. Any
// other is opened here to read, and exported the same way. A graph that syncs with a server catches up first,
// and one only on a server is downloaded, still encrypted, and opened here.

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};
use std::time::Duration;

// Third Party Imports
use clap::{Args, ValueEnum};
use tempfile::TempDir;

// Local Imports
use crate::servers::{Found, Servers};
use crate::target::Target;
use crate::token::Run;
use kastalia::{Client, Error, ExportFormat, ExportPagesRequest, ExportSummary};
use kastalia_domain::NodeId;
use kastalia_engine::export::{Exporter, Format as Kind, Request};
use kastalia_engine::sync::follow_all;
use kastalia_engine::{Access, DEFAULT_PRINCIPAL, Graph, Host, Outcome};
use kastalia_registry::{cache_dir, config_dir};

/* === Constants === */

/// What `--help` says; the one-line summary is the command's own.
pub const ABOUT: &str = "Export a graph's pages as PDF, PDF/A, Markdown or a website

Exports the whole graph unless --page names pages. Replaces files already at OUTPUT. PDFs use the
graph's own export template, as in the app.

A website is a folder of HTML files for any web host. It holds only the pages the graph makes public:
in the app, Settings > Graphs says whether pages are public by default, and each page can differ.
Exporting to the same folder again deletes the pages that are no longer public.

GRAPH may be on a server this device is logged in to. It is downloaded encrypted, opened here and
kept as a synced copy, unless --delete-copy is given. A graph with a copy here syncs first.

With a machine's token in KASTALIA_TOKEN, GRAPH is the graph the token opens, and no copy is kept.";

/// How long a graph may take to catch up with its server before it is exported as it is here. An
/// unreachable server is noticed at once.
const CATCH_UP: Duration = Duration::from_secs(300);

/* === Structs === */

#[derive(Args, Debug)]
pub struct Arguments {
    /// The graph's name, folder or graph.db
    graph: PathBuf,

    /// The file to write, or the folder when several pages export as Markdown or a website
    output: PathBuf,

    /// Export this page, by title or id, with the pages filed under it; repeat for more
    #[arg(long = "page", value_name = "TITLE")]
    pages: Vec<String>,

    /// Leave out the pages filed under those --page names
    #[arg(long, requires = "pages")]
    no_child_pages: bool,

    /// What to write; PDF when OUTPUT ends in .pdf, else Markdown
    #[arg(long, value_name = "FORMAT")]
    format: Option<Format>,

    /// What the website is called; the graph's name when left out
    #[arg(long, value_name = "TITLE")]
    title: Option<String>,

    /// Find the graph on this server, by its name or address
    #[arg(long, value_name = "SERVER")]
    server: Option<String>,

    /// Delete the copy this downloads once it is exported; a copy already here stays
    #[arg(long)]
    delete_copy: bool,

    /// Export the copy on this device as it is, without reaching any server
    #[arg(long, conflicts_with_all = ["server", "delete_copy"])]
    no_sync: bool,
}

/// The graph to export, and what to do before and after.
struct Source {
    target: Target,

    /// Whether it was just downloaded, so it is up to date.
    fresh: bool,

    /// The folder of a copy to delete afterwards.
    temporary: Option<TempDir>,
}

/* === Enums === */

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum Format {
    /// One PDF, for reading and printing
    Pdf,

    /// One PDF/A-2b, for archiving
    PdfA,

    /// Markdown for Logseq, Obsidian and other apps, with attached files
    Markdown,

    /// A website of the public pages, as HTML files for any web host
    Website,
}

/* === Implementations === */

impl Format {
    fn of(output: &Path) -> Self {
        let is_pdf = output.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"));
        if is_pdf { Self::Pdf } else { Self::Markdown }
    }
}

/* === Public Functions === */

pub fn run(arguments: Arguments) -> Result<(), String> {
    let format = arguments.format.unwrap_or_else(|| Format::of(&arguments.output));
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|error| error.to_string())?;
    let by_token = match arguments.no_sync || arguments.server.is_some() {
        true => None,
        false => runtime.block_on(Run::from_environment(Some(&arguments.graph)))?,
    };
    let own = by_token.is_none().then(Servers::of_this_device);
    let servers = own.as_ref().or(by_token.as_ref().map(|run| &run.servers)).expect("one of the two");
    let source = match &by_token {
        Some(run) => runtime.block_on(async {
            let graph = run.graph(arguments.graph.to_str()).await?;
            let target = servers.keep(&graph).await?;
            run.end().await;
            Ok::<_, String>(Source { target, fresh: true, temporary: None })
        })?,
        None => runtime.block_on(locate(servers, &arguments))?,
    };
    let database = &source.target.path;
    let served = runtime.block_on(async {
        match Client::builder().connect_to_graph(database).await {
            Ok(client) => through(client, &source, &arguments, format).await,
            Err(error) => Err(error),
        }
    });
    let summary = match served {
        Ok(summary) => Ok(summary),
        // A Server That Crashed Leaves Its Endpoint File Behind, and Another May Have Taken Its Port.
        Err(Error::NotServed { .. } | Error::Connect(_)) => here(&source, servers, &arguments, format, &runtime),
        Err(error) if error.code() == Some(kastalia::Code::Unauthenticated) => here(&source, servers, &arguments, format, &runtime),
        Err(Error::Invalid(message)) => Err(message),
        Err(Error::Status(status)) => Err(status.message().to_owned()),
        Err(error) => Err(error.to_string()),
    };
    // Deleted Whether or Not the Export Worked, and Said When It Cannot Be: the Copy Is Readable.
    if let Some(folder) = source.temporary {
        let path = folder.path().display().to_string();
        folder.close().map_err(|error| format!("cannot delete the downloaded copy in {path}: {error}"))?;
    }
    let summary = summary?;
    for problem in &summary.problems {
        eprintln!("kastalia: {problem}");
    }
    println!("Exported {} to {}", summary.title, arguments.output.display());
    Ok(())
}

/// What this program exports with: the person's own Typst files, and itself as the workers.
pub fn exporter() -> Result<Exporter, String> {
    let program = crate::executable().map_err(|error| format!("cannot find this program: {error}"))?;
    Ok(Exporter::new(&program, Some(&config_dir()), Some(cache_dir().join("diagrams"))))
}

/* === Private Functions === */

/// Finds the graph on this device, or on a server this device is signed in to and downloads it.
async fn locate(servers: &Servers, arguments: &Arguments) -> Result<Source, String> {
    let here = |target| Source { target, fresh: false, temporary: None };
    let missing = match (&arguments.server, Target::find(Some(&arguments.graph), false)) {
        (None, Ok(target)) => return Ok(here(target)),
        (None, Err(missing)) => missing,
        (Some(server), _) => format!("no graph on {server} is named {}", arguments.graph.display()),
    };
    let Some(named) = arguments.graph.to_str().filter(|_| !arguments.no_sync) else { return Err(missing) };
    let distant = match servers.find(named, arguments.server.as_deref()).await? {
        None => return Err(missing),
        Some(Found::Here(target)) => return Ok(here(target)),
        Some(Found::There(distant)) => distant,
    };
    eprintln!("Downloading {} from {}", distant.name, distant.server.label());
    if arguments.delete_copy {
        let folder = tempfile::Builder::new().prefix("kastalia-").tempdir().map_err(|error| error.to_string())?;
        let path = servers.download(&distant, &folder.path().join("graph")).await?;
        let target = Target {
            path,
            name: distant.name,
            registered: None,
        };
        return Ok(Source {
            target,
            fresh: true,
            temporary: Some(folder),
        });
    }
    let target = servers.keep(&distant).await?;
    eprintln!("Kept a synced copy in {}", target.path.parent().unwrap_or(&target.path).display());
    Ok(Source { target, fresh: true, temporary: None })
}

/// Has the server of an open graph export it.
async fn through(mut client: Client, source: &Source, arguments: &Arguments, format: Format) -> kastalia::Result<ExportSummary> {
    let mut pages = Vec::new();
    for named in &arguments.pages {
        let found = match client.page(named).await? {
            Some(page) => page.id,
            None => client.page_by_id(named).await.ok().flatten().ok_or_else(|| Error::Invalid(format!("no page is titled {named}")))?.id,
        };
        pages.push(found);
    }
    let format = match format {
        Format::Pdf => ExportFormat::Pdf,
        Format::PdfA => ExportFormat::PdfA,
        Format::Markdown => ExportFormat::Markdown,
        Format::Website => ExportFormat::Website,
    };
    let request = ExportPagesRequest {
        pages,
        child_pages: !arguments.no_child_pages,
        format: format.into(),
        title: arguments.title.clone().unwrap_or_else(|| source.target.name.clone()),
    };
    client.export(request, &arguments.output).await
}

/// Opens the graph here and exports it, once it has caught up with its servers.
fn here(
    source: &Source, servers: &Servers, arguments: &Arguments, format: Format, runtime: &tokio::runtime::Runtime,
) -> Result<ExportSummary, String> {
    let text = |error: kastalia_engine::Error| error.to_string();
    let database = &source.target.path;
    let destinations = match &source.target.registered {
        Some(graph) if !source.fresh && !arguments.no_sync => runtime.block_on(servers.destinations(graph))?,
        _ => Vec::new(),
    };
    // Syncing Writes the Graph, and a Fresh Copy Has Its Template Files Written Out. A Graph Another
    // Program Holds Is That Program's to Sync, and Is Only Read.
    let writes = source.fresh || !destinations.is_empty();
    let writable = if writes { Graph::open(database).ok() } else { None };
    let syncs = writable.is_some() && !destinations.is_empty();
    let graph = writable.map_or_else(|| Graph::open_read_only(database), Ok).map_err(text)?;
    let (host, thread) = Host::spawn(graph).map_err(|error| error.to_string())?;
    let host = host.exporting(exporter()?);
    let exported = runtime.block_on(async {
        if syncs {
            let replicas = follow_all(&host, database, &destinations).await.map_err(text)?;
            for (to, replica) in destinations.iter().zip(&replicas) {
                let caught_up = match replica {
                    Some(replica) => replica.caught_up(CATCH_UP).await,
                    None => Err("this device is not logged in to it".to_owned()),
                };
                if let Err(reason) = caught_up {
                    eprintln!("kastalia: exporting the copy on this device, which may be out of date with {}: {reason}", to.name);
                }
            }
        }
        let request = Request {
            pages: pages(&host, arguments.pages.clone()).await?,
            child_pages: !arguments.no_child_pages,
            format: match format {
                Format::Pdf => Kind::Pdf,
                Format::PdfA => Kind::PdfA,
                Format::Markdown => Kind::Markdown,
                Format::Website => Kind::Website,
            },
            title: arguments.title.clone().unwrap_or_else(|| source.target.name.clone()),
        };
        host.export(DEFAULT_PRINCIPAL, request).await.map_err(text)
    });
    // The Graph Closes Before Its Folder May Be Deleted.
    drop(host);
    if let Ok(graph) = thread.join() {
        graph.close().map_err(text)?;
    }
    let export = exported?;
    let summary = ExportSummary {
        folder: export.folder,
        title: export.title.clone(),
        pages: u32::try_from(export.pages).unwrap_or(u32::MAX),
        problems: export.problems.clone(),
    };
    export.write(&arguments.output).map_err(|error| error.to_string())?;
    Ok(summary)
}

/// The ids of the pages `named` by title or id.
async fn pages(host: &Host, named: Vec<String>) -> Result<Vec<NodeId>, String> {
    let found = host.run(DEFAULT_PRINCIPAL.to_owned(), Access::Read, move |graph| {
        let find = |named: String| {
            let page = graph.page(&named).or_else(|| graph.page_by_id(kastalia_engine::convert::id(&named).ok()?));
            page.map(|page| page.id).ok_or_else(|| format!("no page is titled {named}"))
        };
        named.into_iter().map(find).collect()
    });
    match found.await {
        Some(Outcome::Ran(pages)) => pages,
        Some(Outcome::Declined) | None => Err("the graph was closed".to_owned()),
    }
}
