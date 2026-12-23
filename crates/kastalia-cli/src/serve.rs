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
// the SDKs find it by the graph's folder. A graph on a server the device is signed in to stays in
// step with it meanwhile, as in the app.

/* === Imports === */

// Standard Library Imports
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

// Third Party Imports
use clap::Args;

// Local Imports
use crate::servers::{Found, Servers};
use crate::target::Target;
use kastalia_engine::sync::{Destination, Replica, Status, follow_all};
use kastalia_engine::{Graph, Host};
use kastalia_server::{GraphOptions, serve_graph};

/* === Constants === */

/// What `--help` says; the one-line summary is the command's own.
pub const ABOUT: &str = "Serve a graph to scripts and SDKs, without the app

Prints the address and writes graph.db.endpoint beside the graph, where the SDKs look for it. Stop it
with Ctrl+C. The app already serves the graph it has open, so this is for graphs that are not.

A graph that syncs with a server keeps syncing while it is served. One that is only on a server this
device is logged in to is downloaded first, and kept.";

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

    /// Reach no server: serve the copy on this device without syncing it
    #[arg(long)]
    no_sync: bool,

    /// Do not write graph.db.endpoint
    #[arg(long)]
    no_endpoint_file: bool,
}

/* === Public Functions === */

pub fn run(arguments: Arguments) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("kastalia-sync")
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    let servers = Servers::of_this_device();
    let target = match Target::find(arguments.graph.as_deref(), arguments.create) {
        Err(missing) if !arguments.no_sync && !arguments.read_only => runtime.block_on(fetch(&servers, &arguments, missing))?,
        found => found?,
    };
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
    let destinations = match &target.registered {
        Some(graph) if !arguments.no_sync && !arguments.read_only => runtime.block_on(servers.destinations(graph))?,
        _ => Vec::new(),
    };
    let syncing = match &database {
        Some(database) if !destinations.is_empty() => runtime.block_on(sync(&host, database, &destinations))?,
        _ => Vec::new(),
    };
    let server = serve_graph(host, database.as_deref(), options).map_err(|error| error.to_string())?;
    // The Address on Standard Output Lets a Parent Process Connect Without Reading the Endpoint File.
    println!("{}", server.url());

    let (stop, stopped) = std::sync::mpsc::channel();
    stop_on_signal(stop);
    let _ = stopped.recv();
    server.stop();
    // The Graph's Thread Ends Once Nothing Can Call It, the Sync Included.
    drop(syncing);
    drop(runtime);
    let graph = thread.join().map_err(|_| "the graph thread panicked".to_owned())?;
    graph.close().map_err(|error| error.to_string())
}

/* === Private Functions === */

/// Downloads the graph the command names from a server this device is signed in to, or fails with
/// `missing` when none has it.
async fn fetch(servers: &Servers, arguments: &Arguments, missing: String) -> Result<Target, String> {
    let Some(named) = arguments.graph.as_deref().and_then(Path::to_str) else { return Err(missing) };
    match servers.find(named, None).await? {
        None => Err(missing),
        Some(Found::Here(target)) => Ok(target),
        Some(Found::There(distant)) => {
            tracing::info!(graph = distant.name, server = distant.server.label(), "downloading");
            servers.keep(&distant).await
        }
    }
}

/// Keeps the graph in step with its servers until the replicas are dropped, and logs when one goes
/// out of reach or comes back.
async fn sync(host: &Host, database: &Path, destinations: &[Destination]) -> Result<Vec<Replica>, String> {
    let replicas = follow_all(host, database, destinations).await.map_err(|error| error.to_string())?;
    for (to, replica) in destinations.iter().zip(&replicas) {
        let server = to.name.clone();
        let Some(replica) = replica else {
            tracing::warn!(server, "not syncing: this device is not logged in; use the app or `kastalia auth login`");
            continue;
        };
        let mut status = replica.status();
        tokio::spawn(async move {
            let mut last = None;
            while status.changed().await.is_ok() {
                let now = status.borrow_and_update().clone();
                // Pending Edits Come and Go With Every Change; Only the Connection Is News.
                if last.replace(std::mem::discriminant(&now)) == Some(std::mem::discriminant(&now)) {
                    continue;
                }
                match now {
                    Status::Connecting => {}
                    Status::Online { .. } => tracing::info!(server, "syncing"),
                    Status::Waiting { reason, .. } | Status::Refused { reason } => tracing::warn!(server, reason, "not syncing"),
                    Status::SignIn => tracing::warn!(server, "not syncing: log in again, in the app or with `kastalia auth login`"),
                }
            }
        });
    }
    Ok(replicas.into_iter().flatten().collect())
}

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
