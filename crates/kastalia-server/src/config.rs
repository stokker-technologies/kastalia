/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! The server's settings: built-in defaults, then `config.toml` in the data folder, then
//! `KASTALIA_*` environment variables, the later winning.

/* === Imports === */

// Standard Library Imports
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

// Third Party Imports
use serde::Deserialize;

// Local Imports
use crate::secret;

/* === Constants === */

const DEFAULT_PORT: u16 = 8080;

/// The optional settings file in the data folder.
const FILE: &str = "config.toml";

/// The fewest letters and digits an owner code may have: it can be guessed at over the internet.
const OWNER_CODE_MIN: usize = 16;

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

    /// A one-time code that creates the first operator, instead of one printed at start, or signs
    /// back in as the owner of a server that has one.
    pub owner_code: Option<String>,

    /// The ids of accounts that operate the server for as long as they are listed.
    pub admins: Vec<String>,

    /// How long a device may go unused before its token stops working.
    pub device_idle: Duration,

    /// Whether the server opens its recorded graphs itself. The app attaches the graphs it has
    /// open instead, so it never opens one twice.
    pub open_graphs: bool,
}

/// What `config.toml` may hold.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct File {
    address: Option<String>,
    server_name: Option<String>,
    owner_code: Option<String>,
    admins: Vec<String>,
}

/* === Implementations === */

impl Config {
    /// Settings from `KASTALIA_DATA` (default `./data`), the `config.toml` in it and the
    /// environment: `KASTALIA_ADDRESS` (default `0.0.0.0:$PORT`, or port 8080),
    /// `KASTALIA_SERVER_NAME`, `KASTALIA_OWNER_CODE` and `KASTALIA_ADMINS`.
    pub fn from_env() -> Result<Self, String> {
        Self::resolve(|key| std::env::var(key).ok())
    }

    /// [`Config::from_env`], with the environment read through `variable`.
    fn resolve(variable: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let get = |key: &str| variable(key).map(|value| value.trim().to_owned()).filter(|value| !value.is_empty());
        let data = get("KASTALIA_DATA").map_or_else(|| PathBuf::from("data"), PathBuf::from);
        let path = data.join(FILE);
        let file: File = match std::fs::read_to_string(&path) {
            // Only the Reason: the Full Error Quotes the Line, Which May Hold the Code.
            Ok(text) => toml::from_str(&text).map_err(|error| format!("{}: {}", path.display(), error.message()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => File::default(),
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        let address = match get("KASTALIA_ADDRESS").or(file.address) {
            Some(address) => address.parse().map_err(|error| format!("the address {address:?}: {error}"))?,
            None => {
                let port = match get("PORT") {
                    Some(port) => port.parse().map_err(|error| format!("PORT {port:?}: {error}"))?,
                    None => DEFAULT_PORT,
                };
                SocketAddr::from(([0, 0, 0, 0], port))
            }
        };
        let owner_code = get("KASTALIA_OWNER_CODE").or(file.owner_code);
        if owner_code.as_ref().is_some_and(|code| secret::normalize_code(code).len() < OWNER_CODE_MIN) {
            return Err(format!("the owner code needs at least {OWNER_CODE_MIN} letters and digits"));
        }
        let admins = match get("KASTALIA_ADMINS") {
            Some(ids) => ids.split(',').map(|id| id.trim().to_owned()).filter(|id| !id.is_empty()).collect(),
            None => file.admins,
        };
        Ok(Self {
            library: data.join("graphs"),
            data,
            address,
            name: get("KASTALIA_SERVER_NAME").or(file.server_name).unwrap_or_else(|| "Kastalia Server".to_owned()),
            owner_code,
            admins,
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
            admins: Vec::new(),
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
            admins: Vec::new(),
            device_idle: Duration::from_secs(90 * 24 * 60 * 60),
            open_graphs: true,
        }
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(data: &std::path::Path, variables: &[(&str, &str)]) -> Result<Config, String> {
        Config::resolve(|key| match key {
            "KASTALIA_DATA" => Some(data.display().to_string()),
            _ => variables.iter().find(|(name, _)| *name == key).map(|(_, value)| (*value).to_owned()),
        })
    }

    #[test]
    fn the_environment_wins_over_the_file_and_the_file_over_the_defaults() {
        let data = tempfile::tempdir().unwrap();
        assert_eq!(resolve(data.path(), &[]).unwrap().name, "Kastalia Server");
        let text = "server_name = \"Home\"\nowner_code = \"abcd-efgh-jkmn-pqrs\"\nadmins = [\"one\"]\n";
        std::fs::write(data.path().join(FILE), text).unwrap();
        let file = resolve(data.path(), &[("PORT", "9000")]).unwrap();
        assert_eq!((file.name.as_str(), file.admins.as_slice()), ("Home", ["one".to_owned()].as_slice()));
        assert_eq!(file.owner_code.as_deref(), Some("abcd-efgh-jkmn-pqrs"));
        assert_eq!(file.address.port(), 9000);
        let variables = [("KASTALIA_SERVER_NAME", "Env"), ("KASTALIA_ADMINS", "two, three,")];
        let env = resolve(data.path(), &variables).unwrap();
        assert_eq!((env.name.as_str(), env.admins), ("Env", vec!["two".to_owned(), "three".to_owned()]));
    }

    #[test]
    fn a_short_owner_code_or_a_misspelled_key_stops_the_start_without_showing_the_code() {
        let data = tempfile::tempdir().unwrap();
        let error = resolve(data.path(), &[("KASTALIA_OWNER_CODE", "hunter2-----------")]).unwrap_err();
        assert!(error.contains("at least 16") && !error.contains("hunter2"), "{error}");
        std::fs::write(data.path().join(FILE), "owner_cod = \"abcd-efgh-jkmn-pqrs\"\n").unwrap();
        let error = resolve(data.path(), &[]).unwrap_err();
        assert!(error.contains("owner_cod") && !error.contains("abcd"), "{error}");
    }
}
