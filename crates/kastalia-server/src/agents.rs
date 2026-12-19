/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// MCP on the server's own listener, at `/mcp`. Each paired agent has a bearer token of its own,
// kept hashed in the control database, which names the principal its edits are logged under. Agents
// reach the one graph offered to them, the graph the app has open, through the graph service on
// the same listener, so their calls queue on that graph's owner like any SDK call and the app
// still asks before an agent's first write.

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

// Third Party Imports
use kastalia_mcp::{Agent, Gate, Scope, Target};

// Local Imports
use crate::graphs::Attached;
use crate::secret;
use crate::server::{Error, Result, Server};
use kastalia_storage::control::AgentToken;

/* === Constants === */

/// The path agents' MCP requests go to.
pub(crate) const PATH: &str = "/mcp";

/// The principal prefix every agent carries.
const AGENT: &str = "agent:";

/* === Structs === */

/// Who may use MCP on this server, and which graph they reach.
#[derive(Default)]
pub(crate) struct Agents {
    /// Paired agents by the hash of their token.
    tokens: RwLock<HashMap<String, Agent>>,

    /// The graph offered to agents: its attachment key and its graph-service token.
    offered: RwLock<Option<(String, String)>>,

    /// The server's own address, known once it listens.
    url: OnceLock<String>,
}

/* === Implementations === */

impl Agents {
    /// Agents paired in earlier runs.
    pub(crate) fn load(tokens: Vec<AgentToken>) -> Self {
        let agents = Self::default();
        let mut known = agents.tokens.write().expect("agent tokens lock");
        for token in tokens {
            known.insert(token.token_hash, agent(&token.principal, token.read_only));
        }
        drop(known);
        agents
    }

    /// Records the address agents' calls reach the graph service at.
    pub(crate) fn listening(&self, url: String) {
        let _ = self.url.set(url);
    }

    /// Takes back the offer of the graph attached under `key`, if it still stands.
    pub(crate) fn withdraw(&self, key: &str) {
        let mut offered = self.offered.write().expect("offered graph lock");
        if offered.as_ref().is_some_and(|(offered, _)| offered == key) {
            *offered = None;
        }
    }
}

impl Gate for Agents {
    fn admit(&self, token: &str) -> Option<Agent> {
        self.tokens.read().expect("agent tokens lock").get(&secret::hash(token)).cloned()
    }

    fn target(&self) -> Option<Target> {
        let url = self.url.get()?.clone();
        let token = self.offered.read().expect("offered graph lock").as_ref()?.1.clone();
        Some(Target { url, token })
    }
}

impl Server {
    /// Pairs the agent `principal`, such as `agent:claude-code`, and returns the bearer token it
    /// sends to `/mcp`. Pairing again replaces the old token. `read_only` limits it to the reading
    /// tools.
    pub fn pair_agent(&self, principal: &str, read_only: bool) -> Result<String> {
        let name = principal.strip_prefix(AGENT).unwrap_or_default();
        let valid = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
        if !valid {
            return Err(Error::Invalid(format!("an agent is named like agent:claude-code, not {principal:?}")));
        }
        let token = secret::token();
        let hash = secret::hash(&token);
        let mut control = self.control();
        let replaced = control.agent_tokens()?.into_iter().find(|known| known.principal == principal);
        control.set_agent_token(principal, &hash, read_only)?;
        control.audit(None, None, "agent.pair", principal)?;
        drop(control);
        let mut tokens = self.agents().tokens.write().expect("agent tokens lock");
        if let Some(replaced) = replaced {
            tokens.remove(&replaced.token_hash);
        }
        tokens.insert(hash, agent(principal, read_only));
        Ok(token)
    }

    /// The paired agents.
    pub fn paired_agents(&self) -> Result<Vec<AgentToken>> {
        Ok(self.control().agent_tokens()?)
    }

    /// Unpairs the agent `principal`: its token stops working at once. False when it was not paired.
    pub fn unpair_agent(&self, principal: &str) -> Result<bool> {
        let mut control = self.control();
        let removed = control.remove_agent_token(principal)?;
        if removed {
            control.audit(None, None, "agent.unpair", principal)?;
        }
        drop(control);
        self.agents().tokens.write().expect("agent tokens lock").retain(|_, agent| agent.principal != principal);
        Ok(removed)
    }

    /// Offers the graph behind `attached` to agents over MCP, in place of any graph offered before,
    /// until `attached` is dropped.
    pub fn offer_to_agents(&self, attached: &mut Attached) {
        *self.agents().offered.write().expect("offered graph lock") = Some((attached.key().to_owned(), attached.token().to_owned()));
        attached.offered_to(Arc::clone(self.agents()));
    }

    /// The address agents connect to, such as `http://127.0.0.1:47630/mcp`, once the server listens.
    pub fn mcp_url(&self) -> Option<String> {
        self.agents().url.get().map(|url| format!("{url}{PATH}"))
    }
}

/* === Private Functions === */

fn agent(principal: &str, read_only: bool) -> Agent {
    Agent {
        principal: principal.to_owned(),
        scope: if read_only { Scope::Read } else { Scope::Write },
    }
}
