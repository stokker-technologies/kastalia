/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// `kastalia export`: writes a graph's pages as PDF, PDF/A or Markdown. A graph the app has open, or
// `kastalia serve` serves, is exported by that server, so what was just typed is in it. Any other is
// opened here to read, and exported the same way.

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};

// Third Party Imports
use clap::{Args, ValueEnum};

// Local Imports
use crate::target::Target;
use kastalia::{Client, Error, ExportFormat, ExportPagesRequest, ExportSummary};
use kastalia_engine::export::{Exporter, Format as Kind, Request};
use kastalia_engine::{DEFAULT_PRINCIPAL, Graph, Host};
use kastalia_registry::{cache_dir, config_dir};

/* === Constants === */

/// What `--help` says; the one-line summary is the command's own.
pub const ABOUT: &str = "Export a graph's pages as PDF, PDF/A or Markdown

Exports the whole graph unless --page names pages. Replaces files already at OUTPUT. PDFs use the
graph's own export template, as in the app.";

/* === Structs === */

#[derive(Args, Debug)]
pub struct Arguments {
    /// The graph's name, folder or graph.db
    graph: PathBuf,

    /// The file to write, or the folder when several pages export as Markdown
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
    let target = Target::find(Some(&arguments.graph), false)?;
    let format = arguments.format.unwrap_or_else(|| Format::of(&arguments.output));
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|error| error.to_string())?;
    let served = runtime.block_on(async {
        match Client::builder().connect_to_graph(&target.path).await {
            Ok(client) => through(client, &arguments, format).await,
            Err(error) => Err(error),
        }
    });
    let summary = match served {
        Ok(summary) => summary,
        // A Server That Crashed Leaves Its Endpoint File Behind, and Another May Have Taken Its Port.
        Err(Error::NotServed { .. } | Error::Connect(_)) => here(&target.path, &arguments, format, &runtime)?,
        Err(error) if error.code() == Some(kastalia::Code::Unauthenticated) => here(&target.path, &arguments, format, &runtime)?,
        Err(Error::Invalid(message)) => return Err(message),
        Err(Error::Status(status)) => return Err(status.message().to_owned()),
        Err(error) => return Err(error.to_string()),
    };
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

/// Has the server of an open graph export it.
async fn through(mut client: Client, arguments: &Arguments, format: Format) -> kastalia::Result<ExportSummary> {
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
    };
    let request = ExportPagesRequest {
        pages,
        child_pages: !arguments.no_child_pages,
        format: format.into(),
    };
    client.export(request, &arguments.output).await
}

/// Opens the graph here, only to read it, and exports it.
fn here(database: &Path, arguments: &Arguments, format: Format, runtime: &tokio::runtime::Runtime) -> Result<ExportSummary, String> {
    let graph = Graph::open_read_only(database).map_err(|error| error.to_string())?;
    let mut pages = Vec::new();
    for named in &arguments.pages {
        let found = graph.page(named).or_else(|| graph.page_by_id(kastalia_engine::convert::id(named).ok()?));
        pages.push(found.ok_or_else(|| format!("no page is titled {named}"))?.id);
    }
    let request = Request {
        pages,
        child_pages: !arguments.no_child_pages,
        format: match format {
            Format::Pdf => Kind::Pdf,
            Format::PdfA => Kind::PdfA,
            Format::Markdown => Kind::Markdown,
        },
    };
    let (host, thread) = Host::spawn(graph).map_err(|error| error.to_string())?;
    let host = host.exporting(exporter()?);
    let export = runtime.block_on(host.export(DEFAULT_PRINCIPAL, request)).map_err(|error| error.to_string())?;
    let summary = ExportSummary {
        folder: export.folder,
        title: export.title.clone(),
        pages: u32::try_from(export.pages).unwrap_or(u32::MAX),
        problems: export.problems.clone(),
    };
    export.write(&arguments.output).map_err(|error| error.to_string())?;
    drop(host);
    let _ = thread.join();
    Ok(summary)
}
