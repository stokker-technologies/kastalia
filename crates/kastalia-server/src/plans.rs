/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! How much each account may keep on the server: nothing is limited unless the settings say so. The
//! `[free]` limits are for everyone without a plan, and `[plans.<name>]` for those whose login names
//! that plan. A graph counts for its owner, whoever writes in it.

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

// Third Party Imports
use kastalia_protocol::server::v2::GetPlanResponse;
use tonic::Status;

// Local Imports
use crate::relay::Relays;
use kastalia_storage::control::{Control, Login};

/* === Constants === */

const DAY: u64 = 24 * 60 * 60;

/// How long after a plan ended its graphs stay, though they no longer fit.
pub(crate) const KEPT_AFTER_PLAN: Duration = Duration::from_secs(90 * DAY);

/// How long the space everyone without a plan takes up together is remembered: adding it up reads
/// every account.
const TOTAL_LIFE: Duration = Duration::from_secs(60);

/* === Structs === */

/// What an account may keep; `None` is no limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    pub graphs: Option<u32>,

    /// Bytes, over all its graphs.
    pub storage: Option<u64>,

    /// The people who can open its graphs, their owner included.
    pub people: Option<u32>,
}

/// What people without a plan get.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Free {
    pub limits: Limits,

    /// The bytes all of them keep together.
    pub total: Option<u64>,

    /// How long an account may go without a sync before it is deleted.
    pub unused: Option<Duration>,
}

/// A plan the provider can name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// What people see, such as `Personal`.
    pub label: String,
    pub limits: Limits,
}

/// The server's limits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plans {
    pub free: Free,

    /// By the name the provider gives them.
    pub paid: BTreeMap<String, Plan>,
}

/// What one account may keep.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Allowance {
    /// The plan's label; empty without a plan.
    pub plan: String,
    pub limits: Limits,

    /// When what no longer fits is deleted, once a plan has ended.
    pub kept_until: Option<i64>,
}

/// Keeps accounts within their plans.
pub(crate) struct Quota {
    plans: Plans,
    control: Arc<Mutex<Control>>,

    /// What everyone without a plan took up together, and when it was added up.
    total: Mutex<Option<(Instant, u64)>>,
}

/* === Implementations === */

impl Quota {
    pub(crate) fn new(plans: Plans, control: Arc<Mutex<Control>>) -> Self {
        Self { plans, control, total: Mutex::default() }
    }

    /// What `account` may keep. Whoever operates the server has no limits.
    pub(crate) fn allowance(&self, account: &str) -> kastalia_storage::Result<Allowance> {
        self.allowed(&self.control(), account)
    }

    fn allowed(&self, control: &Control, account: &str) -> kastalia_storage::Result<Allowance> {
        let login = control.login_of(account)?;
        let mut allowance = self.plans.of(login.as_ref());
        if control.account(account)?.is_none_or(|account| account.operator) {
            (allowance.limits, allowance.kept_until) = (Limits::default(), None);
        }
        Ok(allowance)
    }

    /// The bytes the graphs of `account` take up.
    pub(crate) fn used(&self, relays: &Relays, account: &str) -> kastalia_storage::Result<u64> {
        let owned = self.control().owned_graphs(account)?;
        Ok(owned.iter().map(|graph| relays.size(graph)).sum())
    }

    /// Refuses `extra` more bytes for `graph` when they do not fit its owner's plan.
    pub(crate) fn room(&self, relays: &Relays, graph: &str, extra: u64) -> Result<(), Status> {
        if self.plans.unlimited() {
            return Ok(());
        }
        let (allowance, owned, free) = {
            let control = self.control();
            let Some(record) = control.graph(graph).map_err(internal)? else { return Ok(()) };
            let allowance = self.allowed(&control, &record.owner).map_err(internal)?;
            let free = allowance.plan.is_empty() && !control.account(&record.owner).map_err(internal)?.is_none_or(|owner| owner.operator);
            (allowance, control.owned_graphs(&record.owner).map_err(internal)?, free)
        };
        if !allowance.limits.writable(&owned).iter().any(|id| id == graph) {
            return Err(allowance.too_many_graphs());
        }
        if let Some(most) = allowance.limits.storage
            && owned.iter().map(|id| relays.size(id)).sum::<u64>().saturating_add(extra) > most
        {
            return Err(Status::resource_exhausted(format!(
                "The {} for the owner's graphs on this server are full. Choose a bigger plan, or delete a graph from the server.",
                show_size(most)
            )));
        }
        match self.plans.free.total {
            Some(total) if free && self.total(relays).map_err(internal)?.saturating_add(extra) > total => {
                Err(Status::resource_exhausted("The free space on this server is used up. Choose a plan to go on syncing.".to_owned()))
            }
            _ => Ok(()),
        }
    }

    /// Refuses another graph when `account` has as many as its plan allows.
    pub(crate) fn graph_room(&self, account: &str) -> Result<(), Status> {
        let control = self.control();
        let allowance = self.allowed(&control, account).map_err(internal)?;
        let count = control.owned_graphs(account).map_err(internal)?.len();
        match allowance.limits.graphs {
            Some(most) if count >= usize::try_from(most).unwrap_or(usize::MAX) => Err(allowance.too_many_graphs()),
            _ => Ok(()),
        }
    }

    /// Refuses `joining` on a graph of `owner` when as many people as the owner's plan allows can
    /// open their graphs.
    pub(crate) fn people_room(&self, owner: &str, joining: &str) -> Result<(), Status> {
        let control = self.control();
        let allowance = self.allowed(&control, owner).map_err(internal)?;
        let Some(most) = allowance.limits.people else { return Ok(()) };
        let people = control.people_on_graphs_of(owner).map_err(internal)?;
        let known = joining == owner || people.iter().any(|person| person == joining);
        // The Owner Counts Too.
        if known || people.len() + 1 < usize::try_from(most).unwrap_or(usize::MAX) {
            return Ok(());
        }
        Err(Status::resource_exhausted(format!(
            "The graph's owner can share with {} on this server. They need a bigger plan, or to remove someone.",
            count(most.saturating_sub(1), "person", "people")
        )))
    }

    /// The graphs that go because their owner's plan ended a while ago, with their owners.
    pub(crate) fn overdue(&self, now: i64) -> kastalia_storage::Result<Vec<(String, String)>> {
        let control = self.control();
        let owners: HashSet<String> = control.all_graphs()?.into_iter().map(|graph| graph.owner).collect();
        let mut overdue = Vec::new();
        for owner in owners {
            let allowance = self.allowed(&control, &owner)?;
            if allowance.kept_until.is_some_and(|until| until <= now) {
                let owned = control.owned_graphs(&owner)?;
                let kept = allowance.limits.writable(&owned).len();
                overdue.extend(owned.into_iter().skip(kept).map(|graph| (owner.clone(), graph)));
            }
        }
        Ok(overdue)
    }

    /// The accounts without a plan that nobody used for as long as the settings keep them.
    pub(crate) fn unused(&self, now: i64) -> kastalia_storage::Result<Vec<String>> {
        let Some(unused) = self.plans.free.unused else { return Ok(Vec::new()) };
        let control = self.control();
        let since = now.saturating_sub(i64::try_from(unused.as_millis()).unwrap_or(i64::MAX));
        let mut gone = control.unused_accounts(since)?;
        let mut failed = Ok(());
        gone.retain(|account| match self.allowed(&control, account) {
            Ok(allowance) => allowance.plan.is_empty(),
            Err(error) => {
                failed = Err(error);
                false
            }
        });
        failed.map(|()| gone)
    }

    /// The bytes everyone without a plan takes up together.
    fn total(&self, relays: &Relays) -> kastalia_storage::Result<u64> {
        let mut total = self.total.lock().expect("total lock");
        if let Some((at, total)) = *total
            && at.elapsed() < TOTAL_LIFE
        {
            return Ok(total);
        }
        let control = self.control();
        let mut sum = 0;
        for graph in control.all_graphs()? {
            if self.plans.of(control.login_of(&graph.owner)?.as_ref()).plan.is_empty() {
                sum += relays.size(&graph.id);
            }
        }
        *total = Some((Instant::now(), sum));
        Ok(sum)
    }

    fn control(&self) -> MutexGuard<'_, Control> {
        self.control.lock().expect("control lock")
    }
}

impl Allowance {
    fn too_many_graphs(&self) -> Status {
        let most = count(self.limits.graphs.unwrap_or(0), "graph", "graphs");
        let plan = match self.plan.as_str() {
            "" => "Without a plan, this server syncs".to_owned(),
            plan => format!("The {plan} plan syncs"),
        };
        Status::resource_exhausted(format!("{plan} {most}. Choose a bigger plan, or delete one of the owner's graphs from the server."))
    }
}

impl Plans {
    /// Whether no account has a limit, so nothing needs to be counted.
    pub(crate) fn unlimited(&self) -> bool {
        self.free.limits == Limits::default() && self.free.total.is_none() && self.paid.is_empty()
    }

    /// What the account that `login` opens may keep.
    pub(crate) fn of(&self, login: Option<&Login>) -> Allowance {
        let named = login.map(|login| login.who.plan.as_str()).filter(|plan| !plan.is_empty());
        if let Some(plan) = named.and_then(|name| self.paid.get(name)) {
            return Allowance {
                plan: plan.label.clone(),
                limits: plan.limits,
                kept_until: None,
            };
        }
        if let Some(name) = named {
            tracing::warn!(plan = %name, "the settings have no such plan; the free limits count");
        }
        let kept = i64::try_from(KEPT_AFTER_PLAN.as_millis()).unwrap_or(i64::MAX);
        Allowance {
            plan: String::new(),
            limits: self.free.limits,
            kept_until: login.and_then(|login| login.ended_at).map(|ended| ended.saturating_add(kept)),
        }
    }
}

impl Limits {
    /// How many of an account's `graphs`, oldest first, it may still write in.
    pub(crate) fn writable<'a>(&self, graphs: &'a [String]) -> &'a [String] {
        let most = self.graphs.map_or(graphs.len(), |most| usize::try_from(most).unwrap_or(usize::MAX));
        &graphs[..graphs.len().min(most)]
    }
}

/* === Public Functions === */

/// A size as a person writes it, such as `250 MiB`, `20 GiB` or a number of bytes.
pub fn parse_size(text: &str) -> Option<u64> {
    let (number, unit) = split(text)?;
    let factor = match unit.to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "kib" => 1 << 10,
        "mib" => 1 << 20,
        "gib" => 1 << 30,
        "tib" => 1 << 40,
        _ => return None,
    };
    number.checked_mul(factor)
}

/// A long time as a person writes it, such as `90 days` or `12 months`.
pub fn parse_age(text: &str) -> Option<Duration> {
    let (number, unit) = split(text)?;
    let days = match unit.to_ascii_lowercase().trim_end_matches('s') {
        "day" => 1,
        "week" => 7,
        "month" => 30,
        "year" => 365,
        _ => return None,
    };
    (number > 0).then(|| number.checked_mul(days * DAY).map(Duration::from_secs)).flatten()
}

/// A size as people read it, such as `6 GiB` or `84 MiB`.
pub fn show_size(bytes: u64) -> String {
    let units = ["bytes", "KiB", "MiB", "GiB", "TiB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024. && unit + 1 < units.len() {
        size /= 1024.;
        unit += 1;
    }
    let shown = if size < 10. && unit > 0 { format!("{size:.1}") } else { format!("{size:.0}") };
    format!("{} {}", shown.trim_end_matches(".0"), units[unit])
}

/// What an account has and uses, such as `Free, 84 MiB / 250 MiB, up to 1 graph`.
pub fn describe(plan: &GetPlanResponse) -> String {
    let label = if plan.label.is_empty() { "Free" } else { &plan.label };
    let used = show_size(plan.used);
    let room = plan.storage.map_or_else(|| used.clone(), |most| format!("{used} / {}", show_size(most)));
    let graphs = plan.graphs.map(|most| format!(", up to {}", count(most, "graph", "graphs")));
    let people = plan.people.map(|most| format!(", up to {}", count(most, "person", "people")));
    format!("{label}, {room}{}{}", graphs.unwrap_or_default(), people.unwrap_or_default())
}

/* === Private Functions === */

fn count(number: u32, one: &str, many: &str) -> String {
    match number {
        1 => format!("1 {one}"),
        number => format!("{number} {many}"),
    }
}

fn internal(error: impl std::fmt::Display) -> Status {
    tracing::error!(%error, "cannot check a plan");
    Status::internal(error.to_string())
}

fn split(text: &str) -> Option<(u64, &str)> {
    let text = text.trim();
    let digits = text.find(|letter: char| !letter.is_ascii_digit()).unwrap_or(text.len());
    Some((text[..digits].parse().ok()?, text[digits..].trim()))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use kastalia_storage::control::Who;

    #[test]
    fn sizes_and_ages_are_read_and_shown_as_people_write_them() {
        assert_eq!((parse_size("250 MiB"), parse_size("20GiB"), parse_size("7")), (Some(250 << 20), Some(20 << 30), Some(7)));
        assert_eq!((parse_size("20 GB"), parse_size("lots")), (None, None), "GB and GiB are too easy to mix up");
        assert_eq!(parse_age("12 months"), Some(Duration::from_secs(360 * DAY)));
        assert_eq!((parse_age("1 day"), parse_age("0 days"), parse_age("3")), (Some(Duration::from_secs(DAY)), None, None));
        assert_eq!([0, 1536, 6 << 30, 84 << 20].map(show_size), ["0 bytes", "1.5 KiB", "6 GiB", "84 MiB"]);
    }

    #[test]
    fn a_plan_that_ended_leaves_the_free_limits_and_a_date() {
        let one = Limits { graphs: Some(1), ..Limits::default() };
        let personal = Plan {
            label: "Personal".into(),
            limits: Limits::default(),
        };
        let plans = Plans {
            free: Free { limits: one, ..Free::default() },
            paid: BTreeMap::from([("personal".to_owned(), personal)]),
        };
        assert!(Plans::default().unlimited() && !plans.unlimited());
        let mut login = Login {
            who: Who {
                plan: "personal".into(),
                ..Who::default()
            },
            account: "ana".into(),
            checked_at: 0,
            lapsed: false,
            ended_at: None,
        };
        assert_eq!(plans.of(Some(&login)).plan, "Personal");
        login.who.plan = "unheard of".into();
        assert_eq!(plans.of(Some(&login)).limits, one);
        (login.who.plan, login.ended_at) = (String::new(), Some(1));
        let ended = plans.of(Some(&login));
        assert_eq!((ended.limits, ended.kept_until), (one, Some(1 + 90 * 24 * 60 * 60 * 1000)));
        assert_eq!(plans.of(None).kept_until, None);
        assert_eq!(one.writable(&["a".to_owned(), "b".to_owned()]), ["a"]);
    }
}
