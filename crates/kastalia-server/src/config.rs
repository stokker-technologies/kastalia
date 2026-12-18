/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! The server's settings, from `KASTALIA_*` environment variables.

/* === Imports === */

// Standard Library Imports
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

/* === Constants === */

const DEFAULT_PORT: u16 = 8080;

/* === Structs === */

/// What a server needs to start.
#[derive(Clone, Debug)]
pub struct Config {
    /// The folder that holds the account database and deleted graphs.
    pub data: PathBuf,

    /// The graph library: a folder per graph, with its `graph.db` and `files`. `data/graphs` for a
    /// server of its own; the app's library when the app runs it.
    pub library: PathBuf,

    /// Where to listen for gRPC, gRPC-Web and health checks.
    pub address: SocketAddr,

    /// The name devices show for this server, such as "Dana's Kastalia".
    pub name: String,

    /// A fixed setup code for the first operator, instead of one printed at start.
    pub owner_code: Option<String>,

    /// How long a device may go unused before its token stops working.
    pub device_idle: Duration,

    /// Whether the server opens its recorded graphs itself. The app attaches the graphs it has
    /// open instead, so it never opens one twice.
    pub open_graphs: bool,
}

/* === Implementations === */

impl Config {
    /// Settings from the environment: `KASTALIA_DATA` (default `./data`), `KASTALIA_ADDRESS`
    /// (default `0.0.0.0:$PORT`, or port 8080), `KASTALIA_SERVER_NAME` and `KASTALIA_OWNER_CODE`.
    pub fn from_env() -> Result<Self, String> {
        let get = |key: &str| std::env::var(key).ok().map(|value| value.trim().to_owned()).filter(|value| !value.is_empty());
        let address = match get("KASTALIA_ADDRESS") {
            Some(address) => address.parse().map_err(|error| format!("KASTALIA_ADDRESS {address:?}: {error}"))?,
            None => {
                let port = match get("PORT") {
                    Some(port) => port.parse().map_err(|error| format!("PORT {port:?}: {error}"))?,
                    None => DEFAULT_PORT,
                };
                SocketAddr::from(([0, 0, 0, 0], port))
            }
        };
        let data = get("KASTALIA_DATA").map_or_else(|| PathBuf::from("data"), PathBuf::from);
        Ok(Self {
            library: data.join("graphs"),
            data,
            address,
            name: get("KASTALIA_SERVER_NAME").unwrap_or_else(|| "Kastalia Server".to_owned()),
            owner_code: get("KASTALIA_OWNER_CODE"),
            device_idle: Duration::from_secs(90 * 24 * 60 * 60),
            open_graphs: true,
        })
    }

    /// Settings for a server that keeps nothing on disk and serves only the graphs attached to it,
    /// such as `kastalia-serve`'s.
    pub fn memory(name: &str) -> Self {
        Self {
            data: PathBuf::new(),
            library: PathBuf::new(),
            address: SocketAddr::from(([127, 0, 0, 1], 0)),
            name: name.to_owned(),
            owner_code: None,
            device_idle: Duration::from_secs(90 * 24 * 60 * 60),
            open_graphs: false,
        }
    }

    /// Whether the server keeps nothing on disk.
    pub fn in_memory(&self) -> bool {
        self.data.as_os_str().is_empty()
    }

    /// Settings for a server in `data` on a free loopback port, for tests.
    pub fn local(data: impl Into<PathBuf>) -> Self {
        let data = data.into();
        Self {
            library: data.join("graphs"),
            data,
            address: SocketAddr::from(([127, 0, 0, 1], 0)),
            name: "Test Server".to_owned(),
            owner_code: None,
            device_idle: Duration::from_secs(90 * 24 * 60 * 60),
            open_graphs: true,
        }
    }
}
