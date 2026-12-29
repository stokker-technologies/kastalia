/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! A Model Context Protocol server for one Kastalia graph.
//!
//! [`GraphTools`] offers MCP tools and resources over a [`kastalia::Client`], so agents reach the
//! graph the app has open, or one `kastalia serve` serves, through the graph service: every edit is
//! the server's principal's, shows in the app at once and undoes on its own. Serve it over stdio
//! with [`serve_stdio`] or streamable HTTP with [`HttpServer`], or mount [`AgentRoutes`] on a server
//! of your own so each agent's bearer token picks its principal and scope. See `docs/mcp.md`.

/* === Modules === */

mod http;
mod tools;
pub mod views;

/* === Imports === */

// Local Imports
pub use http::{Agent, AgentRoutes, Gate, HttpServer};
pub use tools::{GraphTools, NO_GRAPH, Scope, Target};

/// The principal agents act as unless the server is given another.
pub const DEFAULT_PRINCIPAL: &str = "agent:mcp";

/* === Public Functions === */

/// Serves `tools` over standard input and output until the client hangs up.
pub async fn serve_stdio(tools: GraphTools) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use rmcp::ServiceExt;
    let running = tools.serve(rmcp::transport::stdio()).await?;
    running.waiting().await?;
    Ok(())
}
