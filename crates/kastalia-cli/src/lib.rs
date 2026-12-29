/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! The `kastalia` command line.
//!
//! The desktop app calls [`dispatch`] first, so one program opens graphs, serves them, imports into
//! them and lists them. The `kastalia-cli` binary is the same command line without the app: Windows
//! installs it as `bin\kastalia.exe`, because a GUI executable has no console there, and it starts
//! the app when asked to open a graph.
//!
//! Both programs call [`worker`] before anything else, since exports draw and typeset in processes of
//! their own started from the running program.

/* === Modules === */

mod auth;
mod export;
mod forward;
mod graphs;
mod import;
mod mcp;
#[cfg(windows)]
mod path;
mod serve;
mod servers;
mod share;
mod target;
mod token;

/* === Re-Exports === */

pub use forward::forward;
pub use kastalia_engine::export::worker;
pub use target::Target;

/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;
use std::process::ExitCode;

// Third Party Imports
use clap::{Args, Parser, Subcommand};

// Local Imports

/* === Constants === */

const GRAPHS: &str = "GRAPH is a graph's name in the app, its folder, or its graph.db. Left out, it is the default graph.
`export` and `serve` also take the name of a graph on a server this device is logged in to.
KASTALIA_TOKEN logs `export` and `serve` in to the one graph a machine's token opens.
Write ./name for a folder that shares its name with a command.";

/* === Structs === */

/// Opens, serves and imports Kastalia graphs.
#[derive(Debug, Parser)]
#[command(name = "kastalia", bin_name = "kastalia", version, after_help = GRAPHS, args_conflicts_with_subcommands = true)]
struct Cli {
    #[command(flatten)]
    open: Open,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Args, Debug)]
struct Open {
    /// The graph to open in the app
    graph: Option<PathBuf>,

    /// Create the graph when it does not exist
    #[arg(long, requires = "graph")]
    create: bool,
}

/* === Enums === */

#[derive(Debug, Subcommand)]
enum Command {
    /// Serve a graph to scripts and SDKs, without the app
    #[command(long_about = serve::ABOUT)]
    Serve(serve::Arguments),

    /// Serve a graph to AI agents over the Model Context Protocol
    #[command(long_about = mcp::ABOUT)]
    Mcp(mcp::Arguments),

    /// Export pages as PDF, PDF/A, Markdown or a website
    #[command(long_about = export::ABOUT)]
    Export(export::Arguments),

    /// Log in to servers, without the app
    #[command(long_about = auth::ABOUT)]
    Auth(auth::Arguments),

    /// Share a graph with a person or a machine, such as a CI job
    #[command(long_about = share::SHARE)]
    Share(share::Share),

    /// Stop sharing a graph with a person or a machine
    #[command(long_about = share::UNSHARE)]
    Unshare(share::Unshare),

    /// Import a Logseq graph or a folder of Markdown files
    Import(import::Arguments),

    /// List the graphs the app knows
    Graphs,

    /// Put this command on your PATH, or take it off
    #[cfg(windows)]
    Path(path::Arguments),
}

/* === Public Functions === */

/// Runs the command this process was started with. Returns the graph to open in the app, `None`
/// when none was named, or the exit code of a command that is done.
pub fn dispatch() -> Result<Option<Target>, ExitCode> {
    let cli = Cli::try_parse().map_err(|error| {
        let _ = error.print();
        ExitCode::from(u8::try_from(error.exit_code()).unwrap_or(2))
    })?;
    let Some(command) = cli.command else {
        let Some(graph) = cli.open.graph else { return Ok(None) };
        return Target::find(Some(&graph), cli.open.create).map(Some).map_err(|message| report(&message));
    };
    // Standard Output Carries Results and, for `mcp`, the Protocol, So Logs Go to Standard Error.
    tracing_subscriber::fmt().with_writer(std::io::stderr).init();
    let result = match command {
        Command::Serve(arguments) => serve::run(arguments),
        Command::Mcp(arguments) => mcp::run(arguments),
        Command::Export(arguments) => export::run(arguments),
        Command::Auth(arguments) => auth::run(arguments),
        Command::Share(arguments) => share::share(arguments),
        Command::Unshare(arguments) => share::unshare(arguments),
        Command::Import(arguments) => import::run(arguments),
        Command::Graphs => graphs::run(),
        #[cfg(windows)]
        Command::Path(arguments) => path::run(arguments),
    };
    Err(match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => report(&message),
    })
}

/// This program's executable, through any link, so what is installed beside it is found. Windows
/// keeps the plain path, because its resolved form is one that few programs accept.
pub fn executable() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    if cfg!(windows) { Ok(exe) } else { exe.canonicalize() }
}

/// Prints `message` as this program's error and returns the failure code.
pub fn report(message: &str) -> ExitCode {
    eprintln!("kastalia: {message}");
    ExitCode::FAILURE
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn parse(arguments: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("kastalia").chain(arguments.iter().copied()))
    }

    #[test]
    fn the_command_line_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn a_graph_opens_and_a_command_runs() {
        let open = parse(&["notes"]).unwrap();
        assert_eq!(open.open.graph, Some(PathBuf::from("notes")));
        assert!(open.command.is_none());
        assert!(matches!(parse(&["serve", "notes", "--create"]).unwrap().command, Some(Command::Serve(_))));
        assert!(parse(&[]).unwrap().open.graph.is_none());
    }

    #[test]
    fn help_and_version_are_never_graphs() {
        for (flag, kind) in [("--help", clap::error::ErrorKind::DisplayHelp), ("--version", clap::error::ErrorKind::DisplayVersion)] {
            assert_eq!(parse(&[flag]).unwrap_err().kind(), kind);
        }
        assert_eq!(parse(&["--bogus"]).unwrap_err().exit_code(), 2);
    }

    #[test]
    fn export_needs_a_graph_and_an_output() {
        assert!(parse(&["export", "notes", "notes.pdf"]).is_ok());
        assert!(parse(&["export", "notes", "out", "--page", "Plans", "--page", "Ideas", "--no-child-pages", "--format", "pdf-a"]).is_ok());
        assert!(parse(&["export", "notes", "notes.pdf", "--server", "sync.example.com", "--delete-copy"]).is_ok());
        for arguments in [
            &["export", "notes"][..],
            &["export", "notes", "out", "--no-child-pages"],
            &["export", "notes", "out", "--no-sync", "--server", "sync.example.com"],
        ] {
            assert!(parse(arguments).is_err(), "{arguments:?}");
        }
    }

    #[test]
    fn auth_reads_like_gh_and_glab() {
        for arguments in [
            &["auth", "login", "--hostname", "sync.example.com"][..],
            &["auth", "login", "--insecure-storage", "--name", "Build Machine"],
            &["auth", "login", "--hostname", "sync.example.com", "--new"],
            &["auth", "login", "--hostname", "sync.example.com", "--phrase"],
            &["auth", "status"],
            &["auth", "logout", "--hostname", "sync.example.com", "--user", "ana"],
        ] {
            assert!(parse(arguments).is_ok(), "{arguments:?}");
        }
        assert!(parse(&["auth"]).is_err(), "it needs a command");
        assert!(parse(&["auth", "login", "--new", "--phrase"]).is_err(), "an account is new or it is not");
    }

    #[test]
    fn a_graph_is_shared_with_a_person_or_a_machine() {
        assert!(parse(&["share", "Test Reports"]).is_ok());
        assert!(parse(&["share", "Test Reports", "--machine", "Nightly tests", "--role", "editor", "--days", "90"]).is_ok());
        assert!(parse(&["unshare", "Test Reports", "Nightly tests"]).is_ok());
        for days in ["0", "366"] {
            assert!(parse(&["share", "Test Reports", "--days", days]).is_err(), "{days} days");
        }
        assert!(parse(&["unshare", "Test Reports"]).is_err(), "it says whom");
    }

    #[test]
    fn mcp_takes_a_graph_or_an_address() {
        // `--graph` Is How `kastalia-mcp` Named It, So Agents Set Up Before Keep Working.
        for arguments in [
            &["mcp", "notes"][..],
            &["mcp", "--graph", "notes"],
            &["mcp"],
            &["mcp", "--open"],
            &["mcp", "--url", "http://127.0.0.1:1", "--token", "t"],
        ] {
            assert!(parse(arguments).is_ok(), "{arguments:?}");
        }
        for arguments in [
            &["mcp", "notes", "--url", "http://127.0.0.1:1"][..],
            &["mcp", "a", "--graph", "b"],
            &["mcp", "--token", "t"],
            &["mcp", "notes", "--open"],
        ] {
            assert!(parse(arguments).is_err(), "{arguments:?}");
        }
    }

    #[test]
    fn the_claude_integration_starts_a_command_this_program_has() {
        let settings: serde_json::Value = serde_json::from_str(include_str!("../../../integrations/claude/.mcp.json")).unwrap();
        let server = &settings["mcpServers"]["kastalia"];
        assert_eq!(server["command"], "kastalia");
        let arguments: Vec<&str> = server["args"].as_array().unwrap().iter().map(|argument| argument.as_str().unwrap()).collect();
        assert!(parse(&arguments).is_ok(), "{arguments:?}");
    }
}
