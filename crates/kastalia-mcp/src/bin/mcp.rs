/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// `kastalia-mcp`: gives AI agents one graph over the Model Context Protocol, through the graph
// service of the app or `kastalia-serve`. Speaks stdio unless `--http` names an address. Logs go to
// standard error, since standard output carries the protocol.

/* === Imports === */

// Standard Library Imports
use std::net::SocketAddr;
use std::process::ExitCode;

// Local Imports
use kastalia::Client;
use kastalia_mcp::{DEFAULT_PRINCIPAL, GraphTools, HttpServer, Scope};

/* === Constants === */

const USAGE: &str = "usage: kastalia-mcp (--graph <graph folder or graph.db> | --url <url> --token <token>)
                    [--principal <name>] [--read-only] [--http <ip:port>] [--http-token <token>]

Serves the graph over MCP on stdio, or over streamable HTTP at http://<ip:port>/mcp with --http.
--graph finds the graph service the app or kastalia-serve runs for that graph. Edits are made as
the principal (agent:mcp unless named) and undo only that principal's edits. --read-only offers
only the reading tools. --http-token makes HTTP requests carry Authorization: Bearer <token>.";

/* === Structs === */

#[derive(Default)]
struct Arguments {
    graph: Option<String>,
    url: Option<String>,
    token: Option<String>,
    principal: Option<String>,
    read_only: bool,
    http: Option<SocketAddr>,
    http_token: Option<String>,
}

/* === Private Functions === */

fn main() -> ExitCode {
    tracing_subscriber::fmt().with_writer(std::io::stderr).init();
    let arguments = match parse() {
        Ok(Some(arguments)) => arguments,
        Ok(None) => return ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("kastalia-mcp: {message}");
            return ExitCode::FAILURE;
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("kastalia-mcp: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(arguments)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("kastalia-mcp: {message}");
            ExitCode::FAILURE
        }
    }
}

fn parse() -> Result<Option<Arguments>, String> {
    let mut parsed = Arguments::default();
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        let mut value = || arguments.next().ok_or_else(|| format!("{argument} needs a value\n\n{USAGE}"));
        match argument.as_str() {
            "--graph" => parsed.graph = Some(value()?),
            "--url" => parsed.url = Some(value()?),
            "--token" => parsed.token = Some(value()?),
            "--principal" => parsed.principal = Some(value()?),
            "--http-token" => parsed.http_token = Some(value()?),
            "--http" => {
                let text = value()?;
                parsed.http = Some(text.parse().map_err(|error| format!("{text}: {error}"))?);
            }
            "--read-only" => parsed.read_only = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(None);
            }
            other => return Err(format!("unknown argument {other}\n\n{USAGE}")),
        }
    }
    if parsed.graph.is_some() == parsed.url.is_some() {
        return Err(format!("give either --graph or --url\n\n{USAGE}"));
    }
    Ok(Some(parsed))
}

async fn run(arguments: Arguments) -> Result<(), String> {
    let mut connect = Client::builder().principal(arguments.principal.as_deref().unwrap_or(DEFAULT_PRINCIPAL));
    if let Some(token) = arguments.token {
        connect = connect.token(token);
    }
    let client = match (arguments.graph, arguments.url) {
        (Some(graph), _) => connect.connect_to_graph(graph).await,
        (None, Some(url)) => connect.connect_to_url(url).await,
        (None, None) => unreachable!("parse requires --graph or --url"),
    }
    .map_err(|error| error.to_string())?;
    let scope = if arguments.read_only { Scope::Read } else { Scope::Write };
    let tools = GraphTools::new(client, scope);
    match arguments.http {
        Some(address) => {
            let server = HttpServer::start(tools, address, arguments.http_token).await.map_err(|error| error.to_string())?;
            eprintln!("kastalia-mcp: serving {}", server.url());
            let _ = tokio::signal::ctrl_c().await;
            server.stop().await;
            Ok(())
        }
        None => kastalia_mcp::serve_stdio(tools).await.map_err(|error| error.to_string()),
    }
}
