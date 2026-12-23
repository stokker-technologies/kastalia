/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// `kastalia serve`: serves one graph's gRPC service without the desktop app, for scripts, agents and
// tests, on a server that keeps nothing on disk. It writes the endpoint file beside the graph, so
// the SDKs find it by the graph's folder.

/* === Imports === */

// Standard Library Imports
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::mpsc::Sender;

// Third Party Imports
use clap::Args;

// Local Imports
use crate::target::Target;
use kastalia_engine::{Graph, Host};
use kastalia_server::{GraphOptions, serve_graph};

/* === Constants === */

/// What `--help` says; the one-line summary is the command's own.
pub const ABOUT: &str = "Serve a graph to scripts and SDKs, without the app

Prints the address and writes graph.db.endpoint beside the graph, where the SDKs look for it. Stop it
with Ctrl+C. The app already serves the graph it has open, so this is for graphs that are not.";

/* === Structs === */

#[derive(Args, Debug)]
pub struct Arguments {
    /// The graph's name, folder or graph.db; the default graph when left out
    graph: Option<PathBuf>,

    /// Create the graph when it does not exist
    #[arg(long, requires = "graph", conflicts_with = "read_only")]
    create: bool,

    /// Refuse every change; works beside the app while it has the graph open
    #[arg(long)]
    read_only: bool,

    /// Listen on this address instead of a free port on 127.0.0.1
    #[arg(long, value_name = "IP:PORT")]
    address: Option<SocketAddr>,

    /// Require this bearer token instead of a random one
    #[arg(long)]
    token: Option<String>,

    /// Do not write graph.db.endpoint
    #[arg(long)]
    no_endpoint_file: bool,
}

/* === Public Functions === */

pub fn run(arguments: Arguments) -> Result<(), String> {
    let target = Target::find(arguments.graph.as_deref(), arguments.create)?;
    let mut options = GraphOptions {
        token: arguments.token,
        endpoint_file: !arguments.no_endpoint_file,
        ..GraphOptions::default()
    };
    if let Some(address) = arguments.address {
        options.address = address;
    }
    let graph =
        Graph::options().create(arguments.create).read_only(arguments.read_only).open(&target.path).map_err(|error| error.to_string())?;
    let database = graph.path().map(std::path::Path::to_path_buf);
    let (host, thread) = Host::spawn(graph).map_err(|error| error.to_string())?;
    let host = host.exporting(crate::export::exporter()?);
    let server = serve_graph(host, database.as_deref(), options).map_err(|error| error.to_string())?;
    // The Address on Standard Output Lets a Parent Process Connect Without Reading the Endpoint File.
    println!("{}", server.url());

    let (stop, stopped) = std::sync::mpsc::channel();
    stop_on_signal(stop);
    let _ = stopped.recv();
    server.stop();
    let graph = thread.join().map_err(|_| "the graph thread panicked".to_owned())?;
    graph.close().map_err(|error| error.to_string())
}

/* === Private Functions === */

/// Sends on `stop` at Ctrl+C or, with `KASTALIA_SERVE_STDIN` set, when standard input closes,
/// whichever comes first.
fn stop_on_signal(stop: Sender<()>) {
    let signal = stop.clone();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
        if let Ok(runtime) = runtime {
            let _ = runtime.block_on(tokio::signal::ctrl_c());
        }
        let _ = signal.send(());
    });
    if std::env::var_os("KASTALIA_SERVE_STDIN").is_some() {
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            let _ = stop.send(());
        });
    }
}
