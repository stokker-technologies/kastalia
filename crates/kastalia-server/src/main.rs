/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// `kastalia-server`: runs the server, or manages its accounts from the same data folder.

/* === Imports === */

// Standard Library Imports
use std::io::{Read as _, Write as _};
use std::process::ExitCode;
use std::time::Duration;

// Third Party Imports
use clap::{Args, Parser, Subcommand};

// Local Imports
use kastalia_crypto::backup::BackupSecret;
use kastalia_server::{Config, Server, backup};
use kastalia_storage::control::{self, CodeKind, Control};

/* === Constants === */

const SETTINGS: &str = "Settings come from the environment, or from config.toml in the data folder:
  KASTALIA_DATA               The data folder [default: ./data]
  KASTALIA_ADDRESS            Where to listen [default: 0.0.0.0:$PORT, or 0.0.0.0:8080]
  KASTALIA_SERVER_LABEL       The name devices show
  KASTALIA_SERVER_DESCRIPTION What devices show under it
  KASTALIA_SERVER_IDENTIFIER  A stable name of your own for the server
  KASTALIA_SERVER_TAGS        Words of your own, separated by commas, that signed-in devices show
  KASTALIA_SERVER_ATTRIBUTES  Values of your own, such as location=basement,rack=2
  KASTALIA_SERVER_URL         The address people reach the server at
  KASTALIA_OWNER_CODE         A one-time code of your own that creates the owner, or a new owner when
                              the first one lost every device and their Recovery Phrase
  KASTALIA_ADMINS             Account ids that operate the server, separated by commas
  KASTALIA_ACCOUNTS           Who gets an account: invited, or login for everyone a login service
                              knows [default: invited]
  KASTALIA_PROVIDER_ISSUER    The login service, which speaks OpenID Connect
  KASTALIA_PROVIDER_NAME      The name people know it by
  KASTALIA_PROVIDER_CLIENT_ID The server's client id there; its redirect address is
                              $KASTALIA_SERVER_URL/login/callback
  KASTALIA_PROVIDER_SECRET    The client secret
  KASTALIA_PROVIDER_PLANS_URL Where people choose a plan
  KASTALIA_BACKUP_RECIPIENTS  Public backup keys, or files with one, separated by commas; turns
                              backups on
  KASTALIA_BACKUP_TARGET      A folder or s3://bucket/prefix [default: $KASTALIA_DATA/backups]
  KASTALIA_BACKUP_INTERVAL    [default: 24h]
  KASTALIA_BACKUP_KEEP        Daily, weekly and monthly backups to keep [default: 7,4,12]
  KASTALIA_BACKUP_SECRET      Opens backups to restore them; with it set and an empty data folder,
                              serve restores the newest backup first

Limits for people without a plan, and plans, are set in config.toml only. docs/server.md explains
each setting.";

/* === Structs === */

/// Hosts Kastalia graphs for accounts, and manages those accounts and their backups.
#[derive(Debug, Parser)]
#[command(name = "kastalia-server", bin_name = "kastalia-server", version, after_help = SETTINGS)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

/* === Enums === */

/// The names from before `account` and `backup` had commands of their own still work, unlisted.
#[derive(Debug, PartialEq, Eq, Subcommand)]
enum Command {
    /// Run the server; the default
    Serve,

    /// Exit with 0 when the server on this machine is healthy
    Health,

    /// List and invite accounts
    #[command(subcommand)]
    Account(Account),

    /// Take, list and restore backups
    Backup {
        #[command(subcommand)]
        command: Option<Backup>,
    },

    #[command(hide = true)]
    Accounts,

    #[command(hide = true)]
    Invite(Invite),

    #[command(hide = true)]
    BackupKey,

    #[command(hide = true)]
    Backups,

    #[command(hide = true)]
    Restore(Restore),
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
enum Account {
    /// List the accounts: id and role, as the server cannot read their names
    List,

    /// Print a one-time code that creates an account; it works for 7 days
    Invite(Invite),
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
enum Backup {
    /// Take a backup now; the default
    Create,

    /// List the backups in the target, newest first
    List,

    /// Restore a backup into an empty data folder; needs KASTALIA_BACKUP_SECRET
    Restore(Restore),

    /// Print a new backup secret, to keep offline, and its public key
    Key,
}

#[derive(Args, Debug, PartialEq, Eq)]
struct Invite {
    /// Let the account operate the server
    #[arg(long)]
    operator: bool,
}

#[derive(Args, Debug, PartialEq, Eq)]
struct Restore {
    /// The backup's name, as `backup list` shows it; the newest when left out
    archive: Option<String>,
}

/* === Private Functions === */

fn main() -> ExitCode {
    let command = Cli::parse().command.unwrap_or(Command::Serve);
    tracing_subscriber::fmt().with_writer(std::io::stderr).with_target(false).init();
    match run(command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("kastalia-server: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<(), String> {
    let config = Config::from_env()?;
    match command {
        Command::Serve => serve(config),
        Command::Health => health(&config),
        Command::Account(Account::List) | Command::Accounts => {
            for account in control(&config)?.accounts().map_err(|error| error.to_string())? {
                let role = match account {
                    control::Account { machine: true, .. } => "machine",
                    control::Account { operator: true, .. } => "operator",
                    _ => "member",
                };
                let state = if account.delete_at.is_some() { " (being deleted)" } else { "" };
                println!("{}  {role}{state}", account.id);
            }
            Ok(())
        }
        Command::Account(Account::Invite(invite)) | Command::Invite(invite) => {
            print_code(&config, CodeKind::Invite, invite.operator, Duration::from_secs(7 * 24 * 60 * 60))
        }
        Command::Backup { command: None | Some(Backup::Create) } => {
            let settings = backup_settings(&config)?;
            let report = backup::run(settings, &config.data, &config.library).map_err(|error| error.to_string())?;
            println!("{} ({} graphs, {} new files)", report.archive, report.graphs, report.blobs_uploaded);
            Ok(())
        }
        Command::Backup { command: Some(Backup::List) } | Command::Backups => {
            for archive in backup::list(&backup_settings(&config)?.target).map_err(|error| error.to_string())? {
                println!("{}", archive.name);
            }
            Ok(())
        }
        Command::Backup {
            command: Some(Backup::Restore(Restore { archive })),
        }
        | Command::Restore(Restore { archive }) => restore(&config, archive.as_deref()).map(drop),
        Command::Backup { command: Some(Backup::Key) } | Command::BackupKey => {
            let secret = BackupSecret::generate().map_err(|error| error.to_string())?;
            println!("Secret (keep offline; restores need it):\n{}\n", secret.encode());
            println!("Recipient (set as KASTALIA_BACKUP_RECIPIENTS):\n{}", secret.recipient().encode());
            Ok(())
        }
    }
}

fn serve(config: Config) -> Result<(), String> {
    if std::env::var_os("KASTALIA_BACKUP_SECRET").is_some() && !config.data.join("control.db").exists() && config.backup.is_some() {
        let archive = restore(&config, None)?;
        tracing::info!(archive = %archive, "restored the newest backup into an empty data folder");
    }
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|error| error.to_string())?;
    runtime.block_on(async move {
        let server = tokio::task::spawn_blocking(move || Server::open(config))
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        if let Some(code) = server.setup_code().map_err(|error| error.to_string())? {
            let fixed = server.config().owner_code.is_some();
            tracing::info!("no owner yet; add this server in Kastalia with its setup code to become the owner");
            if !fixed {
                // Printed Plainly, So It Is Easy to Copy From `docker logs`.
                eprintln!("\n    Setup code: {code}\n    (works for 24 hours; a restart prints a new one)\n");
            }
        } else if server.offer_takeover().map_err(|error| error.to_string())? {
            tracing::warn!("the configured owner code makes a new owner, once; remove it once you used it");
        }
        server.start_backups().map_err(|error| error.to_string())?;
        if server.config().backup.is_none() {
            tracing::warn!("backups are off; set KASTALIA_BACKUP_RECIPIENTS to turn them on");
        }
        server.serve(shutdown()).await.map_err(|error| error.to_string())
    })
}

/// Resolves on Ctrl+C or, on Unix, SIGTERM, which `docker stop` sends.
async fn shutdown() {
    let interrupt = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = interrupt => {}
        () = terminate => {}
    }
    tracing::info!("shutting down");
}

fn backup_settings(config: &Config) -> Result<&backup::Settings, String> {
    config.backup.as_ref().ok_or_else(|| "backups are off; set KASTALIA_BACKUP_RECIPIENTS".to_owned())
}

/// Restores into the configured data folder with the secret in `KASTALIA_BACKUP_SECRET`.
fn restore(config: &Config, archive: Option<&str>) -> Result<String, String> {
    let text = std::env::var("KASTALIA_BACKUP_SECRET").map_err(|_| "restoring needs KASTALIA_BACKUP_SECRET".to_owned())?;
    let secret = BackupSecret::decode(&text).map_err(|error| error.to_string())?;
    let settings = backup_settings(config)?;
    let restored = backup::restore(&settings.target, &secret, archive, &config.data, &config.library).map_err(|error| error.to_string())?;
    println!("restored {}", restored.name);
    Ok(restored.name)
}

fn control(config: &Config) -> Result<Control, String> {
    let path = config.data.join("control.db");
    if !path.exists() {
        return Err(format!("no server data in {}; start the server once first", config.data.display()));
    }
    let mut control = Control::open(path).map_err(|error| error.to_string())?;
    control.set_admins(&config.admins).map_err(|error| error.to_string())?;
    Ok(control)
}

fn print_code(config: &Config, kind: CodeKind, operator: bool, life: Duration) -> Result<(), String> {
    let code = kastalia_server::secret::code(2);
    let expires_at = kastalia_server::now() + i64::try_from(life.as_millis()).unwrap_or(i64::MAX);
    control(config)?.add_code(&kastalia_server::secret::hash_code(&code), kind, operator, expires_at).map_err(|error| error.to_string())?;
    println!("{code}");
    Ok(())
}

/// Asks the local server's health endpoint, with no HTTP client: the image has no shell or curl.
fn health(config: &Config) -> Result<(), String> {
    let mut address = config.address;
    if address.ip().is_unspecified() {
        address.set_ip([127, 0, 0, 1].into());
    }
    let mut stream =
        std::net::TcpStream::connect_timeout(&address, Duration::from_secs(3)).map_err(|error| format!("{address}: {error}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(3))).map_err(|error| error.to_string())?;
    stream.write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").map_err(|error| error.to_string())?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).map_err(|error| error.to_string())?;
    match answer.starts_with("HTTP/1.0 200") || answer.starts_with("HTTP/1.1 200") {
        true => Ok(()),
        false => Err(format!("unhealthy: {}", answer.lines().next().unwrap_or("no answer"))),
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn parse(line: &str) -> Option<Command> {
        Cli::try_parse_from(std::iter::once("kastalia-server").chain(line.split_whitespace())).unwrap().command
    }

    #[test]
    fn the_command_line_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn earlier_names_still_run() {
        assert_eq!(parse(""), None);
        assert_eq!(parse("serve"), Some(Command::Serve));
        assert_eq!(parse("accounts"), Some(Command::Accounts));
        assert_eq!(parse("invite --operator"), Some(Command::Invite(Invite { operator: true })));
        assert_eq!(parse("backup"), Some(Command::Backup { command: None }));
        assert_eq!(parse("restore b1"), Some(Command::Restore(Restore { archive: Some("b1".into()) })));
        assert_eq!(parse("account invite"), Some(Command::Account(Account::Invite(Invite { operator: false }))));
    }
}
