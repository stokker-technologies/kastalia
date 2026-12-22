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
use std::net::SocketAddr;
use std::path::PathBuf;

// Third Party Imports
use clap::Args;

// Local Imports
use crate::target::Target;
use kastalia::Client;
use kastalia_mcp::{DEFAULT_PRINCIPAL, GraphTools, HttpServer, Scope};

/* === Constants === */

/// What `--help` says; the one-line summary is the command's own.
pub const ABOUT: &str = "Serve a graph to AI agents over the Model Context Protocol

Speaks MCP on standard input and output, for agents that start a command. The graph must be open in
the app or served by `kastalia serve`.";

/* === Structs === */

#[derive(Args, Debug)]
pub struct Arguments {
    /// The graph's name, folder or graph.db; the default graph when left out
    graph: Option<PathBuf>,

    /// The graph, as `kastalia-mcp` took it
    #[arg(long = "graph", value_name = "GRAPH", hide = true, conflicts_with = "graph")]
    graph_flag: Option<PathBuf>,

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
    let mut connect = Client::builder().principal(&arguments.principal);
    if let Some(token) = arguments.token {
        connect = connect.token(token);
    }
    let client = match arguments.url {
        Some(url) => connect.connect_to_url(url).await,
        None => {
            let graph = arguments.graph.or(arguments.graph_flag);
            connect.connect_to_graph(Target::find(graph.as_deref(), false)?.path).await
        }
    }
    .map_err(|error| error.to_string())?;
    let scope = if arguments.read_only { Scope::Read } else { Scope::Write };
    let tools = GraphTools::new(client, scope);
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
