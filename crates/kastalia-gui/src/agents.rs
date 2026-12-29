/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Agents in the open graph: who may edit (asked once per graph, remembered in settings), where each
// agent last edited, and what it changed recently. Agents write whole edits rather than keystrokes,
// so presence is the block an agent last changed, shown with its colour and name, and each change
// flashes in that colour. Everything here runs only when an agent's call arrives, never on the
// person's own edit path.

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::time::{Duration, Instant};

// Third Party Imports
use gpui_kit::{Hsla, hsla};

// Local Imports
use kastalia_domain::NodeId;
use kastalia_engine::Job;
use kastalia_engine::model::{Cause, Change, OpKind};

/* === Constants === */

/// How long a changed block flashes in the agent's colour.
pub const FLASH: Duration = Duration::from_millis(2400);

/// How long an agent's cursor stays on the block it last changed.
pub const PRESENCE: Duration = Duration::from_secs(45);

/// How many recent agent changes the activity panel keeps.
const KEPT: usize = 200;

/// Agent colours, as hues; each principal keeps the same one.
const HUES: [f32; 8] = [212., 338., 152., 28., 268., 188., 4., 96.];

/// The most write calls held for one agent while the person has not answered it.
const HELD: usize = 64;

/* === Structs === */

/// How an agent appears: a name, a one- or two-letter badge and a colour.
#[derive(Clone, Debug, PartialEq)]
pub struct Identity {
    pub principal: String,
    pub name: String,
    pub badge: String,
    pub color: Hsla,
}

/// One change an agent made.
#[derive(Clone, Debug)]
pub struct Activity {
    pub principal: String,
    pub node: NodeId,
    pub page: Option<NodeId>,
    /// What it did, as a past-tense phrase such as "edited".
    pub what: &'static str,
    /// The block's text or the page's title when it changed.
    pub text: String,
    pub at: Instant,
    /// The change log's sequence number, which keys the flash so a new change restarts it.
    pub seq: i64,
}

/// The agents of the open graph and the write calls waiting for the person's answer.
#[derive(Default)]
pub struct Agents {
    /// Principals the person allowed to edit this graph.
    approved: BTreeSet<String>,
    /// Principals the person declined this session; their writes are refused without asking.
    declined: HashSet<String>,
    /// Write calls held until the person answers, oldest first.
    pending: Vec<Job>,
    /// The principal the open approval dialog asks about.
    pub asking: Option<String>,
    /// Where each agent last edited, and when.
    presence: BTreeMap<String, (NodeId, Instant, i64)>,
    activity: VecDeque<Activity>,
    /// Where the change log stood before the outside edits not yet recorded.
    pub unread: Option<i64>,
}

/* === Enums === */

/// What to do with an agent's call.
#[derive(Debug, PartialEq, Eq)]
pub enum Admit {
    Run,
    Decline,
    /// Hold it and ask the person, unless a dialog for that agent is already open.
    Ask {
        open_dialog: bool,
    },
}

/* === Implementations === */

impl Identity {
    /// Plugin activity may outlive its step in the shared external history.
    pub fn can_undo(&self, workspace: &kastalia_runtime::Workspace) -> bool {
        !self.principal.starts_with("plugin:") || workspace.reversals_of(&self.principal).is_ok_and(|r| r.undoable)
    }

    /// An agent's identity from its principal: `agent:claude-code` is "Claude Code", badge "CC".
    pub fn of(principal: &str) -> Self {
        let hash = principal.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
        let color = hsla(HUES[(hash % HUES.len() as u64) as usize] / 360., 0.62, 0.48, 1.);
        // A Person Who Joined a Shared Graph Is Named as They Typed It.
        if let Some(name) = principal.strip_prefix("peer:") {
            let badge: String =
                name.split_whitespace().take(2).filter_map(|word| word.chars().next()).flat_map(char::to_uppercase).collect();
            return Self {
                principal: principal.to_owned(),
                name: name.to_owned(),
                badge: if badge.is_empty() { "?".into() } else { badge },
                color,
            };
        }
        let bare = principal.split_once(':').map_or(principal, |(_, name)| name);
        let words: Vec<String> = bare
            .split(['-', '_', '.', ' ', '/'])
            .filter(|word| !word.is_empty())
            .map(|word| match word {
                "chatgpt" => "ChatGPT".to_owned(),
                // Short Words Read as Acronyms: mcp, sdk, ai.
                _ if word.len() <= 3 && word.chars().all(|c| c.is_ascii_alphabetic()) => word.to_ascii_uppercase(),
                _ => {
                    let mut chars = word.chars();
                    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
                }
            })
            .collect();
        let name = if words.is_empty() { principal.to_owned() } else { words.join(" ") };
        let badge: String = match words.len() {
            0 => "?".into(),
            1 => words[0].chars().take(if words[0].len() <= 3 { 3 } else { 1 }).collect(),
            _ => words.iter().take(2).filter_map(|word| word.chars().next()).collect(),
        };
        Self {
            principal: principal.to_owned(),
            name,
            badge,
            color,
        }
    }
}

impl Agents {
    /// Agents for a graph whose approved principals are `approved`.
    pub fn new(approved: impl IntoIterator<Item = String>) -> Self {
        Self {
            approved: approved.into_iter().collect(),
            ..Self::default()
        }
    }

    pub fn approved(&self) -> &BTreeSet<String> {
        &self.approved
    }

    /// Replaces the approvals, as after the settings file was edited.
    pub fn set_approved(&mut self, approved: BTreeSet<String>) {
        self.approved = approved;
    }

    /// Whether `principal` may write, must be asked, or was declined.
    pub fn admit(&self, principal: &str) -> Admit {
        if principal.starts_with("plugin:") {
            Admit::Decline
        } else if self.approved.contains(principal) {
            Admit::Run
        } else if self.declined.contains(principal) {
            Admit::Decline
        } else {
            Admit::Ask { open_dialog: self.asking.is_none() }
        }
    }

    /// Holds a write call until the person answers. An agent that keeps writing while it waits has
    /// its calls past `HELD` declined, so an unanswered dialog cannot pile up calls without end.
    pub fn hold(&mut self, job: Job) {
        if self.pending.iter().filter(|held| held.principal() == job.principal()).count() >= HELD {
            return job.decline();
        }
        self.pending.push(job);
    }

    /// The held calls of `principal`, once the person allowed it; they run in order.
    pub fn allow(&mut self, principal: &str) -> Vec<Job> {
        self.approved.insert(principal.to_owned());
        self.declined.remove(principal);
        self.take(principal)
    }

    /// Declines `principal`'s held calls and its later writes this session.
    pub fn decline(&mut self, principal: &str) {
        self.declined.insert(principal.to_owned());
        for job in self.take(principal) {
            job.decline();
        }
    }

    /// Forgets an approval, so the agent is asked again next time.
    pub fn revoke(&mut self, principal: &str) {
        self.approved.remove(principal);
    }

    /// The next principal still waiting for an answer, if any.
    pub fn next_waiting(&self) -> Option<String> {
        self.pending.first().map(|job| job.principal().to_owned())
    }

    fn take(&mut self, principal: &str) -> Vec<Job> {
        let (taken, kept) = std::mem::take(&mut self.pending).into_iter().partition(|job| job.principal() == principal);
        self.pending = kept;
        if self.asking.as_deref() == Some(principal) {
            self.asking = None;
        }
        taken
    }

    /// Records the changes an agent's call made: where it is now, and what it changed.
    /// `describe` gives a node's page and text.
    pub fn record(&mut self, changes: &[Change], describe: impl Fn(NodeId) -> Option<(Option<NodeId>, String)>, now: Instant) {
        for change in changes {
            let Some(node) = change.node else { continue };
            if change.actor == kastalia_runtime::workspace::LOCAL
                || (change.actor.starts_with("plugin:") && change.edit == "set_own_properties")
            {
                continue;
            }
            let Some((page, text)) = describe(node) else {
                // A deleted node is gone from the graph; it still counts as activity.
                self.push(Activity {
                    principal: change.actor.clone(),
                    node,
                    page: None,
                    what: what(change),
                    text: String::new(),
                    at: now,
                    seq: change.seq,
                });
                continue;
            };
            self.presence.insert(change.actor.clone(), (node, now, change.seq));
            // One Edit Lowers to Several Operations on the Same Node; List It Once.
            if let Some(last) = self.activity.back_mut()
                && last.principal == change.actor
                && last.node == node
                && now.duration_since(last.at) < Duration::from_millis(500)
            {
                last.seq = change.seq;
                last.text = text;
                continue;
            }
            self.push(Activity {
                principal: change.actor.clone(),
                node,
                page,
                what: what(change),
                text,
                at: now,
                seq: change.seq,
            });
        }
    }

    fn push(&mut self, activity: Activity) {
        self.activity.push_back(activity);
        while self.activity.len() > KEPT {
            self.activity.pop_front();
        }
    }

    /// Puts `principal`'s cursor on `node` without a change, such as a peer who moved to a block.
    pub fn place(&mut self, principal: &str, node: NodeId, now: Instant) {
        let seq = self.presence.get(principal).map_or(0, |(_, _, seq)| *seq);
        self.presence.insert(principal.to_owned(), (node, now, seq));
    }

    /// The agent whose cursor is on `node`, with the change that put it there.
    pub fn cursor_at(&self, node: NodeId, now: Instant) -> Option<(Identity, i64)> {
        self.presence
            .iter()
            .filter(|(_, (at, since, _))| *at == node && now.duration_since(*since) < PRESENCE)
            .max_by_key(|(_, (_, since, _))| *since)
            .map(|(principal, (_, _, seq))| (Identity::of(principal), *seq))
    }

    /// The colour `node` flashes in, and the change that started it, while it flashes.
    pub fn flash(&self, node: NodeId, now: Instant) -> Option<(Hsla, i64)> {
        self.activity
            .iter()
            .rev()
            .take_while(|activity| now.duration_since(activity.at) < FLASH)
            .find(|activity| activity.node == node)
            .map(|activity| (Identity::of(&activity.principal).color, activity.seq))
    }

    /// Each agent with its recent changes, newest first, agents by their latest change.
    pub fn by_agent(&self) -> Vec<(Identity, Vec<&Activity>)> {
        let mut groups: Vec<(String, Vec<&Activity>)> = Vec::new();
        for activity in self.activity.iter().rev() {
            match groups.iter_mut().find(|(principal, _)| *principal == activity.principal) {
                Some((_, list)) => list.push(activity),
                None => groups.push((activity.principal.clone(), vec![activity])),
            }
        }
        groups.into_iter().map(|(principal, list)| (Identity::of(&principal), list)).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.activity.is_empty()
    }
}

/* === Public Functions === */

/// "Just now", "12 s ago", "3 min ago".
pub fn ago(at: Instant, now: Instant) -> String {
    let seconds = now.duration_since(at).as_secs();
    match seconds {
        0..5 => "just now".into(),
        5..60 => format!("{seconds} s ago"),
        60..3600 => format!("{} min ago", seconds / 60),
        _ => format!("{} h ago", seconds / 3600),
    }
}

/* === Private Functions === */

fn what(change: &Change) -> &'static str {
    match change.cause {
        Cause::Undo => return "undid a change to",
        Cause::Redo => return "redid a change to",
        Cause::Edit => {}
    }
    match change.op {
        OpKind::Create => "added",
        OpKind::Place => "moved",
        OpKind::Text => "edited",
        OpKind::Title => "renamed",
        OpKind::Fold => "folded",
        OpKind::Value => "set a property on",
        OpKind::Delete => "deleted",
        OpKind::Undelete => "restored",
        OpKind::File => "attached a file to",
        OpKind::Unknown => "changed",
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn change(seq: i64, actor: &str, op: OpKind, node: NodeId) -> Change {
        Change {
            seq,
            at_ms: 0,
            actor: actor.into(),
            cause: Cause::Edit,
            edit: "test".into(),
            batch: seq,
            op,
            node: Some(node),
        }
    }

    /// A write call from `principal`, as an agent's server call queues it.
    fn job(principal: &str) -> Job {
        let (host, mut jobs) = kastalia_engine::Host::channel();
        let mut call = std::pin::pin!(host.run(principal.into(), kastalia_engine::Access::Write, |_| ()));
        let _ = std::future::Future::poll(call.as_mut(), &mut std::task::Context::from_waker(std::task::Waker::noop()));
        jobs.try_next().unwrap()
    }

    #[test]
    fn held_writes_are_bounded_per_agent() {
        let mut agents = Agents::default();
        for _ in 0..HELD + 10 {
            agents.hold(job("agent:busy"));
        }
        agents.hold(job("agent:other"));
        assert_eq!(agents.allow("agent:busy").len(), HELD, "calls past the bound were declined");
        assert_eq!(agents.allow("agent:other").len(), 1, "another agent still waits its turn");
    }

    #[test]
    fn identities_read_like_names() {
        let claude = Identity::of("agent:claude-code");
        assert_eq!((claude.name.as_str(), claude.badge.as_str()), ("Claude Code", "CC"));
        assert_eq!(Identity::of("agent:chatgpt").name, "ChatGPT");
        let mcp = Identity::of("agent:mcp");
        assert_eq!((mcp.name.as_str(), mcp.badge.as_str()), ("MCP", "MCP"));
        assert_eq!(Identity::of("script:backup").badge, "B");
        assert_eq!(Identity::of("agent:mcp").color, mcp.color, "a principal keeps its colour");
        let ana = Identity::of("peer:Ana Lima");
        assert_eq!((ana.name.as_str(), ana.badge.as_str()), ("Ana Lima", "AL"));
    }

    #[test]
    fn approvals_hold_then_release_calls() {
        let mut agents = Agents::new(["agent:known".to_owned(), "plugin:org.example".to_owned()]);
        assert_eq!(agents.admit("plugin:org.example"), Admit::Decline);
        assert_eq!(agents.admit("agent:known"), Admit::Run);
        assert_eq!(agents.admit("agent:new"), Admit::Ask { open_dialog: true });
        agents.asking = Some("agent:new".into());
        assert_eq!(agents.admit("agent:other"), Admit::Ask { open_dialog: false });
        agents.decline("agent:new");
        assert_eq!(agents.admit("agent:new"), Admit::Decline);
        assert!(agents.asking.is_none());
        assert!(agents.allow("agent:new").is_empty());
        assert_eq!(agents.admit("agent:new"), Admit::Run);
        agents.revoke("agent:new");
        assert_eq!(agents.admit("agent:new"), Admit::Ask { open_dialog: true });
    }

    #[test]
    fn plugin_undo() {
        let mut workspace = kastalia_runtime::Workspace::open_in_memory().unwrap();
        let page = workspace.page("Study").unwrap();
        let block = workspace.read(|g| g.nodes[&page].children[0]);
        let device = "0123456789abcdef0123456789abcdef";
        let scope = kastalia_domain::plugin::Scope::new("org.notes", device).unwrap();
        let identity = Identity::of(&scope.principal());
        let property = kastalia_domain::plugin::Entry {
            block,
            device: device.into(),
            card: "id".into(),
            value: Some("42".into()),
        };
        workspace.set_own_properties(scope, &[property], workspace.revision()).unwrap();
        assert!(!identity.can_undo(&workspace));
        workspace.apply_as(&identity.principal, kastalia_domain::EditBlock { block, content: "front".into() }).unwrap();
        assert!(identity.can_undo(&workspace));
        assert!(!Identity::of("plugin:other").can_undo(&workspace));
        assert!(workspace.undo_as(&identity.principal).unwrap());
        assert!(!identity.can_undo(&workspace));
        assert_eq!(workspace.read(|graph| scope.read(graph, &[block])).unwrap()[0].value.as_deref(), Some("42"));
    }

    #[test]
    fn plugin_activity() {
        let (a, b) = (NodeId::generate(), NodeId::generate());
        let mut agents = Agents::default();
        let now = Instant::now();
        let describe = |_| Some((None, "text".to_owned()));
        let plugin = "plugin:org.notes";
        let bookkeeping = |seq, node| Change {
            edit: "set_own_properties".into(),
            ..change(seq, plugin, OpKind::Value, node)
        };
        agents.record(&[bookkeeping(1, a)], describe, now);
        assert!(agents.is_empty());
        assert!(agents.cursor_at(a, now).is_none());
        assert!(agents.flash(a, now).is_none());

        agents.record(&[change(2, plugin, OpKind::Text, a), bookkeeping(3, a), bookkeeping(4, b)], describe, now);
        let groups = agents.by_agent();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].0.principal, plugin);
        assert_eq!(groups[0].1.len(), 1);
        assert_eq!(groups[0].1[0].seq, 2);
        assert_eq!(agents.cursor_at(a, now).unwrap().1, 2);
        assert_eq!(agents.flash(a, now).unwrap().1, 2);
        assert!(agents.flash(b, now).is_none());
    }

    #[test]
    fn changes_move_the_cursor_and_flash() {
        let (a, b) = (NodeId::generate(), NodeId::generate());
        let mut agents = Agents::default();
        let now = Instant::now();
        let describe = |_| Some((None, "text".to_owned()));
        agents.record(
            &[change(1, "agent:mcp", OpKind::Create, a), change(2, "agent:mcp", OpKind::Text, a), change(3, "local", OpKind::Text, b)],
            describe,
            now,
        );
        assert_eq!(agents.by_agent().len(), 1);
        assert_eq!(agents.by_agent()[0].1.len(), 1, "one edit on one block is one entry");
        assert_eq!(agents.cursor_at(a, now).map(|(identity, seq)| (identity.name, seq)), Some(("MCP".into(), 2)));
        assert!(agents.cursor_at(b, now).is_none(), "the person's own edits are not agent activity");
        assert!(agents.flash(a, now).is_some());
        assert!(agents.flash(a, now + FLASH).is_none());
        assert!(agents.cursor_at(a, now + PRESENCE).is_none());
    }
}
