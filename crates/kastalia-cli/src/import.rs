/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// `kastalia import`: imports another outliner's graph or an outline folder, as File > Import does.

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};

// Third Party Imports
use clap::{Args, ValueEnum};

// Local Imports
use crate::target::Target;
use kastalia_registry::config_dir;
use kastalia_runtime::Workspace;

/* === Structs === */

#[derive(Args, Debug)]
pub struct Arguments {
    /// A Logseq DB graph, a folder of Markdown files such as a Logseq file graph or an Obsidian vault, or one Markdown file
    source: PathBuf,

    /// The name, folder or graph.db of the graph to import into; it must not be open in the app
    graph: PathBuf,

    /// Create the graph when it does not exist
    #[arg(long)]
    create: bool,

    /// What the source is, instead of working it out
    #[arg(long, value_name = "FORMAT")]
    from: Option<Format>,
}

/* === Enums === */

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum Format {
    /// A Logseq DB graph: its folder or its db.sqlite
    Logseq,

    /// Markdown files
    Markdown,

    /// A folder laid out like Markdown files, with text in Kastalia's own markup
    Outline,
}

/* === Implementations === */

impl Format {
    /// What `source` looks like. An outline folder looks like Markdown, so it has to be named.
    fn of(source: &Path) -> Self {
        let is_database = source.extension().is_some_and(|extension| extension == "sqlite");
        if is_database || source.join("db.sqlite").is_file() { Self::Logseq } else { Self::Markdown }
    }
}

/* === Public Functions === */

pub fn run(arguments: Arguments) -> Result<(), String> {
    let source = &arguments.source;
    if !source.exists() {
        return Err(format!("{} does not exist", source.display()));
    }
    let target = Target::find(Some(&arguments.graph), arguments.create)?;
    let links = target.registered.as_ref().map(|graph| {
        graph.remotes.iter().filter(|remote| remote.is_server()).map(|r| (r.url.as_str(), r.account.as_str())).collect::<Vec<_>>()
    });
    let user = kastalia_typst::user_folder(&config_dir().join("settings.toml"));
    let mut workspace = Workspace::open_with_project(&target.path, links.as_deref(), &user)
        .map_err(|error| format!("cannot open {}: {error}", target.path.display()))?;
    let report = match arguments.from.unwrap_or_else(|| Format::of(source)) {
        Format::Logseq => kastalia_import::import_logseq(&mut workspace, source),
        Format::Markdown => kastalia_import::import_markdown(&mut workspace, source),
        Format::Outline => kastalia_import::import_outline(&mut workspace, source),
    }
    .map_err(|error| error.to_string())?;
    workspace.close().map_err(|error| error.to_string())?;
    println!("{}", report.summary());
    Ok(())
}
