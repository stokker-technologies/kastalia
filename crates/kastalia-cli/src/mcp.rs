/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// `kastalia mcp`: gives AI agents one graph over the Model Context Protocol, through the graph
// service of the app or `kastalia serve`. Speaks stdio unless `--http` names an address.

/* === Imports === */

// Standard Library Imports
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

// Third Party Imports
use clap::Args;

// Local Imports
use crate::target::{Target, registry};
use kastalia::{Client, Endpoint};
use kastalia_mcp::{DEFAULT_PRINCIPAL, GraphTools, HttpServer, NO_GRAPH, Scope};
use kastalia_registry::Registry;

/* === Constants === */

/// What `--help` says; the one-line summary is the command's own.
pub const ABOUT: &str = "Serve a graph to AI agents over the Model Context Protocol

Speaks MCP on standard input and output, for agents that start a command. The graph must be open in
the app or served by `kastalia serve`. With --open the agent works on whichever graph is open, and may
start before the app does.";

/// How long a server on this computer may take to answer before it counts as gone.
const PATIENCE: Duration = Duration::from_millis(250);

/* === Structs === */

#[derive(Args, Debug)]
pub struct Arguments {
    /// The graph's name, folder or graph.db; the default graph when left out
    graph: Option<PathBuf>,

    /// The graph, as `kastalia-mcp` took it
    #[arg(long = "graph", value_name = "GRAPH", hide = true, conflicts_with = "graph")]
    graph_flag: Option<PathBuf>,

    /// Follow the graph open in the app, whichever it is, and wait for one while none is
    #[arg(long, conflicts_with_all = ["graph", "graph_flag", "url"])]
    open: bool,

    /// Use the graph service at this address instead of finding a graph's own
    #[arg(long, conflicts_with_all = ["graph", "graph_flag"])]
    url: Option<String>,

    /// The token for --url
    #[arg(long, requires = "url")]
    token: Option<String>,

    /// Make edits as this principal, which undoes only its own
    #[arg(long, value_name = "NAME", default_value = DEFAULT_PRINCIPAL)]
    principal: String,

    /// Offer only the reading tools
    #[arg(long)]
    read_only: bool,

    /// Serve streamable HTTP at http://IP:PORT/mcp instead of standard input and output
    #[arg(long, value_name = "IP:PORT")]
    http: Option<SocketAddr>,

    /// Require this bearer token over HTTP
    #[arg(long, value_name = "TOKEN", requires = "http")]
    http_token: Option<String>,
}

/* === Public Functions === */

pub fn run(arguments: Arguments) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|error| error.to_string())?;
    runtime.block_on(serve(arguments))
}

/* === Private Functions === */

async fn serve(arguments: Arguments) -> Result<(), String> {
    let scope = if arguments.read_only { Scope::Read } else { Scope::Write };
    let tools = match arguments.open {
        true => GraphTools::following(&arguments.principal, scope, open_graph),
        false => GraphTools::new(connect(&arguments).await?, scope),
    };
    match arguments.http {
        Some(address) => {
            let server = HttpServer::start(tools, address, arguments.http_token).await.map_err(|error| error.to_string())?;
            println!("{}", server.url());
            let _ = tokio::signal::ctrl_c().await;
            server.stop().await;
            Ok(())
        }
        None => kastalia_mcp::serve_stdio(tools).await.map_err(|error| error.to_string()),
    }
}

/// A client for the one graph `arguments` name.
async fn connect(arguments: &Arguments) -> Result<Client, String> {
    let mut connect = Client::builder().principal(&arguments.principal);
    if let Some(token) = &arguments.token {
        connect = connect.token(token);
    }
    match &arguments.url {
        Some(url) => connect.connect_to_url(url).await,
        None => {
            let graph = arguments.graph.as_ref().or(arguments.graph_flag.as_ref());
            connect.connect_to_graph(Target::find(graph.map(PathBuf::as_path), false)?.path).await
        }
    }
    .map_err(|error| error.to_string())
}

/// The graph service of the graph that is open now.
fn open_graph() -> Result<kastalia_mcp::Target, String> {
    let Endpoint { url, token, .. } = open_in(&registry()?)?.ok_or(NO_GRAPH)?;
    Ok(kastalia_mcp::Target { url, token })
}

/// The endpoint of the one graph of the app's list that is being served.
fn open_in(registry: &Registry) -> Result<Option<Endpoint>, String> {
    let mut found: Vec<(&str, SystemTime, Endpoint)> = Vec::new();
    for graph in &registry.graphs {
        let Ok(Some(endpoint)) = Endpoint::find(&graph.path) else { continue };
        let written = std::fs::metadata(Endpoint::path_for(&graph.path)).and_then(|file| file.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
        // An App That Crashed Leaves Its File Behind and Takes the Same Address Again, So the Newest File Counts.
        match found.iter_mut().find(|(_, _, known)| known.url == endpoint.url) {
            Some(known) if known.1 < written => *known = (&graph.name, written, endpoint),
            Some(_) => {}
            None => found.push((&graph.name, written, endpoint)),
        }
    }
    found.retain(|(_, _, endpoint)| answers(&endpoint.url));
    if found.len() > 1 {
        let names: Vec<&str> = found.iter().map(|(name, _, _)| *name).collect();
        return Err(format!("several graphs are being served: {}; stop `kastalia serve` or close all but one", names.join(", ")));
    }
    Ok(found.pop().map(|(_, _, endpoint)| endpoint))
}

/// Whether a server listens at `url`, such as `http://127.0.0.1:47630`.
fn answers(url: &str) -> bool {
    let address = url.strip_prefix("http://").and_then(|address| address.parse().ok());
    address.is_some_and(|address| TcpStream::connect_timeout(&address, PATIENCE).is_ok())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn the_open_graph_is_the_one_whose_server_answers() {
        let folder = tempfile::tempdir().unwrap();
        let mut registry = Registry::default();
        let paths = ["Notes", "Work", "Old"].map(|name| registry.create_in(name, folder.path()).unwrap().path.clone());
        let serve = |path: &PathBuf, url: String, token: &str| {
            let pid = 1;
            Endpoint { url, token: token.to_owned(), pid }.write(path).unwrap()
        };
        let open = |registry: &Registry| open_in(registry).map(|found| found.map(|endpoint| endpoint.token));
        assert_eq!(open(&registry), Ok(None));

        let app = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", app.local_addr().unwrap());
        // The App Crashed With Old Open, Then Started Again With Notes at the Same Address.
        let stale = serve(&paths[2], url.clone(), "old");
        std::fs::File::options().write(true).open(stale).unwrap().set_modified(SystemTime::UNIX_EPOCH).unwrap();
        serve(&paths[0], url, "notes");
        let gone = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        serve(&paths[1], format!("http://{gone}"), "work");
        assert_eq!(open(&registry), Ok(Some("notes".to_owned())));

        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        serve(&paths[1], format!("http://{}", other.local_addr().unwrap()), "work");
        assert!(open(&registry).unwrap_err().contains("Notes, Work"));
    }
}
