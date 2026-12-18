/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// `kastalia-serve`: serves one graph's gRPC service without the desktop app, for scripts, agents and
// tests, on a server that keeps nothing on disk. It writes the endpoint file beside the graph, so
// the SDKs find it by the graph's folder.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

// Third Party Imports

// Local Imports
use kastalia_engine::{Graph, Host};
use kastalia_server::{GraphOptions, serve_graph};

/* === Constants === */

const USAGE: &str =
    "usage: kastalia-serve <graph folder or graph.db> [--create] [--read-only] [--address <ip:port>] [--token <token>] [--no-endpoint-file]

Serves the graph's gRPC service on a loopback port and writes graph.db.endpoint beside the graph
with its address and token. Stop it with Ctrl+C. The graph must not be open in the app: the app
serves its open graph itself.";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn main() -> ExitCode {
    tracing_subscriber::fmt().with_writer(std::io::stderr).init();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("kastalia-serve: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut arguments = std::env::args().skip(1);
    let (mut path, mut create, mut read_only, mut options) = (None::<PathBuf>, false, false, GraphOptions::default());
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--create" => create = true,
            "--read-only" => read_only = true,
            "--no-endpoint-file" => options.endpoint_file = false,
            "--address" => {
                let value = arguments.next().ok_or(USAGE)?;
                options.address = value.parse::<SocketAddr>().map_err(|error| format!("{value}: {error}"))?;
            }
            "--token" => options.token = Some(arguments.next().ok_or(USAGE)?),
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            _ if path.is_none() && !argument.starts_with('-') => path = Some(argument.into()),
            _ => return Err(USAGE.into()),
        }
    }
    let path = path.ok_or(USAGE)?;
    let graph = Graph::options().create(create).read_only(read_only).open(&path).map_err(|error| error.to_string())?;
    let database = graph.path().map(std::path::Path::to_path_buf);
    let (host, thread) = Host::spawn(graph).map_err(|error| error.to_string())?;
    let server = serve_graph(host, database.as_deref(), options).map_err(|error| error.to_string())?;
    // The Address on Standard Output Lets a Parent Process Connect Without Reading the Endpoint File.
    println!("{}", server.url());

    let (stop, stopped) = std::sync::mpsc::channel();
    ctrlc_handler(stop);
    let _ = stopped.recv();
    server.stop();
    let graph = thread.join().map_err(|_| "the graph thread panicked".to_owned())?;
    graph.close().map_err(|error| error.to_string())
}

/// Sends on `stop` at Ctrl+C or when standard input closes, whichever comes first.
fn ctrlc_handler(stop: std::sync::mpsc::Sender<()>) {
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
