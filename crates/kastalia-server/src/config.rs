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
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

// Third Party Imports
use serde::Deserialize;

// Local Imports
use crate::backup::{self, Keep, Target};
use crate::login::Provider;
use crate::plans::{Free, Limits, Plan, Plans, parse_age, parse_size};
use crate::secret;
use kastalia_crypto::backup::BackupRecipient;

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

    /// A short readable name, such as "dana-notes", and what the server is for; empty when unset.
    pub identifier: String,
    pub description: String,

    /// Words and values of the operator's own, which signed-in devices show and scripts read.
    pub tags: Vec<String>,
    pub attributes: BTreeMap<String, String>,

    /// The login service people log in with, on a server where anyone who can log in gets an
    /// account. `None` on one that takes setup codes and invites.
    pub provider: Option<Provider>,

    /// How much each account may keep.
    pub plans: Plans,

    /// The server's public address, such as `https://notes.example.com`. Signing in with a Recovery
    /// Phrase names the address the device connected to; without this setting, the server compares
    /// it with the `Host` of the request.
    pub url: Option<String>,

    /// A one-time code that creates the first operator, instead of one printed at start, or
    /// a new owner of a server that has one.
    pub owner_code: Option<String>,

    /// The ids of accounts that operate the server for as long as they are listed.
    pub admins: Vec<String>,

    /// How long a device may go unused before its token stops working.
    pub device_idle: Duration,

    /// Whether the server opens its recorded graphs itself. The app attaches the graphs it has
    /// open instead, so it never opens one twice.
    pub open_graphs: bool,

    /// Built-in backups, on once at least one recipient is set.
    pub backup: Option<backup::Settings>,
}

/// What `config.toml` may hold.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct File {
    address: Option<String>,
    server_name: Option<String>,
    server: ServerFile,
    owner_code: Option<String>,
    admins: Vec<String>,
    accounts: Option<String>,
    provider: ProviderFile,
    free: FreeFile,
    plans: BTreeMap<String, PlanFile>,
    backup: BackupFile,
}

/// The `[server]` table of `config.toml`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ServerFile {
    identifier: Option<String>,
    label: Option<String>,
    description: Option<String>,
    tags: Vec<String>,
    attributes: BTreeMap<String, String>,
    url: Option<String>,
}

/// The `[provider]` table of `config.toml`. Its secret comes from the environment only.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ProviderFile {
    name: Option<String>,
    issuer: Option<String>,
    client_id: Option<String>,
    plans_url: Option<String>,
    scopes: Vec<String>,
}

/// The `[free]` table of `config.toml`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct FreeFile {
    graphs: Option<u32>,
    storage: Option<String>,
    people: Option<u32>,
    total: Option<String>,
    unused: Option<String>,
}

/// A `[plans.<name>]` table of `config.toml`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct PlanFile {
    label: Option<String>,
    graphs: Option<u32>,
    storage: Option<String>,
    people: Option<u32>,
}

/// The `[backup]` table of `config.toml`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct BackupFile {
    target: Option<String>,
    interval: Option<String>,
    keep: Option<String>,
    recipients: Vec<String>,
}

/* === Implementations === */

impl Config {
    /// Settings from `KASTALIA_DATA` (default `./data`), the `config.toml` in it and the
    /// environment: `KASTALIA_ADDRESS` (default `0.0.0.0:$PORT`, or port 8080),
    /// `KASTALIA_SERVER_LABEL` (or its earlier name `KASTALIA_SERVER_NAME`),
    /// `KASTALIA_SERVER_IDENTIFIER`, `KASTALIA_SERVER_DESCRIPTION`, `KASTALIA_SERVER_TAGS`,
    /// `KASTALIA_SERVER_ATTRIBUTES`, `KASTALIA_SERVER_URL`, `KASTALIA_OWNER_CODE`, `KASTALIA_ADMINS`,
    /// `KASTALIA_ACCOUNTS`, the login service's `KASTALIA_PROVIDER_*` and the backup settings
    /// `KASTALIA_BACKUP_RECIPIENTS`, `KASTALIA_BACKUP_TARGET`, `KASTALIA_BACKUP_INTERVAL` and
    /// `KASTALIA_BACKUP_KEEP`.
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
        let backup = backup_settings(&get, file.backup, &data)?;
        let url = get("KASTALIA_SERVER_URL").or(file.server.url);
        let provider = match get("KASTALIA_ACCOUNTS").or(file.accounts).as_deref() {
            None | Some("invited") => None,
            Some("login") if url.is_none() => {
                return Err("a login needs KASTALIA_SERVER_URL, the address people reach the server at".to_owned());
            }
            Some("login") => Some(provider(&get, file.provider)?),
            Some(other) => return Err(format!("accounts is \"invited\" or \"login\", not {other:?}")),
        };
        let tags = match get("KASTALIA_SERVER_TAGS") {
            Some(tags) => tags.split(',').map(|tag| tag.trim().to_owned()).filter(|tag| !tag.is_empty()).collect(),
            None => file.server.tags,
        };
        let attributes = match get("KASTALIA_SERVER_ATTRIBUTES") {
            Some(text) => attributes(&text)?,
            None => file.server.attributes,
        };
        Ok(Self {
            library: data.join("graphs"),
            data,
            address,
            name: get("KASTALIA_SERVER_LABEL")
                .or_else(|| get("KASTALIA_SERVER_NAME"))
                .or(file.server.label)
                .or(file.server_name)
                .unwrap_or_else(|| "Kastalia Server".to_owned()),
            identifier: get("KASTALIA_SERVER_IDENTIFIER").or(file.server.identifier).unwrap_or_default(),
            description: get("KASTALIA_SERVER_DESCRIPTION").or(file.server.description).unwrap_or_default(),
            tags,
            attributes,
            provider,
            plans: plans(file.free, file.plans)?,
            url,
            owner_code,
            admins,
            device_idle: Duration::from_secs(90 * 24 * 60 * 60),
            open_graphs: true,
            backup,
        })
    }

    /// Settings for a server that keeps nothing on disk and serves only the graphs attached to it,
    /// such as `kastalia serve`'s.
    pub fn memory(name: &str) -> Self {
        Self {
            data: PathBuf::new(),
            library: PathBuf::new(),
            address: SocketAddr::from(([127, 0, 0, 1], 0)),
            name: name.to_owned(),
            identifier: String::new(),
            description: String::new(),
            tags: Vec::new(),
            attributes: BTreeMap::new(),
            provider: None,
            plans: Plans::default(),
            url: None,
            owner_code: None,
            admins: Vec::new(),
            device_idle: Duration::from_secs(90 * 24 * 60 * 60),
            open_graphs: false,
            backup: None,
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
            identifier: String::new(),
            description: String::new(),
            tags: Vec::new(),
            attributes: BTreeMap::new(),
            provider: None,
            plans: Plans::default(),
            url: None,
            owner_code: None,
            admins: Vec::new(),
            device_idle: Duration::from_secs(90 * 24 * 60 * 60),
            open_graphs: true,
            backup: None,
        }
    }
}

/* === Private Functions === */

/// The login service, from `KASTALIA_PROVIDER_NAME`, `_ISSUER`, `_CLIENT_ID`, `_PLANS_URL` and `_SECRET`
/// over the `[provider]` table.
fn provider(get: &impl Fn(&str) -> Option<String>, file: ProviderFile) -> Result<Provider, String> {
    let needs = |what: &str, variable: &str| format!("accounts = \"login\" needs the provider's {what} ({variable})");
    let issuer = get("KASTALIA_PROVIDER_ISSUER").or(file.issuer).ok_or_else(|| needs("issuer", "KASTALIA_PROVIDER_ISSUER"))?;
    let name = get("KASTALIA_PROVIDER_NAME").or(file.name).ok_or_else(|| needs("name", "KASTALIA_PROVIDER_NAME"))?;
    let client_id =
        get("KASTALIA_PROVIDER_CLIENT_ID").or(file.client_id).ok_or_else(|| needs("client id", "KASTALIA_PROVIDER_CLIENT_ID"))?;
    let secret = get("KASTALIA_PROVIDER_SECRET").ok_or_else(|| needs("secret", "KASTALIA_PROVIDER_SECRET"))?;
    Provider {
        name,
        issuer: issuer.trim_end_matches('/').to_owned(),
        client_id,
        secret,
        plans_url: get("KASTALIA_PROVIDER_PLANS_URL").or(file.plans_url),
        scopes: match file.scopes.is_empty() {
            true => vec!["openid".to_owned(), "offline_access".to_owned()],
            false => file.scopes,
        },
    }
    .checked()
}

/// The limits of the `[free]` table and of every `[plans.<name>]` table.
fn plans(free: FreeFile, paid: BTreeMap<String, PlanFile>) -> Result<Plans, String> {
    let size = |text: Option<String>| {
        text.map(|text| parse_size(&text).ok_or_else(|| format!("the size {text:?}: use KiB, MiB, GiB or TiB, such as 250 MiB")))
            .transpose()
    };
    let age =
        |text: String| parse_age(&text).ok_or_else(|| format!("the time {text:?}: use days, weeks, months or years, such as 12 months"));
    Ok(Plans {
        free: Free {
            limits: Limits {
                graphs: free.graphs,
                storage: size(free.storage)?,
                people: free.people,
            },
            total: size(free.total)?,
            unused: free.unused.map(age).transpose()?,
        },
        paid: paid
            .into_iter()
            .map(|(name, plan)| {
                let limits = Limits {
                    graphs: plan.graphs,
                    storage: size(plan.storage)?,
                    people: plan.people,
                };
                Ok((
                    name.clone(),
                    Plan {
                        label: plan.label.unwrap_or(name),
                        limits,
                    },
                ))
            })
            .collect::<Result<_, String>>()?,
    })
}

/// `key=value` pairs, separated by commas.
fn attributes(text: &str) -> Result<BTreeMap<String, String>, String> {
    let pairs = text.split(',').map(str::trim).filter(|pair| !pair.is_empty());
    pairs
        .map(|pair| {
            let (key, value) = pair.split_once('=').ok_or_else(|| format!("the server attribute {pair:?}: write it as key=value"))?;
            Ok((key.trim().to_owned(), value.trim().to_owned()))
        })
        .collect()
}

/// Backups from the environment over the `[backup]` table. Off without recipients; a target or
/// schedule without recipients is a mistake that stops the start.
fn backup_settings(
    get: &impl Fn(&str) -> Option<String>, file: BackupFile, data: &std::path::Path,
) -> Result<Option<backup::Settings>, String> {
    let recipients: Vec<String> = match get("KASTALIA_BACKUP_RECIPIENTS") {
        Some(list) => list.split(',').map(|item| item.trim().to_owned()).filter(|item| !item.is_empty()).collect(),
        None => file.recipients,
    };
    let target = get("KASTALIA_BACKUP_TARGET").or(file.target);
    let interval = get("KASTALIA_BACKUP_INTERVAL").or(file.interval);
    let keep = get("KASTALIA_BACKUP_KEEP").or(file.keep);
    if recipients.is_empty() {
        if target.is_some() || interval.is_some() || keep.is_some() {
            return Err("backups need KASTALIA_BACKUP_RECIPIENTS; make a key with `kastalia-server backup key`".to_owned());
        }
        return Ok(None);
    }
    let recipients = recipients
        .iter()
        .map(|item| {
            // A Post-Quantum Key Is About 2,000 Characters, so It May Come From a File.
            let text = match std::fs::read_to_string(item) {
                Ok(text) => text,
                Err(_) => item.clone(),
            };
            BackupRecipient::decode(&text)
                .map_err(|_| format!("the backup recipient {item:?} is neither a kastalia-backup-public- key nor a file with one"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let target = match target {
        Some(text) => Target::parse(&text).map_err(|error| format!("the backup target {text:?}: {error}"))?,
        None => Target::Folder(data.join("backups")),
    };
    let interval = match interval {
        Some(text) => {
            parse_interval(&text).ok_or_else(|| format!("the backup interval {text:?}: use minutes, hours or days, such as 6h"))?
        }
        None => Duration::from_secs(24 * 60 * 60),
    };
    let keep = match keep {
        Some(text) => Keep::parse(&text).map_err(|error| format!("the backup retention {text:?}: {error}"))?,
        None => Keep::default(),
    };
    Ok(Some(backup::Settings { target, interval, keep, recipients }))
}

/// `30m`, `6h`, `1d`, or a number of hours; at least ten minutes.
fn parse_interval(text: &str) -> Option<Duration> {
    let text = text.trim();
    let (number, unit) = match text.char_indices().last()? {
        (index, 'm') => (&text[..index], 60),
        (index, 'h') => (&text[..index], 60 * 60),
        (index, 'd') => (&text[..index], 24 * 60 * 60),
        _ => (text, 60 * 60),
    };
    let seconds = number.trim().parse::<u64>().ok()?.checked_mul(unit)?;
    (seconds >= 600).then(|| Duration::from_secs(seconds))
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

        let text = "server_name = \"Old\"\n[server]\nlabel = \"Notes\"\nidentifier = \"dana-notes\"\nurl = \"https://notes.example.com\"\n";
        std::fs::write(data.path().join(FILE), text).unwrap();
        let table = resolve(data.path(), &[("KASTALIA_SERVER_DESCRIPTION", "Our notes")]).unwrap();
        assert_eq!((table.name.as_str(), table.identifier.as_str(), table.description.as_str()), ("Notes", "dana-notes", "Our notes"));
        assert_eq!(table.url.as_deref(), Some("https://notes.example.com"));
    }

    #[test]
    fn a_login_needs_a_provider_and_plans_are_read_from_the_file() {
        let data = tempfile::tempdir().unwrap();
        let text = "accounts = \"login\"\n[server]\nurl = \"https://cloud.example\"\ntags = [\"family\"]\n\
                    [provider]\nname = \"Example\"\nissuer = \"https://login.example/\"\nclient_id = \"kastalia\"\n\
                    [free]\ngraphs = 1\nstorage = \"250 MiB\"\nunused = \"12 months\"\n[plans.personal]\ngraphs = 20\n";
        std::fs::write(data.path().join(FILE), text).unwrap();
        let error = resolve(data.path(), &[]).unwrap_err();
        assert!(error.contains("KASTALIA_PROVIDER_SECRET"), "{error}");
        let secret = ("KASTALIA_PROVIDER_SECRET", "hush");
        let config = resolve(data.path(), &[secret, ("KASTALIA_SERVER_ATTRIBUTES", "location=basement, rack=2")]).unwrap();
        let provider = config.provider.unwrap();
        assert_eq!((provider.issuer.as_str(), provider.scopes.len()), ("https://login.example", 2));
        assert!(!format!("{provider:?}").contains("hush"), "the secret stays out of logs");
        assert_eq!((config.tags, config.attributes["rack"].as_str()), (vec!["family".to_owned()], "2"));
        assert_eq!(config.plans.free.limits.storage, Some(250 << 20));
        assert_eq!((config.plans.paid["personal"].label.as_str(), config.plans.paid["personal"].limits.graphs), ("personal", Some(20)));
        let error = resolve(data.path(), &[secret, ("KASTALIA_PROVIDER_ISSUER", "http://login.example")]).unwrap_err();
        assert!(error.contains("https"), "{error}");
        assert!(resolve(data.path(), &[secret, ("KASTALIA_ACCOUNTS", "anyone")]).is_err());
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

    #[test]
    fn backups_turn_on_with_a_recipient_and_refuse_half_settings() {
        let data = tempfile::tempdir().unwrap();
        assert!(resolve(data.path(), &[]).unwrap().backup.is_none());
        let error = resolve(data.path(), &[("KASTALIA_BACKUP_TARGET", "s3://bucket")]).unwrap_err();
        assert!(error.contains("KASTALIA_BACKUP_RECIPIENTS"), "{error}");
        let recipient = kastalia_crypto::backup::BackupSecret::generate().unwrap().recipient().encode();
        let on = resolve(data.path(), &[("KASTALIA_BACKUP_RECIPIENTS", &recipient)]).unwrap().backup.unwrap();
        assert_eq!((on.target, on.interval), (Target::Folder(data.path().join("backups")), Duration::from_secs(86_400)));
        let variables =
            [("KASTALIA_BACKUP_RECIPIENTS", recipient.as_str()), ("KASTALIA_BACKUP_INTERVAL", "6h"), ("KASTALIA_BACKUP_KEEP", "1,2,3")];
        let set = resolve(data.path(), &variables).unwrap().backup.unwrap();
        assert_eq!((set.interval, set.keep), (Duration::from_secs(6 * 3600), Keep { daily: 1, weekly: 2, monthly: 3 }));
        assert!(resolve(data.path(), &[("KASTALIA_BACKUP_RECIPIENTS", "age1xyz")]).is_err());
        assert!(resolve(data.path(), &[("KASTALIA_BACKUP_RECIPIENTS", recipient.as_str()), ("KASTALIA_BACKUP_INTERVAL", "1m")]).is_err());
        let text = format!("[backup]\nrecipients = [\"{recipient}\"]\ntarget = \"s3://b/p\"\n");
        std::fs::write(data.path().join(FILE), text).unwrap();
        let file = resolve(data.path(), &[]).unwrap().backup.unwrap();
        assert_eq!(file.target, Target::S3 { bucket: "b".into(), prefix: "p".into() });
    }
}
