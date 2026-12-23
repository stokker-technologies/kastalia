/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// `kastalia auth`: signs this device in to servers, says where it is signed in, and signs it out. The
// commands and flags are those of `gh auth` and `glab auth`. A sign-in is the app's own, so either
// one sees what the other did. Logging in shows a code to type on a device that is signed in, as for
// any other new device; the Recovery Phrase signs in without one, and a setup code or an invite makes
// an account.

/* === Imports === */

// Standard Library Imports
use std::io::{BufRead as _, IsTerminal as _, Write as _};

// Third Party Imports
use clap::{Args, Subcommand};
use kastalia_crypto::phrase::RecoveryPhrase;

// Local Imports
use crate::servers::{Servers, Session};
use kastalia_engine::sync::account::{self, SignedIn};
use kastalia_engine::sync::{ServerAddress, reason, server_url};
use kastalia_registry::{Keychain, Saved, Server, policy};

/* === Constants === */

/// What `--help` says; the one-line summary is the command's own.
pub const ABOUT: &str = "Log in to servers, without the app

A login is shared with the app: a machine where the app is logged in needs none of this, and `kastalia
export` and `kastalia serve` use either one.";

const LOGIN: &str = "Log this device in to a server

Shows a one-time code. Type it in the app on a device that is logged in, under Settings > Server > Add a
Device; that device hands over the account's key, encrypted so that only this one can read it.

Without such a device, --phrase logs in with the account's Recovery Phrase. --new makes an account with
a setup code or an invite and prints its Recovery Phrase once: write it down. Both ask for what they
need, or read it from standard input, one answer a line.

The login and the key go to the system keychain. A machine without one, such as most Linux servers,
keeps them in secrets.toml in the settings folder, which only this user account can read. `kastalia auth
status` says where they are.

Logging in again replaces the login this device had there. Restart the app if it is open.";

const LOGOUT: &str = "Log this device out of a server

Also ends the login on the server when it can be reached. Graphs already here stay, and stop
syncing with that server. The app on this machine is logged out too.";

const STATUS: &str = "Show the servers this device is logged in to

Checks each login with its server. Exits with 1 when any of them needs attention.";

/* === Structs === */

#[derive(Args, Debug)]
pub struct Arguments {
    #[command(subcommand)]
    command: Command,
}

#[derive(Args, Debug)]
struct Login {
    /// The server's address, such as sync.example.com; asked for when left out
    #[arg(long, value_name = "HOST")]
    hostname: Option<String>,

    /// What to call this device in the server's device list; the machine's name when left out
    #[arg(long, value_name = "NAME")]
    name: Option<String>,

    /// Make an account with a setup code or an invite
    #[arg(long, conflicts_with = "phrase")]
    new: bool,

    /// Log in with the account's Recovery Phrase
    #[arg(long)]
    phrase: bool,

    /// Save the login and key in plain text, in secrets.toml, instead of the system keychain
    #[arg(long)]
    insecure_storage: bool,
}

/// The logins a command is about.
#[derive(Args, Debug)]
struct Which {
    /// The server, by its address or name
    #[arg(long, value_name = "HOST")]
    hostname: Option<String>,

    /// The account on the server, by its name or id
    #[arg(long, value_name = "ACCOUNT")]
    user: Option<String>,
}

/* === Enums === */

#[derive(Debug, Subcommand)]
enum Command {
    /// Log this device in to a server
    #[command(long_about = LOGIN)]
    Login(Login),

    /// Log this device out of a server
    #[command(long_about = LOGOUT)]
    Logout(Which),

    /// Show the servers this device is logged in to
    #[command(long_about = STATUS)]
    Status(Which),
}

/* === Public Functions === */

pub fn run(arguments: Arguments) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|error| error.to_string())?;
    runtime.block_on(async {
        match arguments.command {
            Command::Login(login) => log_in(login).await,
            Command::Logout(which) => log_out(which).await,
            Command::Status(which) => status(which).await,
        }
    })
}

/* === Private Functions === */

async fn log_in(arguments: Login) -> Result<(), String> {
    let hostname = arguments.hostname.map_or_else(|| ask("Server address", "name the server with --hostname"), Ok)?;
    let url = server_url(&hostname);
    if url.is_empty() {
        return Err("name the server with --hostname".to_owned());
    }
    policy::check_server(&url)?;
    // Said Before Anything Is Handed Over, So It Can Still Be Stopped.
    let plain = arguments.insecure_storage || !Keychain::is_reachable();
    let keychain = if arguments.insecure_storage { Keychain::insecure() } else { Keychain::or_file() };
    if plain {
        let why = if arguments.insecure_storage { "" } else { "This machine has no keychain. " };
        eprintln!(
            "{why}The login and key will be saved in plain text in {}, readable only by this user account.",
            keychain.file().display()
        );
    }

    let address = ServerAddress { url: url.clone(), token: String::new() };
    let info = account::server_info(&address).await.map_err(reason)?;
    let server = if info.label.is_empty() { hostname } else { info.label };
    let device = arguments.name.unwrap_or_else(device_name);
    let signed_in = match (arguments.new, arguments.phrase) {
        (true, _) if info.device => return Err("accounts on someone's device come from a share link; open it in the app".to_owned()),
        (true, _) => make_account(&address, &device).await?,
        (false, true) => with_phrase(&address, &device).await?,
        (false, false) => with_code(&address, &server, &device).await?,
    };
    let known = Servers::with(keychain).sign_in(&url, &server, &signed_in).await?;
    eprintln!("Logged in to {server} as {}.", known.name);
    Ok(())
}

/// Shows codes until one was typed on a device that is logged in.
async fn with_code(address: &ServerAddress, server: &str, device: &str) -> Result<SignedIn, String> {
    eprintln!("On a device logged in to {server}, open Settings > Server > Add a Device in the app and type this one-time code:");
    loop {
        let shown = account::show_code(address).await.map_err(reason)?;
        println!("{}", shown.text());
        if let Some(signed_in) = shown.wait(device).await.map_err(reason)? {
            return Ok(signed_in);
        }
        eprintln!("That code can no longer be used. Type this one instead:");
    }
}

async fn with_phrase(address: &ServerAddress, device: &str) -> Result<SignedIn, String> {
    let words = ask_secret("Recovery Phrase")?;
    let phrase = RecoveryPhrase::parse(&words).map_err(|error| error.to_string())?;
    let proven = account::with_phrase(address, &phrase).await.map_err(reason)?;
    if proven.replaced() {
        return Err(
            "this account's keys were changed without this Recovery Phrase; log in with it in the app, which can take the account back"
                .to_owned(),
        );
    }
    proven.finish(device).await.map_err(reason)
}

/// Makes an account and prints its Recovery Phrase, before the account exists so it is never lost.
async fn make_account(address: &ServerAddress, device: &str) -> Result<SignedIn, String> {
    let code = ask("Setup code or invite", "give the setup code or invite on standard input")?;
    let name = ask("Your name", "give your name on the second line of standard input")?;
    let phrase = RecoveryPhrase::generate().map_err(|error| error.to_string())?;
    eprintln!("Your Recovery Phrase. Write it down: it is the only way back into your account without another device.");
    println!("{}", phrase.words().as_str());
    account::create(address, code.trim(), &phrase, &name, device).await.map_err(reason)
}

async fn log_out(which: Which) -> Result<(), String> {
    let servers = Servers::of_this_device();
    let found = servers.logins(which.hostname.as_deref(), which.user.as_deref())?;
    let server = match found.as_slice() {
        [server] => server,
        [] => return Err(none(&which)),
        several => {
            let choices: Vec<String> = several.iter().map(|server| format!("  {}", called(server))).collect();
            return Err(format!("this device has several logins; choose one with --hostname and --user:\n{}", choices.join("\n")));
        }
    };
    match servers.sign_out(server).await? {
        None => eprintln!("Logged out of {}.", called(server)),
        Some(error) => eprintln!(
            "Logged out of {} on this device only: {error}. The server still lists this device; sign it out in the app on another one.",
            called(server)
        ),
    }
    Ok(())
}

async fn status(which: Which) -> Result<(), String> {
    let servers = Servers::of_this_device();
    let found = servers.logins(which.hostname.as_deref(), which.user.as_deref())?;
    if found.is_empty() {
        return Err(none(&which));
    }
    let mut failing = 0;
    for server in &found {
        println!("{}", called(server));
        match servers.session(server).await {
            Ok(Session { device, saved }) => {
                let place = match saved {
                    Saved::Keychain => "system keychain".to_owned(),
                    Saved::File => Keychain::default().file().display().to_string(),
                    Saved::Session => "this session only".to_owned(),
                };
                println!("  Logged in as this device, {device} ({place})");
            }
            Err(error) => {
                failing += 1;
                println!("  Not working: {error}");
            }
        }
    }
    match failing {
        0 => Ok(()),
        1 => Err("one login needs attention".to_owned()),
        count => Err(format!("{count} logins need attention")),
    }
}

/// Asks for `what` at a terminal; elsewhere it is the next line of standard input, and its absence is
/// the error `missing`.
fn ask(what: &str, missing: &str) -> Result<String, String> {
    if std::io::stdin().is_terminal() {
        eprint!("{what}: ");
        let _ = std::io::stderr().flush();
    }
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).map_err(|error| error.to_string())?;
    match line.trim() {
        "" => Err(missing.to_owned()),
        line => Ok(line.to_owned()),
    }
}

/// Asks like [`ask`], without showing what is typed.
fn ask_secret(what: &str) -> Result<String, String> {
    if !std::io::stdin().is_terminal() {
        return ask(what, "give the Recovery Phrase on standard input");
    }
    rpassword::prompt_password(format!("{what}: ")).map_err(|error| error.to_string())
}

fn none(which: &Which) -> String {
    match (&which.hostname, &which.user) {
        (None, None) => "this device is not logged in to any server; run `kastalia auth login`".to_owned(),
        _ => "this device has no such login; `kastalia auth status` lists them".to_owned(),
    }
}

/// A login for people, such as `sync.example.com (Team Server), account Ana`.
fn called(server: &Server) -> String {
    let address = server.url.split_once("://").map_or(server.url.as_str(), |(_, host)| host);
    let title = if server.title.is_empty() { String::new() } else { format!(" ({})", server.title) };
    let account = if server.name.is_empty() { &server.account } else { &server.name };
    format!("{address}{title}, account {account}")
}

/// The name the server lists this device under.
pub fn device_name() -> String {
    let named = |name: &str| std::env::var(name).ok();
    let name = named("COMPUTERNAME").or_else(|| named("HOSTNAME")).or_else(|| std::fs::read_to_string("/etc/hostname").ok());
    name.map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("Command line on {}", std::env::consts::OS))
}
