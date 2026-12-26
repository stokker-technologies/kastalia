/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// `kastalia share` and `kastalia unshare`: who may open a graph on a server, as in the app's Share
// dialog. A person gets a share link, and a machine such as a CI job gets a token. Both are printed
// once and kept nowhere.

/* === Imports === */

// Standard Library Imports
use std::time::{SystemTime, UNIX_EPOCH};

// Third Party Imports
use clap::{Args, ValueEnum};

// Local Imports
use crate::servers::{Distant, Servers};
use crate::token::VARIABLE;
use kastalia_crypto::link::LinkSecret;
use kastalia_engine::sync::sharing::{self, Change, MACHINE_DAYS, MOST_MACHINE_DAYS, NewLink, NewMachine, Person, Pins, Shared};
use kastalia_engine::sync::{Role, ShareLink, pin_at, reason};

/* === Constants === */

/// What `--help` says; the one-line summary is the command's own.
pub const SHARE: &str = "Share a graph with a person or a machine

Prints a share link for one person, who opens it in the app with File > Add Server. With --machine it
prints a token instead, for a script or a CI job that runs without anyone logged in: keep it as a secret
and pass it as KASTALIA_TOKEN. Only the graph's owner can share it.

A token opens this one graph until its time is over or `kastalia unshare` removes it. Anyone who has it
can read the graph, so give a CI job a graph of its own.";

pub const UNSHARE: &str = "Stop sharing a graph with a person or a machine

Takes the name the Share dialog lists. The graph gets a new key, so nothing written from then on
reaches them.";

const LINK_DAYS: u32 = 7;
const DAY: i64 = 24 * 60 * 60 * 1000;

/* === Structs === */

#[derive(Args, Debug)]
pub struct Share {
    /// The graph's name or id on the server
    graph: String,

    /// Make a token for a machine, listed under this name
    #[arg(long, value_name = "NAME")]
    machine: Option<String>,

    /// What they may do
    #[arg(long, value_enum, default_value_t = May::Editor)]
    role: May,

    /// How many days the link or token works [default: 7 for a link, 90 for a token]
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=i64::from(MOST_MACHINE_DAYS)))]
    days: Option<u32>,

    /// Find the graph on this server, by its name or address
    #[arg(long, value_name = "SERVER")]
    server: Option<String>,
}

#[derive(Args, Debug)]
pub struct Unshare {
    /// The graph's name or id on the server
    graph: String,

    /// The person or machine, by the name the graph lists
    name: String,

    /// Find the graph on this server, by its name or address
    #[arg(long, value_name = "SERVER")]
    server: Option<String>,
}

/// A graph this device's account owns on a server.
struct Owned {
    graph: Distant,
    pins: Pins,
    shared: Shared,
}

/* === Enums === */

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum May {
    /// Read the graph
    Viewer,

    /// Read and change the graph
    Editor,
}

/* === Implementations === */

impl From<May> for Role {
    fn from(may: May) -> Self {
        match may {
            May::Viewer => Self::Viewer,
            May::Editor => Self::Editor,
        }
    }
}

impl Owned {
    async fn find(named: &str, on: Option<&str>) -> Result<Self, String> {
        let servers = Servers::of_this_device();
        let found = servers.on_server(named, on).await?;
        let graph = found.ok_or_else(|| format!("no graph named {named} is on a server this device is logged in to; publish it first"))?;
        // What the Copy Here Remembers Keeps the Server From Answering With an Older Member List.
        let mut pins = Pins::new();
        let id = graph.id.to_string();
        if let Some(copy) = servers.copy_of(&graph)?
            && let Ok(Some(pin)) = pin_at(&copy.path, &graph.server.url, &graph.server.account)
        {
            pins.insert(id.clone(), pin);
        }
        let shared = sharing::read(&graph.address, &graph.identity, &id, pins.get(&id), &[]).await.map_err(reason)?;
        if shared.role != Role::Owner {
            return Err(format!("only its owner can share {}", graph.name));
        }
        Ok(Self { graph, pins, shared })
    }

    async fn change(&self, change: &Change) -> Result<(), String> {
        let Distant { address, identity, id, .. } = &self.graph;
        sharing::change(address, identity, &id.to_string(), &self.pins, change).await.map(drop).map_err(reason)
    }

    /// Everyone but the owner who goes by `name`.
    fn called(&self, name: &str) -> Vec<&Person> {
        self.shared.people.iter().filter(|person| !person.you && person.name.eq_ignore_ascii_case(name)).collect()
    }
}

/* === Public Functions === */

pub fn share(arguments: Share) -> Result<(), String> {
    block_on(async {
        let owned = Owned::find(&arguments.graph, arguments.server.as_deref()).await?;
        let secret = LinkSecret::generate(owned.graph.identity.keys.account).map_err(|error| error.to_string())?;
        let link = ShareLink {
            url: owned.graph.server.url.clone(),
            secret: secret.clone(),
        };
        let role = Role::from(arguments.role);
        let until = |days: u32| now() + i64::from(days) * DAY;
        let graph = &owned.graph.name;
        let (change, said) = match arguments.machine.as_deref().map(str::trim) {
            Some("") => return Err("name the machine, such as --machine \"Nightly tests\"".to_owned()),
            Some(name) if !owned.called(name).is_empty() => {
                return Err(format!("{graph} is shared with {name} already; `kastalia unshare` removes it, or choose another name"));
            }
            Some(name) => {
                let days = arguments.days.unwrap_or(MACHINE_DAYS);
                let new_machine = NewMachine {
                    secret,
                    name: name.to_owned(),
                    role,
                    expires_at: until(days),
                };
                let change = Change {
                    new_machine: Some(new_machine),
                    ..Change::default()
                };
                (change, format!("The token for {name}, shown once. It opens {graph} for {days} days. Set it as {VARIABLE}, as a secret:"))
            }
            None => {
                let days = arguments.days.unwrap_or(LINK_DAYS);
                let new_link = NewLink {
                    secret,
                    role,
                    expires_at: until(days),
                    uses: Some(1),
                };
                let change = Change {
                    new_link: Some(new_link),
                    ..Change::default()
                };
                (change, format!("A link to {graph} for one person, which works for {days} days. Send it privately:"))
            }
        };
        owned.change(&change).await?;
        eprintln!("{said}");
        println!("{link}");
        Ok(())
    })
}

pub fn unshare(arguments: Unshare) -> Result<(), String> {
    block_on(async {
        let owned = Owned::find(&arguments.graph, arguments.server.as_deref()).await?;
        let (graph, name) = (&owned.graph.name, &arguments.name);
        let person = match owned.called(name).as_slice() {
            [person] => (*person).clone(),
            [] => return Err(format!("{graph} is not shared with anyone called {name}")),
            _ => {
                return Err(format!("{graph} is shared with several people called {name}; remove the right one in the app's Share dialog"));
            }
        };
        let change = Change {
            remove: vec![person.account],
            ..Change::default()
        };
        owned.change(&change).await?;
        eprintln!("{} can no longer open {graph}.", person.name);
        Ok(())
    })
}

/* === Private Functions === */

fn block_on(work: impl Future<Output = Result<(), String>>) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|error| error.to_string())?;
    runtime.block_on(work)
}

fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
}
