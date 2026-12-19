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

// Local Imports
use kastalia_server::{Config, Server};
use kastalia_storage::control::{CodeKind, Control};

/* === Constants === */

const USAGE: &str = "usage: kastalia-server [serve]
       kastalia-server invite [--name <name>] [--operator]
       kastalia-server pair <account id>
       kastalia-server accounts
       kastalia-server health

serve     Runs the server (the default).
invite    Prints a one-time code that creates an account; works for 7 days.
pair      Prints a one-time code that signs a device in to an account; works for 10 minutes.
accounts  Lists the accounts.
health    Exits 0 when the server on KASTALIA_ADDRESS answers its health check.

Settings come from the environment: KASTALIA_DATA (default ./data), KASTALIA_ADDRESS (default
0.0.0.0:$PORT or 0.0.0.0:8080), KASTALIA_SERVER_NAME, KASTALIA_OWNER_CODE (a one-time code of
your own that creates the owner, or signs back in as the owner and signs out their other devices)
and KASTALIA_ADMINS (account ids that operate the server, separated by commas). config.toml in the
data folder holds the same settings as address, server_name, owner_code and admins.";

/* === Private Functions === */

fn main() -> ExitCode {
    tracing_subscriber::fmt().with_writer(std::io::stderr).with_target(false).init();
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match run(&arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("kastalia-server: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(arguments: &[String]) -> Result<(), String> {
    let config = Config::from_env()?;
    match arguments.first().map(String::as_str) {
        None | Some("serve") => serve(config),
        Some("invite") => {
            let name = flag(arguments, "--name").unwrap_or_default();
            let operator = arguments.iter().any(|argument| argument == "--operator");
            print_code(&config, CodeKind::Invite, None, &name, operator, Duration::from_secs(7 * 24 * 60 * 60))
        }
        Some("pair") => {
            let account = arguments.get(1).ok_or("pair needs an account id; see `kastalia-server accounts`")?;
            let control = control(&config)?;
            let found = control.account(account).map_err(|error| error.to_string())?;
            found.filter(|account| !account.disabled).ok_or_else(|| format!("no enabled account {account}"))?;
            print_code(&config, CodeKind::Pairing, Some(account), "", false, Duration::from_secs(10 * 60))
        }
        Some("accounts") => {
            for account in control(&config)?.accounts().map_err(|error| error.to_string())? {
                let role = if account.operator { "operator" } else { "member" };
                let state = if account.disabled { " (disabled)" } else { "" };
                println!("{}  {}  {role}{state}", account.id, account.name);
            }
            Ok(())
        }
        Some("health") => health(&config),
        Some("-h" | "--help" | "help") => {
            println!("{USAGE}");
            Ok(())
        }
        Some(other) => Err(format!("unknown command {other:?}\n\n{USAGE}")),
    }
}

fn serve(config: Config) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|error| error.to_string())?;
    runtime.block_on(async move {
        let server = tokio::task::spawn_blocking(move || Server::open(config))
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        if let Some(code) = server.setup_code().map_err(|error| error.to_string())? {
            let fixed = server.config().owner_code.is_some();
            tracing::info!("no operator yet; sign in from Kastalia with this setup code to become the owner");
            if !fixed {
                // Printed Plainly, So It Is Easy to Copy From `docker logs`.
                eprintln!("\n    Setup code: {code}\n    (works for 24 hours; a restart prints a new one)\n");
            }
        } else if server.offer_recovery().map_err(|error| error.to_string())? {
            tracing::warn!("the configured owner code signs in as the owner, once, and signs out their other devices");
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

fn control(config: &Config) -> Result<Control, String> {
    let path = config.data.join("control.db");
    if !path.exists() {
        return Err(format!("no server data in {}; start the server once first", config.data.display()));
    }
    let mut control = Control::open(path).map_err(|error| error.to_string())?;
    control.set_admins(&config.admins).map_err(|error| error.to_string())?;
    Ok(control)
}

fn print_code(config: &Config, kind: CodeKind, account: Option<&str>, name: &str, operator: bool, life: Duration) -> Result<(), String> {
    let code = kastalia_server::secret::code(2);
    let expires_at = kastalia_server::now() + i64::try_from(life.as_millis()).unwrap_or(i64::MAX);
    control(config)?
        .add_code(&kastalia_server::secret::hash_code(&code), kind, account, name, operator, expires_at)
        .map_err(|error| error.to_string())?;
    println!("{code}");
    Ok(())
}

fn flag(arguments: &[String], name: &str) -> Option<String> {
    arguments.iter().position(|argument| argument == name).and_then(|index| arguments.get(index + 1)).cloned()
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
